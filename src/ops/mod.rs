//! Disk operations: the non-destructive scan and the destructive rebuild
//! pipeline. Both report progress through an [`OpContext`] and honour a shared
//! cancellation flag.

pub mod badblocks;
pub mod fileread;
pub mod fsck;
pub mod mount;
pub mod rate;
pub mod rebuild;
pub mod scan;

use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::SystemTime;

use crate::model::{LogLine, OpOutcome, Update};
use crate::privileged::{self, RunResult};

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
        // Always mirror to stderr so a blank on-screen Log is still diagnosable
        // from the terminal that launched the app (`cargo run`).
        let tag = match line.level {
            crate::model::LogLevel::Info => "INFO",
            crate::model::LogLevel::Warn => "WARN",
            crate::model::LogLevel::Error => "ERR ",
            crate::model::LogLevel::Success => "OK  ",
        };
        eprintln!("[edt-disk-check] {tag} {}", line.text);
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
        let joined = args.join(" ");
        if joined.is_empty() {
            self.info(format!("$ {prefix}{program}"));
        } else {
            self.info(format!("$ {prefix}{program} {joined}"));
        }
    }

    /// Run an external command and **always** write a complete trail to the Log:
    /// step name, exact command line, live tool output (via `on_line`), and the
    /// final return code (or launch error). On non-zero exit, also dumps the
    /// captured output tail and any `pkexec` hint. This is the only supported
    /// way to invoke tools from operations - call sites must not bypass it.
    pub fn run_command(
        &self,
        step: &str,
        program: &str,
        args: &[String],
        privileged: bool,
        mut on_line: impl FnMut(&str),
    ) -> Result<RunResult, String> {
        // Resolve to an absolute path so desktop launches (PATH without /usr/sbin)
        // and pkexec still find tools like badblocks at /usr/sbin/badblocks.
        let program = crate::tools::resolve_or_name(program);
        let program = program.as_str();

        self.info(format!("--- Step: {step} ---"));
        self.command(program, args, privileged);

        let mut captured: Vec<String> = Vec::new();
        let result =
            privileged::run_streaming(program, args, privileged, self.cancel_flag(), |line| {
                // Skip pure progress-meter noise from the Log, but still forward
                // it to the caller (for progress bars / rate meters).
                if !crate::ops::badblocks::is_progress_line(line) {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        captured.push(trimmed.to_string());
                        self.info(format!("  | {trimmed}"));
                    }
                }
                on_line(line);
            });

        match result {
            Ok(r) if r.cancelled => {
                self.warn(format!(
                    "← {program}: cancelled by user (status {})",
                    format_exit(&r.status)
                ));
                Ok(r)
            }
            Ok(r) if r.status.success() => {
                self.info(format!("← {program}: OK ({})", format_exit(&r.status)));
                Ok(r)
            }
            Ok(r) => {
                self.error(format!("← {program}: FAILED ({})", format_exit(&r.status)));
                if captured.is_empty() {
                    self.warn(format!(
                        "{program} produced no output before failing. Re-run the exact `$` command \
                         shown above in a terminal to see its own messages."
                    ));
                }
                if let Some(hint) = privileged::exit_hint(&r.status) {
                    self.warn(format!("Hint: {hint}"));
                }
                Ok(r)
            }
            Err(e) => {
                self.error(format!("← {program}: could not launch: {e}"));
                self.info(format!(
                    "Re-run manually: $ {}{program} {}",
                    if privileged { "pkexec " } else { "" },
                    args.join(" ")
                ));
                Err(e.to_string())
            }
        }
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

fn format_exit(status: &ExitStatus) -> String {
    match status.code() {
        Some(c) => format!("exit {c}"),
        None => "terminated by signal".to_string(),
    }
}
