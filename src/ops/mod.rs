//! Disk operations: the non-destructive scan and the destructive rebuild
//! pipeline. Both report progress through an [`OpContext`] and honour a shared
//! cancellation flag.

pub mod rebuild;
pub mod scan;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use crate::model::{LogLine, OpOutcome, Update};

/// Handed to each operation so it can emit log lines and progress and check for
/// cancellation, without knowing anything about the UI.
#[derive(Clone)]
pub struct OpContext {
    tx: Sender<Update>,
    cancel: Arc<AtomicBool>,
}

impl OpContext {
    pub fn new(tx: Sender<Update>, cancel: Arc<AtomicBool>) -> Self {
        Self { tx, cancel }
    }

    pub fn cancel_flag(&self) -> &Arc<AtomicBool> {
        &self.cancel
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
        let _ = self.tx.send(Update::Progress {
            fraction: fraction.clamp(0.0, 1.0),
            phase: phase.into(),
            detail: detail.into(),
        });
    }

    pub fn finish(&self, outcome: OpOutcome) {
        let _ = self.tx.send(Update::Finished(outcome));
    }
}
