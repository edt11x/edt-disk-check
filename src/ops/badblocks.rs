//! Shared parsing/formatting helpers for `badblocks` output.
//!
//! Both the read-only scan and the destructive surface test drive `badblocks`
//! and need to parse its progress (`X.XX% done`), total block count
//! (`Checking blocks 0 to N`), bad-block summary, and the bare LBA lines it
//! prints. This module centralises that so the two call sites stay consistent.

use std::sync::OnceLock;

use regex::Regex;

use super::rate::{format_rate, RateMeter};

/// Tracks `badblocks` progress across output lines and renders a granular
/// "processed / total blocks (percent)" detail string, plus a live throughput
/// estimate derived from the block count and wall-clock time.
pub struct ProgressTracker {
    total_blocks: Option<u64>,
    /// Bytes per block, used to convert block progress into a byte throughput.
    block_size: u64,
    meter: RateMeter,
}

impl ProgressTracker {
    /// `block_size` is the `-b` value passed to badblocks (bytes per block).
    pub fn new(block_size: u64) -> Self {
        Self {
            total_blocks: None,
            block_size,
            meter: RateMeter::new(),
        }
    }

    /// Feed one output line. Returns `Some((fraction, detail, rate))` when the
    /// line reports progress, where `fraction` is in [0.0, 1.0] and `rate` is a
    /// throughput string like `28.4 MB/s` (empty until an estimate is ready).
    pub fn observe(&mut self, line: &str) -> Option<(f32, String, String)> {
        if let Some(last) = parse_last_block(line) {
            self.total_blocks = Some(last + 1);
        }
        let pct = parse_percent(line)?;
        let rate = match self.total_blocks {
            Some(total) => {
                let done = ((pct as f64 / 100.0) * total as f64) as u64;
                let bytes = done.saturating_mul(self.block_size);
                self.meter
                    .sample(bytes)
                    .map(format_rate)
                    .unwrap_or_default()
            }
            None => String::new(),
        };
        Some((pct / 100.0, self.detail_at(pct), rate))
    }

    /// The detail string for a given percentage using the known total.
    fn detail_at(&self, pct: f32) -> String {
        match self.total_blocks {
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
        }
    }

    /// The detail string to show when the pass has completed (100%).
    pub fn completion_detail(&self) -> String {
        match self.total_blocks {
            Some(total) => format!("{0} / {0} blocks (100.0%)", group_thousands(total)),
            None => "100.0%".to_string(),
        }
    }
}

/// Parse `X.XX% done` from a progress line.
pub fn parse_percent(line: &str) -> Option<f32> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(\d+(?:\.\d+)?)% done").unwrap());
    re.captures(line)?.get(1)?.as_str().parse::<f32>().ok()
}

/// Parse the last block index from `Checking blocks 0 to N` / `From block 0 to N`.
pub fn parse_last_block(line: &str) -> Option<u64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE
        .get_or_init(|| Regex::new(r"(?:Checking blocks|From block)\s+\d+\s+to\s+(\d+)").unwrap());
    re.captures(line)?.get(1)?.as_str().parse::<u64>().ok()
}

/// Parse `N bad blocks found` from the summary line.
pub fn parse_bad_count(line: &str) -> Option<u64> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(\d+)\s+bad blocks? found").unwrap());
    re.captures(line)?.get(1)?.as_str().parse::<u64>().ok()
}

/// Parse the `(R/W/C errors)` breakdown badblocks appends to its summary line,
/// e.g. `Pass completed, 3 bad blocks found. (1/2/0 errors)` -> `1/2/0`. The
/// three counts are read / write / comparison (corruption) errors.
pub fn parse_error_breakdown(line: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\((\d+/\d+/\d+)\s+errors\)").unwrap());
    Some(re.captures(line)?.get(1)?.as_str().to_string())
}

/// True if the line is a bare number, i.e. a bad-block LBA `badblocks` prints.
pub fn is_lba_line(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())
}

/// True if a line is pure progress noise that should not be logged verbatim.
pub fn is_progress_line(line: &str) -> bool {
    line.contains("% done")
}

/// Format an integer with comma thousands separators, e.g. 30302208 -> 30,302,208.
pub fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    let len = bytes.len();
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*b as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_thousands_formats() {
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(7), "7");
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(1000), "1,000");
        assert_eq!(group_thousands(30302208), "30,302,208");
        assert_eq!(group_thousands(1234567890), "1,234,567,890");
    }

    #[test]
    fn parse_percent_extracts_value() {
        assert_eq!(
            parse_percent("30.52% done, 1:23 elapsed. (0/0/0 errors)"),
            Some(30.52)
        );
        assert_eq!(parse_percent("100% done"), Some(100.0));
        assert_eq!(parse_percent("no progress here"), None);
    }

    #[test]
    fn parse_last_block_from_both_preambles() {
        assert_eq!(
            parse_last_block("Checking blocks 0 to 30302207"),
            Some(30302207)
        );
        assert_eq!(parse_last_block("From block 0 to 12345"), Some(12345));
        assert_eq!(
            parse_last_block("Checking for bad blocks in read-only mode"),
            None
        );
    }

    #[test]
    fn parse_bad_count_handles_singular_and_plural() {
        assert_eq!(
            parse_bad_count("Pass completed, 0 bad blocks found. (0/0/0 errors)"),
            Some(0)
        );
        assert_eq!(
            parse_bad_count("Pass completed, 1 bad block found."),
            Some(1)
        );
        assert_eq!(
            parse_bad_count("Pass completed, 12 bad blocks found."),
            Some(12)
        );
        assert_eq!(parse_bad_count("checking blocks"), None);
    }

    #[test]
    fn parse_error_breakdown_extracts_rwc_counts() {
        assert_eq!(
            parse_error_breakdown("Pass completed, 0 bad blocks found. (0/0/0 errors)"),
            Some("0/0/0".to_string())
        );
        assert_eq!(
            parse_error_breakdown("Pass completed, 6 bad blocks found. (1/2/3 errors)"),
            Some("1/2/3".to_string())
        );
        assert_eq!(parse_error_breakdown("30.52% done"), None);
    }

    #[test]
    fn lba_lines_are_bare_numbers() {
        assert!(is_lba_line("  4096 "));
        assert!(is_lba_line("100"));
        assert!(!is_lba_line("30.52% done"));
        assert!(!is_lba_line(""));
        assert!(!is_lba_line("block 5"));
    }

    #[test]
    fn tracker_reports_block_counts_after_total_known() {
        let mut t = ProgressTracker::new(4096);
        // Before the total is known, percentage-only detail and no rate.
        let (frac, detail, rate) = t.observe("50.0% done").unwrap();
        assert!((frac - 0.5).abs() < f32::EPSILON);
        assert_eq!(detail, "50.0%");
        assert_eq!(rate, "");
        // Learn the total from the preamble (no progress on this line).
        assert_eq!(t.observe("Checking blocks 0 to 199"), None);
        // Now details include block counts (total = 200).
        let (frac, detail, _rate) = t.observe("50.0% done").unwrap();
        assert!((frac - 0.5).abs() < f32::EPSILON);
        assert_eq!(detail, "100 / 200 blocks (50.0%)");
        assert_eq!(t.completion_detail(), "200 / 200 blocks (100.0%)");
    }
}
