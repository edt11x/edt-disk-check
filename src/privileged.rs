//! Runner for external commands with live output streaming and cancellation.
//!
//! Privileged commands are launched through `pkexec`, which pops a graphical
//! polkit prompt and runs the target binary as root. Tools like `badblocks`,
//! `f3write` and `f3read` emit progress on stderr using carriage returns and
//! backspaces rather than newlines, so we read output byte-wise and flush a
//! "line" on any `\r`/`\n` boundary to drive a responsive progress bar.

use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};

/// Outcome of a command run.
pub struct RunResult {
    pub status: ExitStatus,
    pub cancelled: bool,
}

impl RunResult {
    pub fn success(&self) -> bool {
        self.status.success() && !self.cancelled
    }
}

/// Run a command, streaming each output chunk to `on_line`.
///
/// * `privileged` wraps the invocation in `pkexec`.
/// * `cancel` is polled; when set, we best-effort kill the child. Note that a
///   root child launched via `pkexec` cannot always be killed by an unprivileged
///   parent, so mid-operation cancellation is best-effort; between discrete
///   pipeline steps cancellation is reliable.
pub fn run_streaming(
    program: &str,
    args: &[String],
    privileged: bool,
    cancel: &Arc<AtomicBool>,
    mut on_line: impl FnMut(&str),
) -> Result<RunResult> {
    let (real_program, real_args) = if privileged {
        let mut a = Vec::with_capacity(args.len() + 1);
        a.push(program.to_string());
        a.extend_from_slice(args);
        ("pkexec", a)
    } else {
        (program, args.to_vec())
    };

    let mut child = Command::new(real_program)
        .args(&real_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to launch `{real_program}`"))?;

    let stdout = child.stdout.take().expect("stdout piped");
    let stderr = child.stderr.take().expect("stderr piped");

    let (tx, rx) = mpsc::channel::<String>();
    let stdout_handle = spawn_reader(stdout, tx.clone());
    let stderr_handle = spawn_reader(stderr, tx);

    let mut cancelled = false;
    loop {
        match rx.recv_timeout(Duration::from_millis(150)) {
            Ok(chunk) => on_line(&chunk),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if !cancelled && cancel.load(Ordering::Relaxed) {
            cancelled = true;
            let _ = child.kill();
        }
    }

    let _ = stdout_handle.join();
    let _ = stderr_handle.join();

    let status = child.wait().context("failed to wait on child process")?;
    Ok(RunResult { status, cancelled })
}

/// Spawn a thread that reads a stream byte-by-byte and forwards each `\r`/`\n`
/// delimited chunk (with control characters stripped) to the channel.
fn spawn_reader<R: Read + Send + 'static>(
    mut reader: R,
    tx: mpsc::Sender<String>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            match reader.read(&mut byte) {
                Ok(0) => break,
                Ok(_) => {
                    let b = byte[0];
                    if b == b'\n' || b == b'\r' {
                        if !buf.is_empty() {
                            let line = sanitize(&buf);
                            if !line.trim().is_empty() && tx.send(line).is_err() {
                                break;
                            }
                            buf.clear();
                        }
                    } else {
                        buf.push(b);
                    }
                }
                Err(_) => break,
            }
        }
        if !buf.is_empty() {
            let line = sanitize(&buf);
            if !line.trim().is_empty() {
                let _ = tx.send(line);
            }
        }
    })
}

/// Convert raw bytes to a string, dropping backspaces and other control chars.
fn sanitize(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    s.chars()
        .filter(|c| !c.is_control() || *c == '\t')
        .collect::<String>()
        .trim_end()
        .to_string()
}
