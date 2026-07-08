//! Non-destructive scan in two passes, both strictly read-only.
//!
//! Pass 1 reads every block with `badblocks -sv` (raw surface). Pass 2 mounts
//! each filesystem read-only and reads every file end to end (in-process) to
//! prove the data is retrievable through the filesystem. Neither pass writes to
//! the device, so a failing drive stays intact and its data remains
//! recoverable. Because it never writes, the scan is safe on *any* disk,
//! including a mounted system disk (the block scan passes `-f` so `badblocks`
//! will run on a mounted device, and the file pass stays on the target
//! filesystem). We deliberately do not offer `badblocks -n`, whose
//! "non-destructive read-write" test still writes to every block.

use crate::model::{Device, OpOutcome};

use super::badblocks::{self, ProgressTracker};
use super::fileread::{self, FileReadOutcome};
use super::OpContext;

/// Pass 1 (block scan) shows progress across the first half of the bar; pass 2
/// (file read) across the second half.
const PASS1_END: f32 = 0.5;

/// Run the two-pass read-only scan against `device`.
pub fn run(ctx: &OpContext, device: &Device) -> OpOutcome {
    ctx.info(format!(
        "Starting read-only scan of {} ({}) - no writes will be made.",
        device.path, device.size
    ));

    // Pass 1: raw block surface scan.
    let bad_blocks = match block_scan_pass(ctx, device) {
        Pass1::Cancelled => {
            ctx.warn("Scan cancelled by user.");
            return OpOutcome {
                success: false,
                summary: "Scan cancelled.".to_string(),
            };
        }
        Pass1::FailedToStart(e) => {
            ctx.error(format!("FAILED: Scan failed to start: {e}"));
            return OpOutcome {
                success: false,
                summary: format!("Scan failed to start: {e}"),
            };
        }
        Pass1::ProcessFailed(status) => {
            ctx.error(format!("FAILED: badblocks reported failure ({status})."));
            return OpOutcome {
                success: false,
                summary: format!("badblocks reported failure ({status})."),
            };
        }
        Pass1::Ok { bad_blocks } => bad_blocks,
    };

    // Pass 2: filesystem-level file readability.
    let files = fileread::run(ctx, device, PASS1_END, 1.0);
    if files.cancelled {
        ctx.warn("Scan cancelled by user during the file-read pass.");
        return OpOutcome {
            success: false,
            summary: "Scan cancelled.".to_string(),
        };
    }

    finalize(ctx, bad_blocks, &files)
}

/// Combine the two passes into a single verdict and final progress state.
fn finalize(ctx: &OpContext, bad_blocks: u64, files: &FileReadOutcome) -> OpOutcome {
    ctx.progress_detail(1.0, "Scan complete", "Both passes finished");

    let blocks_ok = bad_blocks == 0;
    let files_ok = files.healthy();

    // Permission/other read failures are worth flagging but are not media faults.
    if !files.other_failures.is_empty() {
        ctx.warn(format!(
            "{} file(s) could not be read for non-media reasons (e.g. permissions); \
             they were not verified.",
            files.other_failures.len()
        ));
    }

    if blocks_ok && files_ok {
        let files_note = if files.no_filesystem {
            "no filesystem to read".to_string()
        } else {
            format!("{} file(s) fully readable", files.files_ok)
        };
        ctx.success(format!(
            "Scan complete: 0 bad blocks and {files_note}. Drive looks healthy."
        ));
        return OpOutcome {
            success: true,
            summary: format!("PASS - 0 bad blocks; {files_note}."),
        };
    }

    if !blocks_ok {
        ctx.error(format!(
            "Block scan found {bad_blocks} bad block(s). Do NOT trust this drive."
        ));
    }
    if !files_ok {
        ctx.error(format!(
            "{} file(s) hit read (I/O) errors: {}",
            files.io_failures.len(),
            preview(&files.io_failures)
        ));
    }
    ctx.warn(
        "USB flash has no manageable spare-sector remapping - errors mean you should bin it. \
         Consider re-running to check for intermittent behaviour.",
    );

    let mut parts = Vec::new();
    if !blocks_ok {
        parts.push(format!("{bad_blocks} bad block(s)"));
    }
    if !files_ok {
        parts.push(format!("{} unreadable file(s)", files.io_failures.len()));
    }
    OpOutcome {
        success: false,
        summary: format!("FAIL - {}.", parts.join(" + ")),
    }
}

fn preview(items: &[String]) -> String {
    let shown: Vec<String> = items.iter().take(10).cloned().collect();
    if items.len() > shown.len() {
        format!(
            "{} ... (+{} more)",
            shown.join(", "),
            items.len() - shown.len()
        )
    } else {
        shown.join(", ")
    }
}

enum Pass1 {
    Ok { bad_blocks: u64 },
    Cancelled,
    FailedToStart(String),
    ProcessFailed(String),
}

/// Pass 1: strictly read-only block scan with `badblocks -sv`.
fn block_scan_pass(ctx: &OpContext, device: &Device) -> Pass1 {
    ctx.info("Pass 1/2: reading every block with badblocks (root required).");
    ctx.progress_detail(0.0, "Scanning blocks", "Starting badblocks");

    // `-f` forces badblocks to run even when the device is mounted. This is only
    // ever a read-only test (no `-w`), so forcing past the mount check is safe
    // and is what lets us scan a mounted system disk.
    let args: Vec<String> = vec![
        "-sv".to_string(),
        "-f".to_string(),
        "-b".to_string(),
        "4096".to_string(),
        device.path.clone(),
    ];
    ctx.command("badblocks", &args, true);

    let mut bad_blocks: Vec<String> = Vec::new();
    let mut reported_count: Option<u64> = None;
    let mut progress = ProgressTracker::new(4096);

    let result =
        crate::privileged::run_streaming("badblocks", &args, true, ctx.cancel_flag(), |line| {
            if let Some((fraction, detail, rate)) = progress.observe(line) {
                let rate_label = if rate.is_empty() {
                    String::new()
                } else {
                    format!("Read {rate}")
                };
                ctx.progress_rate(fraction * PASS1_END, "Scanning blocks", detail, rate_label);
            }

            if let Some(n) = badblocks::parse_bad_count(line) {
                reported_count = Some(n);
            } else if badblocks::is_lba_line(line) {
                bad_blocks.push(line.trim().to_string());
            }

            if !badblocks::is_progress_line(line) {
                ctx.info(line.to_string());
            }
        });

    let result = match result {
        Ok(r) => r,
        Err(e) => {
            ctx.error(format!("Failed to run badblocks: {e}"));
            return Pass1::FailedToStart(e.to_string());
        }
    };

    if result.cancelled {
        return Pass1::Cancelled;
    }
    if !result.status.success() {
        ctx.error(format!("badblocks exited with {}", result.status));
        return Pass1::ProcessFailed(result.status.to_string());
    }

    let count = reported_count.unwrap_or(bad_blocks.len() as u64);
    ctx.progress_detail(
        PASS1_END,
        "Block scan complete",
        progress.completion_detail(),
    );

    if count == 0 {
        ctx.info("Pass 1 complete: 0 bad blocks at the block level.");
    } else {
        ctx.error(format!("Pass 1 found {count} bad block(s)."));
        if !bad_blocks.is_empty() {
            let shown: Vec<String> = bad_blocks.iter().take(20).cloned().collect();
            ctx.warn(format!(
                "Bad block LBAs (first {}): {}",
                shown.len(),
                shown.join(", ")
            ));
        }
    }

    Pass1::Ok { bad_blocks: count }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn preview_lists_all_when_within_cap() {
        assert_eq!(preview(&[]), "");
        assert_eq!(preview(&strings(&["/a", "/b"])), "/a, /b");
    }

    #[test]
    fn preview_truncates_and_counts_remainder() {
        let items = strings(&[
            "/1", "/2", "/3", "/4", "/5", "/6", "/7", "/8", "/9", "/10", "/11", "/12",
        ]);
        let out = preview(&items);
        assert!(out.starts_with("/1, /2,"));
        assert!(out.ends_with("... (+2 more)"));
    }
}
