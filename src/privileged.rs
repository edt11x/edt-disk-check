//! Runner for external commands with live output streaming and cancellation.
//!
//! Privileged commands are launched through `pkexec`, which pops a graphical
//! polkit prompt and runs the target binary as root. Tools like `badblocks`,
//! `f3write` and `f3read` emit progress on stderr using carriage returns and
//! backspaces rather than newlines, so we read output byte-wise and flush a
//! "line" on any `\r`/`\n` *or* backspace-run boundary (interpreting the
//! backspaces as erases) to drive a responsive progress bar.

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

/// A human-friendly explanation for a failed command's exit code, aimed at the
/// common `pkexec`-wrapped failure modes. Returns `None` when we have nothing
/// more useful to add than the raw status.
pub fn exit_hint(status: &ExitStatus) -> Option<String> {
    match status.code() {
        Some(126) => Some(
            "polkit authentication was dismissed or you are not authorized (exit 126). \
             Re-run and approve the password prompt, and make sure a polkit agent is running."
                .to_string(),
        ),
        Some(127) => Some(
            "the command was not found (exit 127). Install the required tool package \
             (e.g. `e2fsprogs` for badblocks, `f3`, `exfatprogs`, `dosfstools`). \
             On Debian/Ubuntu many of these live in /usr/sbin — the app resolves \
             absolute paths, but a manual terminal re-run needs sbin on PATH."
                .to_string(),
        ),
        _ => None,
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

/// Spawn a thread that reads a stream byte-by-byte and forwards rendered
/// "lines" to the channel.
///
/// Chunks are flushed on `\r`/`\n`, but also on backspace boundaries: some tools
/// (notably `badblocks`) redraw an in-place progress meter using backspace
/// characters and emit *no* newline until the operation finishes. Treating a
/// backspace run as a frame boundary - and applying the erase so the buffer
/// mirrors what a terminal would show - lets live progress surface instead of
/// the UI appearing frozen for the whole scan.
fn spawn_reader<R: Read + Send + 'static>(
    mut reader: R,
    tx: mpsc::Sender<String>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut buf: Vec<u8> = Vec::new();
        let mut byte = [0u8; 1];
        // True while consuming a run of backspaces, so a completed frame is
        // emitted only once per run rather than on every backspace.
        let mut erasing = false;
        loop {
            match reader.read(&mut byte) {
                Ok(0) => break,
                Ok(_) => {
                    let b = byte[0];
                    match b {
                        b'\n' | b'\r' => {
                            if !flush(&buf, &tx) {
                                break;
                            }
                            buf.clear();
                            erasing = false;
                        }
                        0x08 => {
                            if !erasing {
                                if !flush(&buf, &tx) {
                                    break;
                                }
                                erasing = true;
                            }
                            buf.pop();
                        }
                        _ => {
                            buf.push(b);
                            erasing = false;
                        }
                    }
                }
                Err(_) => break,
            }
        }
        let _ = flush(&buf, &tx);
    })
}

/// Sanitize `buf` and send it as one chunk. Returns `false` only when the
/// receiver has hung up (so the caller should stop reading).
fn flush(buf: &[u8], tx: &mpsc::Sender<String>) -> bool {
    if buf.is_empty() {
        return true;
    }
    let line = sanitize(buf);
    if line.trim().is_empty() {
        return true;
    }
    tx.send(line).is_ok()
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn exit_hint_explains_common_pkexec_failures() {
        // 126 = not authorized / dismissed, 127 = command not found.
        assert!(exit_hint(&ExitStatus::from_raw(126 << 8))
            .unwrap()
            .contains("authentication"));
        assert!(exit_hint(&ExitStatus::from_raw(127 << 8))
            .unwrap()
            .contains("not found"));
        // Ordinary failures get no special hint.
        assert!(exit_hint(&ExitStatus::from_raw(1 << 8)).is_none());
    }

    #[test]
    fn sanitize_strips_control_chars() {
        assert_eq!(sanitize(b"hello\x08\x08world"), "helloworld");
        assert_eq!(sanitize(b"tab\there"), "tab\there");
    }

    #[test]
    fn reader_surfaces_backspace_progress_frames() {
        // Mimic badblocks: a newline preamble, then an in-place meter redrawn
        // with backspaces and no newline until "done".
        let mut data: Vec<u8> = Vec::new();
        data.extend_from_slice(b"Checking blocks 0 to 99\n");
        data.extend_from_slice(b"read-only test:  0.00% done, 0:00 elapsed");
        data.extend(std::iter::repeat_n(0x08u8, 25));
        data.extend_from_slice(b" 50.00% done, 0:05 elapsed");
        data.extend(std::iter::repeat_n(0x08u8, 26));
        data.extend_from_slice(b"done\n");

        let (tx, rx) = mpsc::channel::<String>();
        spawn_reader(std::io::Cursor::new(data), tx).join().unwrap();
        let lines: Vec<String> = rx.iter().collect();

        assert!(lines.iter().any(|l| l.contains("Checking blocks 0 to 99")));
        // Both progress frames must surface (previously neither did until EOF).
        let frames = lines.iter().filter(|l| l.contains("% done")).count();
        assert!(
            frames >= 2,
            "expected >=2 progress frames, got {frames}: {lines:?}"
        );
    }
}
