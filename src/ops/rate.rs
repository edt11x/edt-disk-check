//! Throughput metering, formatting, and parsing shared by the operations.
//!
//! The scan and rebuild passes want to show the user how fast the drive is
//! being read or written (e.g. "Read 28.4 MB/s", "Write 14.5 MB/s"). For passes
//! where we know how many bytes have been processed (badblocks block counts, the
//! in-process file read) a [`RateMeter`] turns periodic cumulative-byte samples
//! into a smoothed bytes/second estimate. For tools that print their own speed
//! (f3write/f3read) [`parse_rate`] lifts it straight out of their output.

use std::sync::OnceLock;
use std::time::Instant;

use regex::Regex;

/// Smooths a byte-throughput estimate from periodic cumulative-byte samples.
///
/// It keeps an exponential moving average so the displayed rate is responsive
/// but not jittery, and tolerates the cumulative counter *resetting* (as it does
/// between `badblocks` write/read passes) by rebasing instead of reporting a
/// nonsensical negative rate.
pub struct RateMeter {
    /// The last accepted (time, cumulative-bytes) sample.
    last: Option<(Instant, u64)>,
    /// Smoothed rate in bytes/second, once we have enough signal.
    ema_bps: Option<f64>,
}

/// Weight given to the newest instantaneous rate in the moving average.
const EMA_ALPHA: f64 = 0.35;
/// Minimum spacing between accepted samples, so tiny intervals do not produce
/// wild instantaneous rates.
const MIN_SAMPLE_SECS: f64 = 0.2;

impl Default for RateMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl RateMeter {
    pub fn new() -> Self {
        Self {
            last: None,
            ema_bps: None,
        }
    }

    /// Feed the cumulative number of bytes processed so far. Returns a smoothed
    /// bytes/second estimate once one is available, else `None`.
    pub fn sample(&mut self, cumulative_bytes: u64) -> Option<f64> {
        self.sample_at(Instant::now(), cumulative_bytes)
    }

    /// Testable core of [`sample`] with an injectable clock.
    fn sample_at(&mut self, now: Instant, cumulative_bytes: u64) -> Option<f64> {
        match self.last {
            None => {
                self.last = Some((now, cumulative_bytes));
            }
            Some((t_prev, b_prev)) => {
                if cumulative_bytes < b_prev {
                    // The counter reset (e.g. a new badblocks pass). Rebase to the
                    // new low without disturbing the moving average.
                    self.last = Some((now, cumulative_bytes));
                } else {
                    let dt = now.duration_since(t_prev).as_secs_f64();
                    if dt >= MIN_SAMPLE_SECS {
                        let inst = (cumulative_bytes - b_prev) as f64 / dt;
                        self.ema_bps = Some(match self.ema_bps {
                            Some(prev) => EMA_ALPHA * inst + (1.0 - EMA_ALPHA) * prev,
                            None => inst,
                        });
                        self.last = Some((now, cumulative_bytes));
                    }
                }
            }
        }
        self.ema_bps
    }
}

/// Format a bytes/second value as a human-friendly decimal rate string, e.g.
/// `28.4 MB/s`. Uses decimal (10^n) units to match how drive speeds are quoted.
pub fn format_rate(bytes_per_sec: f64) -> String {
    let bps = bytes_per_sec.max(0.0);
    let mbps = bps / 1_000_000.0;
    if mbps >= 1000.0 {
        format!("{:.2} GB/s", mbps / 1000.0)
    } else if mbps >= 1.0 {
        format!("{mbps:.1} MB/s")
    } else {
        format!("{:.0} KB/s", bps / 1000.0)
    }
}

/// Parse a throughput like `12.34 MB/s` out of a tool's own output line (f3write
/// and f3read print these). Returns a normalized `"<value> <UNIT>/s"` string, or
/// `None` if the line carries no rate.
pub fn parse_rate(line: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"([0-9]+(?:\.[0-9]+)?)\s*([KMG]B)/s").unwrap());
    let caps = re.captures(line)?;
    let value = caps.get(1)?.as_str();
    let unit = caps.get(2)?.as_str();
    Some(format!("{value} {unit}/s"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn format_rate_scales_units() {
        assert_eq!(format_rate(28_400_000.0), "28.4 MB/s");
        assert_eq!(format_rate(14_500_000.0), "14.5 MB/s");
        assert_eq!(format_rate(512_000.0), "512 KB/s");
        assert_eq!(format_rate(2_000_000_000.0), "2.00 GB/s");
        assert_eq!(format_rate(-5.0), "0 KB/s");
    }

    #[test]
    fn parse_rate_extracts_tool_reported_speed() {
        assert_eq!(
            parse_rate("Creating file 1.h2w ... 2.15% -- 11.15 MB/s"),
            Some("11.15 MB/s".to_string())
        );
        assert_eq!(
            parse_rate("Average writing speed: 14.51 MB/s"),
            Some("14.51 MB/s".to_string())
        );
        assert_eq!(
            parse_rate("Average reading speed: 1.20 GB/s"),
            Some("1.20 GB/s".to_string())
        );
        assert_eq!(parse_rate("Free space: 28.83 GB"), None);
        assert_eq!(parse_rate("no rate here"), None);
    }

    #[test]
    fn rate_meter_estimates_and_smooths() {
        let mut m = RateMeter::new();
        let t0 = Instant::now();
        // First sample only seeds the baseline.
        assert_eq!(m.sample_at(t0, 0), None);
        // 10 MB after 1s -> ~10 MB/s.
        let r1 = m
            .sample_at(t0 + Duration::from_secs(1), 10_000_000)
            .expect("rate after first interval");
        assert!((r1 - 10_000_000.0).abs() < 1.0, "got {r1}");
        // Another 10 MB after 1s -> EMA stays around 10 MB/s.
        let r2 = m
            .sample_at(t0 + Duration::from_secs(2), 20_000_000)
            .unwrap();
        assert!((r2 - 10_000_000.0).abs() < 1_000.0, "got {r2}");
    }

    #[test]
    fn rate_meter_ignores_subsecond_noise() {
        let mut m = RateMeter::new();
        let t0 = Instant::now();
        assert_eq!(m.sample_at(t0, 0), None);
        // Too soon after the baseline: no estimate yet.
        assert_eq!(m.sample_at(t0 + Duration::from_millis(50), 5_000_000), None);
    }

    #[test]
    fn rate_meter_rebases_on_counter_reset() {
        let mut m = RateMeter::new();
        let t0 = Instant::now();
        assert_eq!(m.sample_at(t0, 0), None);
        let r1 = m
            .sample_at(t0 + Duration::from_secs(1), 10_000_000)
            .unwrap();
        assert!(r1 > 0.0);
        // Counter resets (new pass): rebase, keep the prior EMA, no panic/negative.
        let r2 = m.sample_at(t0 + Duration::from_secs(2), 0);
        assert_eq!(r2, Some(r1));
    }
}
