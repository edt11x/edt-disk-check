//! USB Disk Checker - a Slint GUI that safely tests and rebuilds USB drives.

mod diagnostics;
mod lsblk;
mod model;
mod ops;
mod privileged;
mod tools;
mod version;
mod worker;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use slint::{Model, ModelRc, SharedString, TimerMode, VecModel};

use model::{Device, FsKind, LogLevel, OpKind, RebuildOptions, Update};

slint::include_modules!();

#[cfg(test)]
mod ui_tests;

/// Shared application state accessed by callbacks and the polling timer.
struct AppState {
    devices: Vec<Device>,
    running: Option<worker::RunningOp>,
    rx: Option<Receiver<Update>>,
}

impl AppState {
    fn new() -> Self {
        Self {
            devices: Vec::new(),
            running: None,
            rx: None,
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    // Desktop .desktop launches often omit /usr/sbin from PATH; badblocks and
    // friends live there on Debian/Ubuntu. Enrich PATH and resolve tools to
    // absolute paths before pkexec (see tools.rs).
    tools::ensure_admin_path();

    let ui = AppWindow::new()?;
    let state = Rc::new(RefCell::new(AppState::new()));

    // Title bar + in-window heading include the semver (bumped with features).
    // `ui/app.slint` binds `title: root.app-title`, so the window chrome follows.
    ui.set_app_title(version::window_title().into());

    let log_model: Rc<VecModel<LogEntry>> = Rc::new(VecModel::default());
    ui.set_log_entries(ModelRc::from(log_model.clone()));

    // Announce start + version + build date as the first Log line (and stderr).
    push_startup_log(&log_model);

    // Inventory every tool we may invoke; alert in Log + banner if any are missing.
    report_missing_tools(&ui, &log_model);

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
        let log_model = log_model.clone();
        ui.on_scan(move |index| {
            let Some(ui) = ui_weak.upgrade() else { return };
            start_operation(&ui, &state, &log_model, index, OpKind::Scan);
        });
    }

    // Filesystem-check callback.
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let log_model = log_model.clone();
        ui.on_fsck(move |index| {
            let Some(ui) = ui_weak.upgrade() else { return };
            start_operation(&ui, &state, &log_model, index, OpKind::Fsck);
        });
    }

    // Rebuild callback.
    {
        let ui_weak = ui.as_weak();
        let state = state.clone();
        let log_model = log_model.clone();
        ui.on_rebuild(move |index, fat32, label, surface, full_patterns| {
            let Some(ui) = ui_weak.upgrade() else { return };
            let opts = RebuildOptions {
                filesystem: if fat32 { FsKind::Fat32 } else { FsKind::Exfat },
                label: label.to_string(),
                surface_test: surface,
                surface_full_patterns: full_patterns,
            };
            start_operation(&ui, &state, &log_model, index, OpKind::Rebuild(opts));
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
        let log_model = log_model.clone();
        timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            drain_updates(&ui, &state, &log_model);
        });
    }

    ui.run()
}

/// First Log line: application started, version, and build date.
fn push_startup_log(log_model: &Rc<VecModel<LogEntry>>) {
    let msg = version::startup_log_message();
    eprintln!("[edt-disk-check] INFO {msg}");
    log_model.push(LogEntry {
        text: SharedString::from(msg),
        level: 0,
    });
}

/// Probe for every tool the app can call; warn in the Log and set the banner.
fn report_missing_tools(ui: &AppWindow, log_model: &Rc<VecModel<LogEntry>>) {
    let report = tools::check_expected_tools();
    if report.ok() {
        let msg = format!(
            "Tool check OK — all {} expected tools found.",
            tools::EXPECTED_TOOLS.len()
        );
        eprintln!("[edt-disk-check] INFO {msg}");
        log_model.push(LogEntry {
            text: SharedString::from(msg),
            level: 3,
        });
        ui.set_missing_tools_banner(SharedString::new());
        return;
    }

    let banner = report.banner_text();
    eprintln!("[edt-disk-check] WARN {banner}");
    ui.set_missing_tools_banner(SharedString::from(banner));

    for line in report.alert_text().lines() {
        eprintln!("[edt-disk-check] WARN {line}");
        log_model.push(LogEntry {
            text: SharedString::from(line),
            level: 1,
        });
    }
}

/// Re-enumerate disks and rebuild the UI device model.
fn refresh_devices(ui: &AppWindow, state: &Rc<RefCell<AppState>>) {
    let devices = match lsblk::enumerate() {
        Ok(d) => d,
        Err(e) => {
            if let Some(model) = ui
                .get_log_entries()
                .as_any()
                .downcast_ref::<VecModel<LogEntry>>()
            {
                model.push(LogEntry {
                    text: format!("Failed to enumerate disks: {e}").into(),
                    level: 2,
                });
            }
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
        can_fsck: d.can_fsck(),
        can_rebuild: d.can_rebuild(),
        is_system: d.safety.is_system,
        is_usb: d.safety.is_usb,
        is_mounted: d.safety.is_mounted,
        fsck_block_reason: d.fsck_block_reason().unwrap_or_default().into(),
        block_reason: d.rebuild_block_reason().unwrap_or_default().into(),
    }
}

/// Kick off an operation on the worker thread and mark the UI busy.
fn start_operation(
    ui: &AppWindow,
    state: &Rc<RefCell<AppState>>,
    log_model: &Rc<VecModel<LogEntry>>,
    index: i32,
    op: OpKind,
) {
    let device = {
        let st = state.borrow();
        if index < 0 || index as usize >= st.devices.len() {
            return;
        }
        let d = st.devices[index as usize].clone();
        // Op-specific guard (defensive; the UI should already prevent this):
        // scanning is allowed on any disk; fsck refuses system/OS disks;
        // rebuilding only on USB/non-system.
        let allowed = match op {
            OpKind::Scan => d.can_scan(),
            OpKind::Fsck => d.can_fsck(),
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

    // Which button to keep highlighted while the op runs: 1 scan, 2 fsck, 3 rebuild.
    let running_op = match &op {
        OpKind::Scan => 1,
        OpKind::Fsck => 2,
        OpKind::Rebuild(_) => 3,
    };

    log_model.set_vec(Vec::new());
    // Keep a breadcrumb so the Log is never blank at the start of an op.
    log_model.push(LogEntry {
        text: SharedString::from(format!(
            "--- Operation starting (USB Disk Checker {}) ---",
            version::VERSION
        )),
        level: 0,
    });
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
fn drain_updates(
    ui: &AppWindow,
    state: &Rc<RefCell<AppState>>,
    log_model: &Rc<VecModel<LogEntry>>,
) {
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
    for update in batch {
        match update {
            Update::Log(line) => {
                // Mirror to stderr so a blank on-screen Log is still diagnosable
                // from the terminal that launched `cargo run`.
                eprintln!("[edt-disk-check] UI-LOG {}", line.text);
                log_model.push(LogEntry {
                    text: SharedString::from(line.text),
                    level: level_to_int(line.level),
                });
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
                log_model.push(LogEntry {
                    text: SharedString::from(format!("Result: {}", outcome.summary)),
                    level: level_to_int(level),
                });
                summary = Some(outcome.summary);
            }
        }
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

fn level_to_int(level: LogLevel) -> i32 {
    match level {
        LogLevel::Info => 0,
        LogLevel::Warn => 1,
        LogLevel::Error => 2,
        LogLevel::Success => 3,
    }
}
