//! Disk operations: the non-destructive scan and the destructive rebuild
//! pipeline. Both report progress through an [`OpContext`] and honour a shared
//! cancellation flag.

pub mod badblocks;
pub mod fileread;
pub mod mount;
pub mod rate;
pub mod rebuild;
pub mod scan;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::SystemTime;

use crate::model::{LogLine, OpOutcome, Update};

/// Handed to each operation so it can emit log lines and progress and check for
/// cancellation, without knowing anything about the UI.
#[derive(Clone)]
pub struct OpContext {
    tx: Sender<Update>,
    cancel: Arc<AtomicBool>,
    /// Wall-clock time the operation started, used to scope kernel-log searches.
    start: SystemTime,
}

impl OpContext {
    pub fn new(tx: Sender<Update>, cancel: Arc<AtomicBool>) -> Self {
        Self {
            tx,
            cancel,
            start: SystemTime::now(),
        }
    }

    pub fn cancel_flag(&self) -> &Arc<AtomicBool> {
        &self.cancel
    }

    /// When this operation started (captured at construction).
    pub fn start_time(&self) -> SystemTime {
        self.start
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn log(&self, line: LogLine) {
        let _ = self.tx.send(Update::Log(line));
    }

    pub fn info(&self, text: impl Into<String>) {
        self.log(LogLine::info(text));
    }

    pub fn warn(&self, text: impl Into<String>) {
        self.log(LogLine::warn(text));
    }

    pub fn error(&self, text: impl Into<String>) {
        self.log(LogLine::error(text));
    }

    pub fn success(&self, text: impl Into<String>) {
        self.log(LogLine::success(text));
    }

    /// Log the exact command line about to run (with the `pkexec` prefix when
    /// elevated) so the user can see the parameters and reproduce it in a
    /// terminal. Central to making failures self-diagnosable.
    pub fn command(&self, program: &str, args: &[String], privileged: bool) {
        let prefix = if privileged { "pkexec " } else { "" };
        self.info(format!("$ {prefix}{program} {}", args.join(" ")));
    }

    pub fn progress(&self, fraction: f32, phase: impl Into<String>) {
        self.progress_detail(fraction, phase, String::new());
    }

    /// Emit progress with a granular detail line (e.g. block counts).
    pub fn progress_detail(
        &self,
        fraction: f32,
        phase: impl Into<String>,
        detail: impl Into<String>,
    ) {
        self.progress_rate(fraction, phase, detail, String::new());
    }

    /// Emit progress with both a granular detail line and a throughput label
    /// (e.g. `Read 28.4 MB/s`) for display on the main page.
    pub fn progress_rate(
        &self,
        fraction: f32,
        phase: impl Into<String>,
        detail: impl Into<String>,
        rate: impl Into<String>,
    ) {
        let _ = self.tx.send(Update::Progress {
            fraction: fraction.clamp(0.0, 1.0),
            phase: phase.into(),
            detail: detail.into(),
            rate: rate.into(),
        });
    }

    pub fn finish(&self, outcome: OpOutcome) {
        let _ = self.tx.send(Update::Finished(outcome));
    }
}
