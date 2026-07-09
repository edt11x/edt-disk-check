//! Background execution of a single operation on a worker thread.
//!
//! The worker owns a cancellation flag and runs the requested [`OpKind`] against
//! a device, emitting [`Update`]s over the provided channel. The UI drains that
//! channel on a timer and updates itself on the Slint event loop.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use crate::model::{Device, OpKind, Update};
use crate::ops::{self, OpContext};

/// A handle to an in-flight operation.
pub struct RunningOp {
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl RunningOp {
    /// Signal the operation to stop as soon as it can.
    pub fn cancel(&self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Drop for RunningOp {
    fn drop(&mut self) {
        self.cancel();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Start `op` against `device` on a background thread.
pub fn start(device: Device, op: OpKind, tx: Sender<Update>) -> RunningOp {
    let cancel = Arc::new(AtomicBool::new(false));
    let ctx_cancel = Arc::clone(&cancel);

    let handle = thread::spawn(move || {
        let ctx = OpContext::new(tx, ctx_cancel);
        let outcome = match &op {
            OpKind::Scan => ops::scan::run(&ctx, &device),
            OpKind::Fsck => ops::fsck::run(&ctx, &device),
            OpKind::Rebuild(opts) => ops::rebuild::run(&ctx, &device, opts),
        };
        // On a genuine failure (not a user cancellation), search the kernel log
        // for clues about why the device misbehaved.
        if !outcome.success && !ctx.is_cancelled() {
            crate::diagnostics::investigate_failure(&ctx, &device);
        }
        ctx.finish(outcome);
    });

    RunningOp {
        cancel,
        handle: Some(handle),
    }
}
