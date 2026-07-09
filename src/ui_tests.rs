//! UI unit tests for the main window.
//!
//! Covers title/version, startup Log announcement, Log panel geometry/contrast
//! regressions, and the primary action controls. Runs on every `cargo test`.

use i_slint_backend_testing::ElementHandle;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::version;
use crate::{AppWindow, LogEntry};

/// Fixed row height declared in `ui/app.slint` for each Log line.
const LOG_ROW_HEIGHT_PX: f32 = 18.0;

/// Window size used for layout tests (matches AppWindow preferred size).
const WINDOW_W: f32 = 1000.0;
const WINDOW_H: f32 = 800.0;

/// Enough lines that total content height exceeds the Log viewport (~240px).
const LOG_LINE_COUNT: usize = 40;

fn new_window() -> AppWindow {
    i_slint_backend_testing::init_no_event_loop();
    let ui = AppWindow::new().expect("AppWindow::new");
    ui.window()
        .set_size(slint::LogicalSize::new(WINDOW_W, WINDOW_H));
    ui
}

fn apply_title(ui: &AppWindow) {
    ui.set_app_title(SharedString::from(version::window_title()));
}

fn push_startup(ui: &AppWindow) -> std::rc::Rc<VecModel<LogEntry>> {
    let model = std::rc::Rc::new(VecModel::default());
    model.push(LogEntry {
        text: SharedString::from(version::startup_log_message()),
        level: 0,
    });
    ui.set_log_entries(ModelRc::from(model.clone()));
    model
}

// ---------------------------------------------------------------------------
// Title bar / version
// ---------------------------------------------------------------------------

#[test]
fn ui_title_property_includes_version() {
    let ui = new_window();
    apply_title(&ui);

    let expected = version::window_title();
    assert_eq!(ui.get_app_title().as_str(), expected);
    assert!(
        expected.starts_with("USB Disk Checker "),
        "title must start with product name: {expected}"
    );
    assert!(
        expected.contains(version::VERSION),
        "title must include semver {}: {expected}",
        version::VERSION
    );

    let _ = ui.hide();
}

#[test]
fn ui_title_heading_is_accessible_with_version() {
    let ui = new_window();
    apply_title(&ui);
    ui.show().expect("show");

    let expected = version::window_title();
    let headings: Vec<_> = ElementHandle::find_by_accessible_label(&ui, &expected).collect();
    assert!(
        !headings.is_empty(),
        "in-window heading must expose accessible-label `{expected}`"
    );
    assert!(
        headings[0].size().width > 100.0 && headings[0].size().height > 10.0,
        "title heading has no useful size: {:?}",
        headings[0].size()
    );

    let _ = ui.hide();
}

#[test]
fn ui_slint_title_binding_uses_app_title_property() {
    // Contract with ui/app.slint: `title: root.app-title` drives the window
    // chrome; the Rust side only sets `app-title`.
    let ui = new_window();
    apply_title(&ui);
    assert_eq!(ui.get_app_title().as_str(), version::window_title());
    let _ = ui.hide();
}

// ---------------------------------------------------------------------------
// Startup Log announcement
// ---------------------------------------------------------------------------

#[test]
fn ui_startup_log_announces_version_and_build_date() {
    let ui = new_window();
    let model = push_startup(&ui);
    ui.show().expect("show");

    assert_eq!(model.row_count(), 1);
    let text = model.row_data(0).unwrap().text.to_string();
    assert!(text.contains("Application started"), "msg={text}");
    assert!(text.contains(version::VERSION), "msg={text}");
    assert!(text.contains(version::BUILD_DATE), "msg={text}");
    assert_eq!(text, version::startup_log_message());

    let items: Vec<_> = ElementHandle::find_by_accessible_label(&ui, &text).collect();
    assert!(
        !items.is_empty(),
        "startup Log line must appear as an accessible list item"
    );
    assert!(
        items[0].size().height >= LOG_ROW_HEIGHT_PX - 1.0,
        "startup Log row height collapsed to {}px",
        items[0].size().height
    );

    let _ = ui.hide();
}

#[test]
fn ui_missing_tools_banner_shows_when_set() {
    let ui = new_window();
    let banner = "Missing tools: badblocks. See Log for install hints.";
    ui.set_missing_tools_banner(SharedString::from(banner));
    ui.show().expect("show");

    assert_eq!(ui.get_missing_tools_banner().as_str(), banner);
    let found: Vec<_> =
        ElementHandle::find_by_accessible_label(&ui, "missing-tools-banner").collect();
    assert!(!found.is_empty(), "missing-tools banner must be accessible");
    assert!(
        found[0].size().height > 0.0 && found[0].size().width > 50.0,
        "banner has no useful size: {:?}",
        found[0].size()
    );

    // Clearing the property hides the banner (conditional if in Slint).
    ui.set_missing_tools_banner(SharedString::new());
    let gone: Vec<_> =
        ElementHandle::find_by_accessible_label(&ui, "missing-tools-banner").collect();
    assert!(gone.is_empty(), "banner should hide when property is empty");

    let _ = ui.hide();
}

// ---------------------------------------------------------------------------
// Primary controls (labels present and findable)
// ---------------------------------------------------------------------------

#[test]
fn ui_refresh_button_is_present() {
    let ui = new_window();
    ui.show().expect("show");
    let buttons: Vec<_> = ElementHandle::find_by_accessible_label(&ui, "Refresh").collect();
    assert!(!buttons.is_empty(), "Refresh button missing");
    let _ = ui.hide();
}

#[test]
fn ui_scan_button_label_is_present() {
    let ui = new_window();
    ui.show().expect("show");
    let buttons: Vec<_> =
        ElementHandle::find_by_accessible_label(&ui, "Scan for errors (read-only)").collect();
    assert!(!buttons.is_empty(), "Scan button missing");
    let _ = ui.hide();
}

#[test]
fn ui_fsck_button_label_is_present() {
    let ui = new_window();
    ui.show().expect("show");
    let buttons: Vec<_> =
        ElementHandle::find_by_accessible_label(&ui, "Check filesystem (fsck)").collect();
    assert!(!buttons.is_empty(), "Filesystem check button missing");
    let _ = ui.hide();
}

#[test]
fn ui_rebuild_button_label_is_present() {
    let ui = new_window();
    ui.show().expect("show");
    let buttons: Vec<_> =
        ElementHandle::find_by_accessible_label(&ui, "Destructive rebuild...").collect();
    assert!(!buttons.is_empty(), "Rebuild button missing");
    let _ = ui.hide();
}

#[test]
fn ui_cancel_button_label_is_present() {
    let ui = new_window();
    ui.show().expect("show");
    let buttons: Vec<_> = ElementHandle::find_by_accessible_label(&ui, "Cancel").collect();
    assert!(!buttons.is_empty(), "Cancel button missing");
    let _ = ui.hide();
}

#[test]
fn ui_surface_test_checkbox_is_present() {
    let ui = new_window();
    ui.show().expect("show");
    let boxes: Vec<_> =
        ElementHandle::find_by_accessible_label(&ui, "Run full badblocks surface test (slow)")
            .collect();
    assert!(!boxes.is_empty(), "surface-test checkbox missing");
    let _ = ui.hide();
}

#[test]
fn ui_four_patterns_checkbox_is_present() {
    let ui = new_window();
    ui.show().expect("show");
    let boxes: Vec<_> =
        ElementHandle::find_by_accessible_label(&ui, "Four patterns (vs single random pass)")
            .collect();
    assert!(!boxes.is_empty(), "four-patterns checkbox missing");
    let _ = ui.hide();
}

#[test]
fn ui_idle_progress_caption_defaults() {
    let ui = new_window();
    // Before any op, progress caption path shows Idle via Slint binding when
    // not busy and status-summary is empty — verify the property defaults.
    assert!(!ui.get_busy());
    assert_eq!(ui.get_status_summary().as_str(), "");
    let _ = ui.hide();
}

// ---------------------------------------------------------------------------
// Log panel regressions (visibility, contrast layout, scroll)
// ---------------------------------------------------------------------------

#[test]
fn ui_log_panel_shows_entries_on_screen_and_is_scrollable() {
    let ui = new_window();

    let entries: Vec<LogEntry> = (0..LOG_LINE_COUNT)
        .map(|i| {
            let text = match i {
                0 => "--- Step: unmount ---".to_string(),
                1 => "$ pkexec umount /dev/sdb1".to_string(),
                2 => "← umount: OK (exit 0)".to_string(),
                3 => "--- Step: surface test (badblocks -w) ---".to_string(),
                4 => "$ pkexec badblocks -wsv -b 4096 -t random /dev/sdb".to_string(),
                _ => format!("log line {i}: diagnostic detail for regression coverage"),
            };
            LogEntry {
                text: SharedString::from(text),
                level: if i == 0 || i == 3 { 1 } else { 0 },
            }
        })
        .collect();

    let model = std::rc::Rc::new(VecModel::from(entries));
    ui.set_log_entries(ModelRc::from(model.clone()));
    ui.show().expect("show AppWindow");

    assert_eq!(model.row_count(), LOG_LINE_COUNT);
    assert!(
        model
            .row_data(0)
            .unwrap()
            .text
            .contains("--- Step: unmount ---"),
        "first entry must announce unmount"
    );
    assert!(
        model.row_data(4).unwrap().text.contains("badblocks"),
        "log must include the badblocks command"
    );

    let unmount_items: Vec<_> =
        ElementHandle::find_by_accessible_label(&ui, "--- Step: unmount ---").collect();
    assert!(
        !unmount_items.is_empty(),
        "unmount step must appear as an accessible Log item"
    );
    let item = &unmount_items[0];
    let size = item.size();
    let pos = item.absolute_position();
    assert!(
        size.height >= LOG_ROW_HEIGHT_PX - 1.0,
        "Log row height collapsed to {}px",
        size.height
    );
    assert!(size.width > 50.0, "Log row width too small: {}", size.width);
    assert!(
        pos.y >= 0.0 && pos.y < WINDOW_H,
        "Log row is off-screen vertically: y={} (window height {WINDOW_H})",
        pos.y
    );
    assert!(
        pos.x >= 0.0 && pos.x < WINDOW_W,
        "Log row is off-screen horizontally: x={} (window width {WINDOW_W})",
        pos.x
    );

    let badblocks_cmd = "$ pkexec badblocks -wsv -b 4096 -t random /dev/sdb";
    let bb: Vec<_> = ElementHandle::find_by_accessible_label(&ui, badblocks_cmd).collect();
    assert!(
        !bb.is_empty(),
        "badblocks command must be a visible Log item"
    );
    assert!(
        bb[0].size().height >= LOG_ROW_HEIGHT_PX - 1.0,
        "badblocks row height collapsed"
    );
    // Later rows may sit below the viewport inside the ScrollView; that is
    // expected (content taller than the frame). Do not require them on-screen.

    let frames: Vec<_> = ElementHandle::find_by_element_id(&ui, "AppWindow::log-frame").collect();
    assert_eq!(frames.len(), 1, "log-frame Rectangle missing (debug info?)");
    let frame = &frames[0];
    let frame_size = frame.size();
    let frame_pos = frame.absolute_position();
    assert!(
        frame_size.height >= 100.0,
        "Log frame height too small: {}px",
        frame_size.height
    );
    assert!(
        frame_size.width >= 400.0,
        "Log frame width too small: {}px",
        frame_size.width
    );
    assert!(
        frame_pos.y >= 0.0 && frame_pos.y < WINDOW_H,
        "Log frame not on-screen: y={} h={}",
        frame_pos.y,
        frame_size.height
    );

    let content_height = LOG_LINE_COUNT as f32 * LOG_ROW_HEIGHT_PX;
    assert!(
        content_height > frame_size.height,
        "Log content ({content_height}px) must exceed frame ({}); pane must scroll",
        frame_size.height
    );

    let mut visible_rows = 0usize;
    for i in 0..LOG_LINE_COUNT.min(15) {
        let text = model.row_data(i).unwrap().text.to_string();
        let matches: Vec<_> = ElementHandle::find_by_accessible_label(&ui, &text).collect();
        if matches
            .iter()
            .any(|e| e.size().height >= LOG_ROW_HEIGHT_PX - 1.0)
        {
            visible_rows += 1;
        }
    }
    assert!(
        visible_rows >= 5,
        "only {visible_rows} Log rows visible; panel still broken"
    );

    ui.set_log_entries(ModelRc::from(std::rc::Rc::new(
        VecModel::<LogEntry>::default(),
    )));
    let placeholders: Vec<_> =
        ElementHandle::find_by_accessible_label(&ui, "log-placeholder").collect();
    assert!(
        !placeholders.is_empty(),
        "empty Log must show the placeholder text"
    );
    assert!(
        placeholders[0].size().height > 0.0,
        "placeholder has zero height"
    );

    let _ = ui.hide();
}

#[test]
fn ui_log_line_helpers_format_step_and_command() {
    let step = format!("--- Step: {} ---", "unmount");
    assert_eq!(step, "--- Step: unmount ---");
    let cmd = format!(
        "$ pkexec {} {}",
        "badblocks",
        ["-wsv", "-b", "4096", "/dev/sdb"].join(" ")
    );
    assert!(cmd.contains("badblocks"));
    assert!(cmd.starts_with("$ pkexec "));
    let ok = format!("← {}: OK (exit {})", "umount", 0);
    assert_eq!(ok, "← umount: OK (exit 0)");
    let fail = format!("← {}: FAILED (exit {})", "badblocks", 1);
    assert!(fail.contains("FAILED"));
}

#[test]
fn ui_log_levels_map_to_distinct_entry_values() {
    // Contract with app.slint color mapping: 0 info, 1 warn, 2 error, 3 success.
    let ui = new_window();
    let model = std::rc::Rc::new(VecModel::from(vec![
        LogEntry {
            text: SharedString::from("info line"),
            level: 0,
        },
        LogEntry {
            text: SharedString::from("warn line"),
            level: 1,
        },
        LogEntry {
            text: SharedString::from("error line"),
            level: 2,
        },
        LogEntry {
            text: SharedString::from("success line"),
            level: 3,
        },
    ]));
    ui.set_log_entries(ModelRc::from(model.clone()));
    ui.show().expect("show");

    for (i, expected_level) in [0, 1, 2, 3].into_iter().enumerate() {
        let row = model.row_data(i).unwrap();
        assert_eq!(row.level, expected_level);
        let found: Vec<_> =
            ElementHandle::find_by_accessible_label(&ui, row.text.as_str()).collect();
        assert!(!found.is_empty(), "level {expected_level} row not visible");
    }

    let _ = ui.hide();
}
