//! Post-failure kernel-log investigation.
//!
//! When an operation fails, we look at what the kernel logged for the device
//! under test since the moment the test started. This often reveals the real
//! cause (USB resets, I/O errors, medium errors, controller timeouts, etc.).
//!
//! We prefer `journalctl -k --since <start>` because it does time-scoping for
//! us; if journalctl is unavailable we fall back to `dmesg`. Both typically
//! require root on modern distros (`kernel.dmesg_restrict=1`, journal ACLs), so
//! the reads go through the same `pkexec` path as everything else.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::Device;
use crate::ops::OpContext;
use crate::privileged;

/// Kernel-log substrings that suggest a storage/USB fault.
const ERROR_KEYWORDS: &[&str] = &[
    "i/o error",
    "buffer i/o",
    "critical medium",
    "medium error",
    "unhandled sense",
    "sense key",
    "failed command",
    "reset",
    "timeout",
    "timed out",
    "not responding",
    "device offline",
    "offlined",
    "usb disconnect",
    "device descriptor read",
    "over-current",
    "overcurrent",
    "excessive",
    "read error",
    "write error",
    "uas_",
    "csw status",
    "stall",
    "ext4-fs error",
    "exfat-fs",
    "error -",
    "rejecting i/o",
];

const MAX_LINES: usize = 40;

/// Investigate and log any kernel messages related to `device` since the test
/// started. Safe to call on any failure; logs a note if nothing is found.
pub fn investigate_failure(ctx: &OpContext, device: &Device) {
    ctx.info(format!(
        "Investigating kernel logs for {} since the test started (you may be prompted for authentication)...",
        device.path
    ));

    let since = format_since(ctx.start_time());

    // Always tell the user how to inspect the log themselves, so they have a way
    // forward even if the authentication prompt below is dismissed.
    let manual = match &since {
        Some(s) => format!("journalctl -k --since \"{s}\""),
        None => "journalctl -k -b".to_string(),
    };
    ctx.info(format!(
        "Tip: to inspect the kernel log yourself, run:  sudo {manual}   (or: sudo dmesg | tail -n 50)"
    ));

    let lines = match collect_journal(ctx.cancel_flag(), since.as_deref()) {
        Some(l) => l,
        None => match collect_dmesg(ctx.cancel_flag()) {
            Some(l) => {
                ctx.warn(
                    "journalctl unavailable; using dmesg (results are not time-scoped to this test).",
                );
                l
            }
            None => {
                ctx.warn(
                    "Could not read kernel logs here (journalctl/dmesg unavailable or the prompt \
                     was dismissed). Run the command above in a terminal to see them.",
                );
                return;
            }
        },
    };

    let matches = filter_relevant(&lines, &device.name);
    if !matches.is_empty() {
        ctx.warn(format!(
            "Found {} kernel log line(s) that may explain the failure of {}:",
            matches.len(),
            device.path
        ));
        for line in matches {
            ctx.error(format!("  {line}"));
        }
        return;
    }

    // No obvious fault keywords. Still surface recent context so the user is not
    // left with nothing - the most recent lines for the device, or failing that
    // the tail of the kernel log for this window.
    ctx.info("No storage/USB error keywords matched the kernel log for this time window.");
    let context = recent_context(&lines, &device.name, 15);
    if context.is_empty() {
        ctx.info("The kernel log had no entries for this window either.");
    } else {
        ctx.info(format!(
            "Most recent kernel log lines for context ({}):",
            context.len()
        ));
        for line in context {
            ctx.info(format!("  {line}"));
        }
    }
}

/// The most recent lines mentioning the device, or - if none mention it - the
/// tail of the whole log, capped to `max` lines. Used as a fallback so a failed
/// operation always yields *some* context.
fn recent_context(lines: &[String], device_name: &str, max: usize) -> Vec<String> {
    let dev = device_name.to_lowercase();
    let dev_lines: Vec<String> = lines
        .iter()
        .filter(|l| !dev.is_empty() && l.to_lowercase().contains(&dev))
        .cloned()
        .collect();
    let src = if dev_lines.is_empty() {
        lines
    } else {
        &dev_lines
    };
    let start = src.len().saturating_sub(max);
    src[start..].to_vec()
}

/// Format the start time as a local wall-clock string journalctl accepts,
/// backing off one second for safety. Uses `date` to avoid a timezone crate.
fn format_since(start: SystemTime) -> Option<String> {
    let secs = start
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs()
        .saturating_sub(1);
    let out = std::process::Command::new("date")
        .args(["-d", &format!("@{secs}"), "+%Y-%m-%d %H:%M:%S"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// Read kernel messages since `since` via privileged journalctl. Returns `None`
/// if journalctl could not be run at all.
fn collect_journal(cancel: &Arc<AtomicBool>, since: Option<&str>) -> Option<Vec<String>> {
    let mut args: Vec<String> = vec![
        "-k".into(),
        "--no-pager".into(),
        "-o".into(),
        "short-iso".into(),
    ];
    if let Some(s) = since {
        args.push("--since".into());
        args.push(s.to_string());
    }

    let mut lines = Vec::new();
    let res = privileged::run_streaming("journalctl", &args, true, cancel, |line| {
        lines.push(line.to_string());
    });
    match res {
        Ok(r) if r.success() => Some(lines),
        _ => None,
    }
}

/// Fallback: read the whole kernel ring buffer via privileged dmesg.
fn collect_dmesg(cancel: &Arc<AtomicBool>) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    let res = privileged::run_streaming(
        "dmesg",
        &["--time-format=iso".into()],
        true,
        cancel,
        |line| lines.push(line.to_string()),
    );
    match res {
        Ok(r) if r.success() => Some(lines),
        _ => None,
    }
}

/// Keep lines that mention the device (e.g. `sdb`, `[sdb]`, `sdb1`) or contain a
/// storage/USB error keyword. Deduplicated, capped to a sane number.
fn filter_relevant(lines: &[String], device_name: &str) -> Vec<String> {
    let dev = device_name.to_lowercase();
    let mut out = Vec::new();
    for line in lines {
        let low = line.to_lowercase();
        let mentions_device = !dev.is_empty() && low.contains(&dev);
        let has_error = ERROR_KEYWORDS.iter().any(|k| low.contains(k));
        if mentions_device || has_error {
            if !out.contains(line) {
                out.push(line.clone());
            }
            if out.len() >= MAX_LINES {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_device_and_error_lines_drops_noise() {
        let lines: Vec<String> = [
            "kernel: usb 1-1: new high-speed USB device number 5",
            "kernel: sd 2:0:0:0: [sdb] Attached SCSI removable disk",
            "kernel: I/O error, dev sdb, sector 12345",
            "kernel: EXT4-fs error (device sdb1): something bad",
            "kernel: wlan0: authenticated",
            "kernel: audit: something unrelated",
            "kernel: usb 1-1: reset high-speed USB device number 5",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();

        let got = filter_relevant(&lines, "sdb");

        assert!(got.iter().any(|l| l.contains("[sdb] Attached")));
        assert!(got.iter().any(|l| l.contains("I/O error")));
        assert!(got.iter().any(|l| l.contains("EXT4-fs error")));
        assert!(got.iter().any(|l| l.contains("reset high-speed")));
        // Unrelated lines that neither mention the device nor an error keyword.
        assert!(!got.iter().any(|l| l.contains("wlan0")));
        assert!(!got.iter().any(|l| l.contains("audit:")));
    }

    #[test]
    fn deduplicates_repeated_lines() {
        let repeated = "kernel: I/O error, dev sdb, sector 1".to_string();
        let lines = vec![repeated.clone(), repeated.clone(), repeated];
        assert_eq!(filter_relevant(&lines, "sdb").len(), 1);
    }

    #[test]
    fn recent_context_prefers_device_lines_then_falls_back_to_tail() {
        let lines: Vec<String> = [
            "kernel: line about sdb one",
            "kernel: unrelated a",
            "kernel: line about sdb two",
            "kernel: unrelated b",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();

        // Device-mentioning lines are preferred.
        let dev = recent_context(&lines, "sdb", 10);
        assert_eq!(
            dev,
            vec!["kernel: line about sdb one", "kernel: line about sdb two"]
        );

        // With no device match, the tail is returned, capped to `max`.
        let tail = recent_context(&lines, "sdz", 2);
        assert_eq!(
            tail,
            vec!["kernel: line about sdb two", "kernel: unrelated b"]
        );

        assert!(recent_context(&[], "sdb", 5).is_empty());
    }
}
