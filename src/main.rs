//! USB Disk Checker - a Slint GUI that safely tests and rebuilds USB drives.

mod diagnostics;
mod lsblk;
mod model;
mod ops;
mod privileged;
mod worker;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use slint::{ModelRc, SharedString, TimerMode, VecModel};

use model::{Device, FsKind, LogLevel, OpKind, RebuildOptions, Update};

slint::include_modules!();

/// Shared application state accessed by callbacks and the polling timer.
struct AppState {
    devices: Vec<Device>,
    running: Option<worker::RunningOp>,
    rx: Option<Receiver<Update>>,
    /// Accumulated Log panel text for the current (or last) operation.
    log_text: String,
}

impl AppState {
    fn new() -> Self {
        Self {
            devices: Vec::new(),
            running: None,
            rx: None,
            log_text: String::new(),
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let state = Rc::new(RefCell::new(AppState::new()));

    ui.set_log_text("".into());

    // Initial enumeration.
    refresh_devices(&ui, &state);

    // Refresh callback.
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_refresh(move || {
            if let Some(ui) = ui_weak.upgrade() {
                refresh_devices(&ui, &state);
            }
        });
    }

    // Scan callback.
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_scan(move |index| {
            let Some(ui) = ui_weak.upgrade() else { return };
            start_operation(&ui, &state, index, OpKind::Scan);
        });
    }

    // Rebuild callback.
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        ui.on_rebuild(move |index, fat32, label, surface, full_patterns| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let opts = RebuildOptions {
                filesystem: if fat32 { FsKind::Fat32 } else { FsKind::Exfat },
                label: label.to_string(),
                surface_test: surface,
                surface_full_patterns: full_patterns,
            };
            start_operation(&ui, &state, index, OpKind::Rebuild(opts));
        });
    }

    // Cancel callback.
    {
        let state = state.clone();
        ui.on_cancel_op(move || {
            if let Some(op) = state.borrow().running.as_ref() {
                op.cancel();
            }
        });
    }

    // Poll worker updates on the event loop.
    let timer = slint::Timer::default();
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            drain_updates(&ui, &state);
        });
    }

    ui.run()
}

/// Re-enumerate disks and rebuild the UI device model.
fn refresh_devices(ui: &AppWindow, state: &Rc<RefCell<AppState>>) {
    let devices = match lsblk::enumerate() {
        Ok(d) => d,
        Err(e) => {
            append_log(
                ui,
                state,
                LogLevel::Error,
                format!("Failed to enumerate disks: {e}"),
            );
            Vec::new()
        }
    };

    let rows: Vec<DeviceRow> = devices.iter().map(to_row).collect();
    ui.set_devices(ModelRc::from(Rc::new(VecModel::from(rows))));
    ui.set_selected_index(-1);
    state.borrow_mut().devices = devices;
}

fn to_row(d: &Device) -> DeviceRow {
    DeviceRow {
        path: d.path.clone().into(),
        name: d.name.clone().into(),
        size: d.size.clone().into(),
        model: d.display_model().into(),
        tran: d.display_tran().into(),
        eligible: d.can_scan(),
        can_rebuild: d.can_rebuild(),
        is_system: d.safety.is_system,
        is_usb: d.safety.is_usb,
        is_mounted: d.safety.is_mounted,
        block_reason: d.rebuild_block_reason().unwrap_or_default().into(),
    }
}

/// Kick off an operation on the worker thread and mark the UI busy.
fn start_operation(ui: &AppWindow, state: &Rc<RefCell<AppState>>, index: i32, op: OpKind) {
    let device = {
        let st = state.borrow();
        if index < 0 || index as usize >= st.devices.len() {
            return;
        }
        let d = st.devices[index as usize].clone();
        // Op-specific guard (defensive; the UI should already prevent this):
        // scanning is allowed on any disk, rebuilding only on USB/non-system.
        let allowed = match op {
            OpKind::Scan => d.can_scan(),
            OpKind::Rebuild(_) => d.can_rebuild(),
        };
        if !allowed {
            return;
        }
        d
    };

    if state.borrow().running.is_some() {
        return; // one op at a time.
    }

    // Which button to keep highlighted while the op runs: 1 scan, 2 rebuild.
    let running_op = match &op {
        OpKind::Scan => 1,
        OpKind::Rebuild(_) => 2,
    };

    {
        let mut st = state.borrow_mut();
        st.log_text.clear();
    }
    ui.set_log_text("".into());
    ui.set_busy(true);
    ui.set_running_op(running_op);
    ui.set_progress(0.0);
    ui.set_phase("Starting...".into());
    ui.set_progress_caption("Starting...".into());
    ui.set_status_summary("".into());
    ui.set_rate("".into());

    let (tx, rx) = mpsc::channel::<Update>();
    let running = worker::start(device, op, tx);

    let mut st = state.borrow_mut();
    st.running = Some(running);
    st.rx = Some(rx);
}

/// Drain any pending updates from the worker and reflect them in the UI.
fn drain_updates(ui: &AppWindow, state: &Rc<RefCell<AppState>>) {
    // Collect updates without holding the borrow across UI mutations.
    let mut batch: Vec<Update> = Vec::new();
    let mut finished = false;
    {
        let st = state.borrow();
        let Some(rx) = st.rx.as_ref() else { return };
        loop {
            match rx.try_recv() {
                Ok(Update::Finished(outcome)) => {
                    batch.push(Update::Finished(outcome));
                    finished = true;
                    break;
                }
                Ok(u) => batch.push(u),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    batch.push(Update::Finished(model::OpOutcome {
                        success: false,
                        summary: "Operation ended unexpectedly.".to_string(),
                    }));
                    finished = true;
                    break;
                }
            }
        }
    }

    if batch.is_empty() {
        return;
    }

    let mut summary: Option<String> = None;
    {
        let mut st = state.borrow_mut();
        for update in batch {
            match update {
                Update::Log(line) => {
                    append_log_line(&mut st.log_text, line.level, &line.text);
                }
                Update::Progress {
                    fraction,
                    phase,
                    detail,
                    rate,
                } => {
                    ui.set_progress(fraction);
                    ui.set_phase(phase.clone().into());
                    let caption = if detail.is_empty() {
                        phase
                    } else {
                        format!("{phase} - {detail}")
                    };
                    ui.set_progress_caption(caption.into());
                    if !rate.is_empty() {
                        ui.set_rate(rate.into());
                    }
                }
                Update::Finished(outcome) => {
                    let level = if outcome.success {
                        LogLevel::Success
                    } else {
                        LogLevel::Error
                    };
                    append_log_line(
                        &mut st.log_text,
                        level,
                        &format!("Result: {}", outcome.summary),
                    );
                    summary = Some(outcome.summary);
                }
            }
        }
        ui.set_log_text(SharedString::from(st.log_text.clone()));
    }

    if finished {
        if let Some(summary) = summary {
            ui.set_busy(false);
            ui.set_running_op(0);
            ui.set_status_summary(summary.into());
            ui.set_rate("".into());
            {
                let mut st = state.borrow_mut();
                st.running = None;
                st.rx = None;
            }
            // Reflect any changes (new filesystem, unmounts) in the device list.
            refresh_devices(ui, state);
        }
    }
}

fn append_log(
    ui: &AppWindow,
    state: &Rc<RefCell<AppState>>,
    level: LogLevel,
    text: impl AsRef<str>,
) {
    let mut st = state.borrow_mut();
    append_log_line(&mut st.log_text, level, text.as_ref());
    ui.set_log_text(SharedString::from(st.log_text.clone()));
}

fn append_log_line(buf: &mut String, level: LogLevel, text: &str) {
    let prefix = match level {
        LogLevel::Info => "     ",
        LogLevel::Warn => "WARN ",
        LogLevel::Error => "ERR  ",
        LogLevel::Success => "OK   ",
    };
    if !buf.is_empty() {
        buf.push('\n');
    }
    buf.push_str(prefix);
    buf.push_str(text);
}
