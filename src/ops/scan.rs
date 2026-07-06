//! Non-destructive block scan using `badblocks`.
//!
//! Two modes are offered (chosen in the UI):
//! * read-only  (`badblocks -sv`)  - reads every block; completely safe.
//! * non-destructive read-write (`badblocks -nsv`) - writes then restores each
//!   block, catching write-side/intermittent faults without losing data.

use std::sync::OnceLock;

use regex::Regex;

use crate::model::{Device, OpOutcome, ScanMode};

use super::OpContext;

/// Run a block scan against `device`. Returns an outcome describing the result.
pub fn run(ctx: &OpContext, device: &Device, mode: ScanMode) -> OpOutcome {
    let (flag, mode_desc) = match mode {
        ScanMode::ReadOnly => ("-sv", "read-only"),
        ScanMode::NonDestructive => ("-nsv", "non-destructive read-write"),
    };

    ctx.info(format!(
        "Starting {mode_desc} block scan of {} ({})",
        device.path, device.size
    ));
    ctx.info("You will be prompted for authentication (badblocks needs root).");
    ctx.progress(0.0, "Scanning");

    let args: Vec<String> = vec![
        flag.to_string(),
        "-b".to_string(),
        "4096".to_string(),
        device.path.clone(),
    ];

    let mut bad_blocks: Vec<String> = Vec::new();
    let mut reported_count: Option<u64> = None;
    let mut total_blocks: Option<u64> = None;

    let result = crate::privileged::run_streaming(
        "badblocks",
        &args,
        true,
        ctx.cancel_flag(),
        |line| {
            if let Some(last) = parse_last_block(line) {
                total_blocks = Some(last + 1);
            }

            if let Some(pct) = parse_percent(line) {
                let detail = match total_blocks {
                    Some(total) => {
                        let done = ((pct as f64 / 100.0) * total as f64).round() as u64;
                        format!(
                            "{} / {} blocks ({:.1}%)",
                            group_thousands(done),
                            group_thousands(total),
                            pct
                        )
                    }
                    None => format!("{pct:.1}%"),
                };
                ctx.progress_detail(pct / 100.0, "Scanning blocks", detail);
            }

            if let Some(n) = parse_bad_count(line) {
                reported_count = Some(n);
            } else if is_lba_line(line) {
                bad_blocks.push(line.trim().to_string());
            }

            // Surface meaningful narrative lines, skip pure progress noise.
            if !line.contains("% done") {
                ctx.info(line.to_string());
            }
        },
    );

    let result = match result {
        Ok(r) => r,
        Err(e) => {
            ctx.error(format!("Failed to run badblocks: {e}"));
            return OpOutcome { success: false, summary: format!("Scan failed to start: {e}") };
        }
    };

    if result.cancelled {
        ctx.warn("Scan cancelled by user.");
        return OpOutcome { success: false, summary: "Scan cancelled.".to_string() };
    }

    if !result.status.success() {
        ctx.error(format!("badblocks exited with {}", result.status));
        return OpOutcome {
            success: false,
            summary: format!("badblocks reported failure ({}).", result.status),
        };
    }

    let count = reported_count.unwrap_or(bad_blocks.len() as u64);
    let done_detail = match total_blocks {
        Some(total) => format!("{0} / {0} blocks (100.0%)", group_thousands(total)),
        None => "100.0%".to_string(),
    };
    ctx.progress_detail(1.0, "Scan complete", done_detail);

    if count == 0 {
        ctx.success("Scan complete: 0 bad blocks found. Drive looks healthy.");
        OpOutcome {
            success: true,
            summary: format!("PASS - 0 bad blocks in {mode_desc} scan."),
        }
    } else {
        ctx.error(format!(
            "Scan complete: {count} bad block(s) found. Do NOT trust this drive."
        ));
        if !bad_blocks.is_empty() {
            let preview: Vec<String> = bad_blocks.iter().take(20).cloned().collect();
            ctx.warn(format!("Bad block LBAs (first {}): {}", preview.len(), preview.join(", ")));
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

fn parse_percent(line: &str) -> Option<f32> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(\d+(?:\.\d+)?)% done").unwrap());
    re.captures(line)?.get(1)?.as_str().parse::<f32>().ok()
}

/// Parse the last block index from badblocks' "Checking blocks 0 to N" or
/// "From block 0 to N" preamble lines.
fn parse_last_block(line: &str) -> Option<u64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE
        .get_or_init(|| Regex::new(r"(?:Checking blocks|From block)\s+\d+\s+to\s+(\d+)").unwrap());
    re.captures(line)?.get(1)?.as_str().parse::<u64>().ok()
}

/// Format an integer with comma thousands separators, e.g. 30302208 -> 30,302,208.
pub fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    let len = bytes.len();
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(*b as char);
    }
    out
}

fn parse_bad_count(line: &str) -> Option<u64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(\d+)\s+bad blocks? found").unwrap());
    re.captures(line)?.get(1)?.as_str().parse::<u64>().ok()
}

/// A bare number on its own line is a bad-block LBA that badblocks prints.
fn is_lba_line(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())
}
