//! Non-destructive block scan using `badblocks` in strictly read-only mode.
//!
//! This uses `badblocks -sv`, which only *reads* every block and never writes
//! to the device. That keeps a failing drive fully intact so its data remains
//! recoverable. (We deliberately do not offer `badblocks -n`, whose
//! "non-destructive read-write" test still writes to every block temporarily.)

use crate::model::{Device, OpOutcome};

use super::badblocks::{self, ProgressTracker};
use super::OpContext;

/// Run a strictly read-only block scan against `device`.
pub fn run(ctx: &OpContext, device: &Device) -> OpOutcome {
    ctx.info(format!(
        "Starting read-only block scan of {} ({}) - no writes will be made.",
        device.path, device.size
    ));
    ctx.info("You will be prompted for authentication (badblocks needs root).");
    ctx.progress(0.0, "Scanning");

    let args: Vec<String> = vec![
        "-sv".to_string(),
        "-b".to_string(),
        "4096".to_string(),
        device.path.clone(),
    ];

    let mut bad_blocks: Vec<String> = Vec::new();
    let mut reported_count: Option<u64> = None;
    let mut progress = ProgressTracker::new();

    let result =
        crate::privileged::run_streaming("badblocks", &args, true, ctx.cancel_flag(), |line| {
            if let Some((fraction, detail)) = progress.observe(line) {
                ctx.progress_detail(fraction, "Scanning blocks", detail);
            }

            if let Some(n) = badblocks::parse_bad_count(line) {
                reported_count = Some(n);
            } else if badblocks::is_lba_line(line) {
                bad_blocks.push(line.trim().to_string());
            }

            // Surface meaningful narrative lines, skip pure progress noise.
            if !badblocks::is_progress_line(line) {
                ctx.info(line.to_string());
            }
        });

    let result = match result {
        Ok(r) => r,
        Err(e) => {
            ctx.error(format!("Failed to run badblocks: {e}"));
            return OpOutcome {
                success: false,
                summary: format!("Scan failed to start: {e}"),
            };
        }
    };

    if result.cancelled {
        ctx.warn("Scan cancelled by user.");
        return OpOutcome {
            success: false,
            summary: "Scan cancelled.".to_string(),
        };
    }

    if !result.status.success() {
        ctx.error(format!("badblocks exited with {}", result.status));
        return OpOutcome {
            success: false,
            summary: format!("badblocks reported failure ({}).", result.status),
        };
    }

    let count = reported_count.unwrap_or(bad_blocks.len() as u64);
    ctx.progress_detail(1.0, "Scan complete", progress.completion_detail());

    if count == 0 {
        ctx.success("Scan complete: 0 bad blocks found. Drive looks healthy.");
        OpOutcome {
            success: true,
            summary: "PASS - 0 bad blocks in read-only scan.".to_string(),
        }
    } else {
        ctx.error(format!(
            "Scan complete: {count} bad block(s) found. Do NOT trust this drive."
        ));
        if !bad_blocks.is_empty() {
            let preview: Vec<String> = bad_blocks.iter().take(20).cloned().collect();
            ctx.warn(format!(
                "Bad block LBAs (first {}): {}",
                preview.len(),
                preview.join(", ")
            ));
        }
        ctx.warn(
            "USB flash has no manageable spare-sector remapping - errors mean you should bin it. \
             Consider re-running to check for intermittent behaviour.",
        );
        OpOutcome {
            success: false,
            summary: format!("FAIL - {count} bad block(s) found."),
        }
    }
}
