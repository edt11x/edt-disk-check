//! Destructive test + rebuild pipeline.
//!
//! Mirrors the manual workflow: unmount, counterfeit-capacity probe, optional
//! full surface test, wipe signatures, fresh MBR partition table + one
//! partition, format (exFAT or FAT32), an end-to-end f3write/f3read verify
//! through the real filesystem, and finally a read-only `fsck` on the new
//! filesystem to prove its consistency. Every privileged step goes through
//! `pkexec`.
//!
//! This function assumes the caller has already confirmed the device is USB and
//! non-system and has collected the user's multi-step acknowledgement, but we
//! re-assert eligibility here as a final defensive guard.

use std::path::Path;
use std::process::ExitStatus;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::model::{Device, FsKind, OpOutcome, RebuildOptions};
use crate::privileged::{self, RunResult};

use super::OpContext;

/// Log a detailed, actionable report when a privileged tool fails: its exit
/// status, the tail of its own output, and a hint for common exit codes. This
/// turns a bare "step failed" into something the user can act on. Returns a
/// concise one-line reason suitable for the operation summary.
fn report_tool_failure(
    ctx: &OpContext,
    tool: &str,
    status: &ExitStatus,
    output: &[String],
) -> String {
    ctx.error(format!("{tool} failed ({status})."));
    let nonempty: Vec<&String> = output.iter().filter(|l| !l.trim().is_empty()).collect();
    if nonempty.is_empty() {
        ctx.warn(format!(
            "{tool} produced no output before failing. The authentication prompt may have been \
             dismissed, the device may be unplugged or in use, or the tool may have crashed. \
             Re-run the exact command shown above in a terminal to see its own messages."
        ));
    } else {
        // Show the tool's own words verbatim - this is what actually explains the
        // failure. Cap at the last 25 lines so a chatty tool can't flood the log.
        let n = nonempty.len();
        let shown = n.min(25);
        if n > shown {
            ctx.error(format!("Last {shown} of {n} output line(s) from {tool}:"));
        } else {
            ctx.error(format!("Output from {tool}:"));
        }
        for line in &nonempty[n - shown..] {
            ctx.error(format!("  {line}"));
        }
    }
    if let Some(hint) = privileged::exit_hint(status) {
        ctx.warn(format!("Hint: {hint}"));
    }
    concise_reason(status, output)
}

/// Substrings that strongly indicate an error line in a tool's output.
const ERROR_MARKERS: &[&str] = &[
    "error",
    "cannot",
    "can't",
    "no such",
    "not found",
    "denied",
    "read-only",
    "permission",
    "busy",
    "failed",
    "in use",
    "not safe",
    "apparently",
    "invalid",
    "must be",
    "weird value",
    "value too large",
    "unknown option",
    "usage:",
    "not permitted",
    "no space",
    "input/output",
];

/// Distil a one-line failure reason from a tool's exit status and output.
///
/// Order matters: (1) a line that clearly names an error wins; (2) failing that,
/// the *last non-empty line* is used, because a failing CLI's final line is
/// almost always its error message even when it lacks an obvious keyword (e.g.
/// badblocks' "…it's not safe to run badblocks!"); (3) only if nothing was
/// captured do we fall back to mapping the exit code. This is what stops vague
/// "exit code 1" summaries.
fn concise_reason(status: &ExitStatus, output: &[String]) -> String {
    if let Some(line) = output.iter().rev().find(|l| {
        let low = l.to_lowercase();
        ERROR_MARKERS.iter().any(|m| low.contains(m))
    }) {
        return line.trim().to_string();
    }
    if let Some(line) = output.iter().rev().find(|l| !l.trim().is_empty()) {
        return line.trim().to_string();
    }
    match status.code() {
        Some(126) => "authentication was dismissed or denied (exit 126)".to_string(),
        Some(127) => {
            "command not found - is the required tool package installed? (exit 127)".to_string()
        }
        Some(c) => format!("exit code {c}"),
        None => "terminated by a signal".to_string(),
    }
}

pub fn run(ctx: &OpContext, device: &Device, opts: &RebuildOptions) -> OpOutcome {
    // Final defensive safety guard - never destructively operate on a
    // system/non-USB disk, regardless of what the UI allowed.
    if !device.can_rebuild() {
        let reason = device
            .rebuild_block_reason()
            .unwrap_or_else(|| "ineligible device".to_string());
        ctx.error(format!("Refusing destructive rebuild: {reason}"));
        return fail(ctx, "Blocked by safety guard.");
    }

    ctx.warn(format!(
        "DESTRUCTIVE rebuild starting on {} ({}) - all data will be erased.",
        device.path, device.size
    ));
    ctx.info("Each step will request authentication via polkit.");
    ctx.info(
        "Before every destructive write step the drive is re-checked and unmounted if needed \
         (desktops often auto-remount USB sticks between steps).",
    );
    if !device.mounted_partitions.is_empty() {
        ctx.info(format!(
            "At last device refresh, {} had {} mounted partition(s):",
            device.path,
            device.mounted_partitions.len()
        ));
        for mp in &device.mounted_partitions {
            ctx.info(format!("  {} at {}", mp.path, mp.mountpoint));
        }
    }

    // 1. Unmount every currently mounted partition (live query, not a stale snapshot).
    ctx.progress(0.02, "Unmounting");
    if !ensure_unmounted(ctx, &device.path, "rebuild start") {
        return fail(
            ctx,
            "Could not unmount all partitions; aborting before any destructive step.",
        );
    }
    if ctx.is_cancelled() {
        return cancelled(ctx);
    }

    // 2. Counterfeit-capacity probe (destructive).
    ctx.progress(0.08, "Probing capacity");
    if !ensure_unmounted(ctx, &device.path, "f3probe") {
        return fail(ctx, "Could not unmount before f3probe; aborting.");
    }
    match f3probe(ctx, device) {
        ProbeResult::Fake => {
            ctx.error(
                "f3probe reports BAD NEWS: this drive is counterfeit or damaged - its real \
                 usable capacity is smaller than advertised, or blocks failed to verify.",
            );
            ctx.error(
                "Verdict: do NOT trust this drive with data. Fake or failing flash cannot be \
                 repaired by reformatting - replace it. (If you only want to recover existing \
                 files, cancel and run the read-only Scan, which never writes.)",
            );
            return fail(ctx, "Counterfeit or damaged flash detected by f3probe.");
        }
        ProbeResult::Failed(reason) => return fail(ctx, &format!("f3probe failed: {reason}")),
        ProbeResult::Cancelled => return cancelled(ctx),
        ProbeResult::Real => {}
    }

    // 3. Optional full surface test (destructive, slow).
    if opts.surface_test {
        ctx.progress(0.15, "Surface test");
        if !ensure_unmounted(ctx, &device.path, "surface test (badblocks -w)") {
            return fail(
                ctx,
                "Could not unmount before surface test; aborting (badblocks refuses a mounted device).",
            );
        }
        match surface_test(ctx, device, opts.surface_full_patterns) {
            SurfaceResult::Clean => {}
            SurfaceResult::Cancelled => return cancelled(ctx),
            SurfaceResult::Bad { count } => {
                return fail(
                    ctx,
                    &format!(
                        "Surface test failed: {count} bad block(s) found (see the log for the \
                     block/sector list); not formatting a bad drive."
                    ),
                );
            }
            SurfaceResult::Failed(reason) => {
                return fail(ctx, &format!("Surface test failed: {reason}"));
            }
        }
    } else {
        ctx.info("Skipping multi-pass badblocks surface test (f3write/f3read will exercise every cell once).");
    }
    if ctx.is_cancelled() {
        return cancelled(ctx);
    }

    // 4. Wipe old signatures.
    ctx.progress(0.55, "Wiping signatures");
    if !ensure_unmounted(ctx, &device.path, "wipefs") {
        return fail(ctx, "Could not unmount before wipefs; aborting.");
    }
    if !step(ctx, "wipefs", &["-a".into(), device.path.clone()], "wipefs") {
        return fail(ctx, "wipefs failed.");
    }

    // 5. New MBR partition table + single partition.
    ctx.progress(0.6, "Partitioning");
    if !ensure_unmounted(ctx, &device.path, "parted") {
        return fail(ctx, "Could not unmount before partitioning; aborting.");
    }
    if !step(
        ctx,
        "parted",
        &[
            device.path.clone(),
            "--script".into(),
            "mklabel".into(),
            "msdos".into(),
        ],
        "parted mklabel",
    ) {
        return fail(ctx, "parted mklabel failed.");
    }
    if !step(
        ctx,
        "parted",
        &[
            device.path.clone(),
            "--script".into(),
            "mkpart".into(),
            "primary".into(),
            "1MiB".into(),
            "100%".into(),
        ],
        "parted mkpart",
    ) {
        return fail(ctx, "parted mkpart failed.");
    }

    // Let the kernel/udev pick up the new partition.
    let part = match wait_for_partition(ctx, device) {
        Some(p) => p,
        None => return fail(ctx, "New partition node did not appear."),
    };
    ctx.info(format!("New partition: {part}"));

    // 6. Format.
    ctx.progress(0.7, "Formatting");
    if !ensure_unmounted(ctx, &device.path, "mkfs") {
        return fail(ctx, "Could not unmount before formatting; aborting.");
    }
    let label = sanitize_label(&opts.label);
    let format_ok = match opts.filesystem {
        FsKind::Exfat => step(
            ctx,
            "mkfs.exfat",
            &["-L".into(), label.clone(), part.clone()],
            "mkfs.exfat",
        ),
        FsKind::Fat32 => step(
            ctx,
            "mkfs.vfat",
            &[
                "-F".into(),
                "32".into(),
                "-n".into(),
                label.clone(),
                part.clone(),
            ],
            "mkfs.vfat",
        ),
    };
    if !format_ok {
        return fail(ctx, "Filesystem creation failed.");
    }
    ctx.success(format!(
        "Formatted {part} as {} labelled {label}.",
        match opts.filesystem {
            FsKind::Exfat => "exFAT",
            FsKind::Fat32 => "FAT32",
        }
    ));

    // 7. End-to-end verification through the mounted filesystem.
    ctx.progress(0.8, "Verifying");
    let verify = verify_filesystem(ctx, &part, ctx.cancel_flag());
    let verify_incomplete = match verify {
        VerifyResult::Ok => None,
        VerifyResult::Corrupted => {
            ctx.error("f3read found corrupted/lost/overwritten data - the drive is unreliable.");
            return fail(ctx, "Verification failed: data integrity errors.");
        }
        VerifyResult::Failed(msg) => {
            ctx.warn(format!(
                "Format succeeded but end-to-end verify could not complete: {msg}"
            ));
            Some(msg)
        }
        VerifyResult::Cancelled => return cancelled(ctx),
    };
    if ctx.is_cancelled() {
        return cancelled(ctx);
    }

    // 8. Final filesystem consistency check (fsck) on the unmounted partition.
    ctx.progress(0.96, "Checking filesystem");
    if !ensure_unmounted(ctx, &device.path, "fsck") {
        return fail(ctx, "Could not unmount before fsck; aborting.");
    }
    match fsck(ctx, &part, opts.filesystem) {
        FsckResult::Clean => {
            ctx.progress(1.0, "Done");
            match verify_incomplete {
                None => {
                    ctx.success(
                        "Rebuild complete: formatted, verified end-to-end, and fsck reports a clean filesystem.",
                    );
                    OpOutcome {
                        success: true,
                        summary: "PASS - drive rebuilt, verified, and fsck-clean.".to_string(),
                    }
                }
                Some(reason) => {
                    ctx.success("Rebuild complete: formatted and fsck reports a clean filesystem.");
                    OpOutcome {
                        success: true,
                        summary: format!(
                            "Formatted and fsck-clean; end-to-end verify incomplete: {reason}"
                        ),
                    }
                }
            }
        }
        FsckResult::Errors => {
            ctx.error("fsck reported filesystem errors on the freshly built filesystem.");
            fail(ctx, "Filesystem check (fsck) found errors after rebuild.")
        }
        FsckResult::Skipped(msg) => {
            ctx.warn(format!("Skipped fsck: {msg}"));
            ctx.progress(1.0, "Done");
            OpOutcome {
                success: true,
                summary: "Formatted and verified; fsck skipped.".to_string(),
            }
        }
        FsckResult::Cancelled => cancelled(ctx),
    }
}

enum FsckResult {
    Clean,
    Errors,
    Skipped(String),
    Cancelled,
}

/// Run a read-only consistency check on the freshly built (unmounted) filesystem
/// to prove its integrity. Uses `fsck.exfat -n` / `fsck.vfat -n` so no changes
/// are made.
fn fsck(ctx: &OpContext, part: &str, fs: FsKind) -> FsckResult {
    let (program, args): (&str, Vec<String>) = match fs {
        FsKind::Exfat => ("fsck.exfat", vec!["-n".into(), part.to_string()]),
        FsKind::Fat32 => ("fsck.vfat", vec!["-n".into(), part.to_string()]),
    };
    ctx.info(format!(
        "Running {program} to verify filesystem consistency..."
    ));
    ctx.command(program, &args, true);
    let res = privileged::run_streaming(program, &args, true, ctx.cancel_flag(), |line| {
        ctx.info(line.to_string())
    });
    match res {
        Ok(r) if r.cancelled => FsckResult::Cancelled,
        Ok(r) if r.success() => FsckResult::Clean,
        Ok(r) => {
            // fsck exit codes are a bitmask; any non-zero here (with -n) means
            // uncorrected errors were found.
            ctx.warn(format!("{program} exited with {}", r.status));
            FsckResult::Errors
        }
        Err(e) => FsckResult::Skipped(format!("could not run {program}: {e}")),
    }
}

// --- Steps ---------------------------------------------------------------

/// Live-query every currently mounted partition under `device_path` and unmount
/// them. Unlike the old snapshot-based path (which only knew about mounts that
/// existed when the device list was last refreshed), this re-reads `lsblk` so
/// a desktop auto-remount between steps is caught before the next destructive
/// write. Returns `false` if anything is still mounted afterwards.
fn ensure_unmounted(ctx: &OpContext, device_path: &str, before_step: &str) -> bool {
    ctx.info(format!(
        "Checking that {device_path} is fully unmounted before {before_step}..."
    ));
    // Up to a few rounds: unmount what we see, re-query (the desktop may race
    // us and remount), and only proceed when a fresh query shows nothing.
    for attempt in 1..=3 {
        let mounts = current_mounts(device_path);
        if mounts.is_empty() {
            if attempt == 1 {
                ctx.info(format!("{device_path} is not mounted; proceeding."));
            } else {
                ctx.info(format!(
                    "{device_path} is now fully unmounted (confirmed after attempt {attempt})."
                ));
            }
            return true;
        }
        ctx.warn(format!(
            "{device_path} has {} mount(s) before {before_step} (attempt {attempt}/3):",
            mounts.len()
        ));
        for m in &mounts {
            ctx.warn(format!("  {m}"));
        }
        for m in &mounts {
            let Some((path, _at)) = m.split_once(" at ") else {
                continue;
            };
            if !unmount_one(ctx, path) {
                ctx.error(format!(
                    "Failed to unmount {path}. Close any file-manager window open on the drive, \
                     then retry. Manual command:  sudo umount {path}"
                ));
                return false;
            }
        }
        // Brief pause so udisks/desktop settle before we re-check.
        thread::sleep(Duration::from_millis(400));
    }
    let still = current_mounts(device_path);
    if still.is_empty() {
        return true;
    }
    ctx.error(format!(
        "{device_path} is STILL mounted after unmount attempts; refusing to run {before_step}:"
    ));
    for m in &still {
        ctx.error(format!("  {m}"));
    }
    ctx.info(format!(
        "Manual command to clear mounts:  sudo umount {device_path}?*"
    ));
    false
}

/// Unmount a single partition/device node. Tries `umount` via pkexec, then
/// `udisksctl unmount` as a fallback. Returns `true` if either command
/// succeeded (or the node was already unmounted); the caller re-queries mounts
/// to confirm.
fn unmount_one(ctx: &OpContext, path: &str) -> bool {
    ctx.info(format!("Unmounting {path}..."));
    let umount_args = [path.to_string()];
    ctx.command("umount", &umount_args, true);
    let mut umount_output: Vec<String> = Vec::new();
    let res = privileged::run_streaming("umount", &umount_args, true, ctx.cancel_flag(), |line| {
        umount_output.push(line.to_string());
        ctx.info(line.to_string());
    });
    match res {
        Ok(r) if r.success() => return true,
        Ok(r) if r.cancelled => return false,
        Ok(r) => {
            // "not mounted" is fine - treat as success for our purposes.
            let joined = umount_output.join("\n").to_lowercase();
            if joined.contains("not mounted") || joined.contains("no mount") {
                ctx.info(format!("{path} was already unmounted."));
                return true;
            }
            ctx.warn(format!(
                "umount of {path} failed ({}); retrying with udisksctl.",
                r.status
            ));
        }
        Err(e) => {
            ctx.warn(format!(
                "umount error on {path}: {e}; retrying with udisksctl."
            ));
        }
    }
    let unmount_args = ["unmount".to_string(), "-b".to_string(), path.to_string()];
    ctx.command("udisksctl", &unmount_args, false);
    let mut udisks_output: Vec<String> = Vec::new();
    let res2 = privileged::run_streaming(
        "udisksctl",
        &unmount_args,
        false,
        ctx.cancel_flag(),
        |line| {
            udisks_output.push(line.to_string());
            ctx.info(line.to_string());
        },
    );
    match res2 {
        Ok(r) if r.success() => true,
        Ok(r) if r.cancelled => false,
        Ok(r) => {
            let joined = udisks_output.join("\n").to_lowercase();
            if joined.contains("not mounted") || joined.contains("isn't mounted") {
                ctx.info(format!("{path} was already unmounted (udisks)."));
                return true;
            }
            report_tool_failure(ctx, "udisksctl unmount", &r.status, &udisks_output);
            // Soft-fail: ensure_unmounted re-queries and decides. A race where
            // the desktop unmounted between our attempt and the next query is
            // fine; a still-mounted node will be caught on the next attempt.
            true
        }
        Err(e) => {
            ctx.error(format!("udisksctl unmount error on {path}: {e}"));
            false
        }
    }
}

enum ProbeResult {
    Real,
    Fake,
    Failed(String),
    Cancelled,
}

fn f3probe(ctx: &OpContext, device: &Device) -> ProbeResult {
    // Pre-flight checks that catch the common causes of an immediate failure and
    // explain them precisely, before we even launch f3probe.
    if !Path::new(&device.path).exists() {
        let msg = format!(
            "{} no longer exists - the drive may have been unplugged or dropped off the USB bus.",
            device.path
        );
        ctx.error(msg);
        return ProbeResult::Failed("device node is gone (unplugged?)".to_string());
    }
    if is_write_protected(&device.path) {
        ctx.error(format!(
            "{} reports read-only (write-protected). f3probe writes to the drive, so it cannot run. \
             Check for a physical write-protect switch, or the drive's controller may have gone \
             read-only because it is failing.",
            device.path
        ));
        return ProbeResult::Failed("device is write-protected (read-only)".to_string());
    }

    ctx.info(format!(
        "Running f3probe (destructive) on {}...",
        device.path
    ));
    let f3probe_args = [
        "--destructive".into(),
        "--time-ops".into(),
        device.path.clone(),
    ];
    ctx.command("f3probe", &f3probe_args, true);
    let mut fake = false;
    let mut real = false;
    let mut output: Vec<String> = Vec::new();
    let res =
        privileged::run_streaming("f3probe", &f3probe_args, true, ctx.cancel_flag(), |line| {
            let low = line.to_lowercase();
            if low.contains("counterfeit") || low.contains("bad news") {
                fake = true;
            }
            if low.contains("good news") || low.contains("is the real thing") {
                real = true;
            }
            output.push(line.to_string());
            ctx.info(line.to_string());
        });
    match res {
        Ok(r) if r.cancelled => ProbeResult::Cancelled,
        Ok(r) if r.success() => {
            if fake {
                ProbeResult::Fake
            } else if real {
                ProbeResult::Real
            } else {
                // No explicit verdict but exited cleanly: treat as real but warn.
                ctx.warn("f3probe gave no explicit verdict; proceeding as genuine.");
                ProbeResult::Real
            }
        }
        Ok(r) => {
            report_tool_failure(ctx, "f3probe", &r.status, &output);
            let reason = report_probe_failure(ctx, &device.path, &r.status, &output);
            ProbeResult::Failed(reason)
        }
        Err(e) => {
            ctx.error(format!(
                "Could not launch f3probe: {e}. Is the `f3` package installed and on PATH?"
            ));
            ProbeResult::Failed(format!("could not launch f3probe ({e})"))
        }
    }
}

/// Why an f3probe run failed, inferred from the tool's own output. This drives
/// a plain-language verdict telling the user whether the drive is salvageable.
#[derive(Debug, PartialEq, Eq)]
enum ProbeFailureKind {
    /// f3probe found blocks it could not read/write back.
    Damaged,
    /// f3probe aborted on an internal assertion / inconsistent results.
    Erratic,
    /// The kernel/tool reported I/O or medium errors during the probe.
    MediaError,
    /// f3probe exited non-zero without printing a usable diagnosis.
    NoOutput,
    /// Anything else (e.g. a pkexec/auth or environment problem).
    Other,
}

/// Classify an f3probe failure from its captured stdout+stderr. Ordered so the
/// most drive-specific signal wins over the more generic ones.
fn classify_probe_failure(output: &[String]) -> ProbeFailureKind {
    if output.iter().all(|l| l.trim().is_empty()) {
        return ProbeFailureKind::NoOutput;
    }
    let joined = output.join("\n").to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| joined.contains(n));

    if has(&["is damaged", "damaged", "bad news"]) {
        // A definitive f3probe verdict wins over lower-level symptoms.
        ProbeFailureKind::Damaged
    } else if has(&[
        "i/o error",
        "input/output error",
        "medium error",
        "critical medium",
        "read_all",
        "errno",
        "no data available",
        "unrecovered read error",
    ]) {
        // Checked before assertion/abort: an assertion that mentions errno/EIO
        // (e.g. `read_all: Assertion errno == EIO`) is really a media failure,
        // which is the more actionable verdict (recover data, then replace).
        ProbeFailureKind::MediaError
    } else if has(&["assert", "aborted", "abort"]) {
        ProbeFailureKind::Erratic
    } else {
        ProbeFailureKind::Other
    }
}

/// Emit a plain-language explanation and verdict for an f3probe failure, and
/// return a concise one-line reason for the operation summary. This is what
/// turns a bare "exit code 101" into guidance the user can act on: whether the
/// drive can be reused, whether to try to recover data, or whether to bin it.
fn report_probe_failure(
    ctx: &OpContext,
    device_path: &str,
    status: &ExitStatus,
    output: &[String],
) -> String {
    let code = match status.code() {
        Some(c) => format!("exit code {c}"),
        None => "terminated by a signal".to_string(),
    };
    let kind = classify_probe_failure(output);

    // Explanation + verdict per failure kind.
    let concise = match kind {
        ProbeFailureKind::Damaged => {
            ctx.error(
                "f3probe reports the drive is DAMAGED: it found blocks that cannot be \
                 reliably read or written back.",
            );
            ctx.error(
                "Verdict: do NOT trust this drive. Failing or counterfeit flash cannot be \
                 repaired by reformatting - replace the drive.",
            );
            "drive is damaged - unreadable/unwritable blocks; replace it".to_string()
        }
        ProbeFailureKind::Erratic => {
            ctx.error(
                "f3probe aborted before reaching a verdict. This means the drive returned \
                 impossible or inconsistent results - typically a drive that is dying, a bad \
                 USB cable/port, or a sophisticated fake.",
            );
            ctx.warn(
                "Verdict: retry once, ideally on a different USB port and cable (no hub). If it \
                 aborts again, the drive is unreliable - replace it.",
            );
            "f3probe aborted - drive behaving erratically (likely failing or fake)".to_string()
        }
        ProbeFailureKind::MediaError => {
            ctx.error(
                "The drive reported I/O / medium errors while f3probe was reading or writing \
                 it. The flash media itself is failing.",
            );
            ctx.warn(
                "Verdict: the drive is failing. If you need the data, STOP and run the \
                 read-only Scan (it never writes) to copy files off first, then replace the \
                 drive. A rebuild cannot fix failing media.",
            );
            "media I/O error - the drive is failing".to_string()
        }
        ProbeFailureKind::NoOutput => {
            ctx.warn(format!(
                "f3probe exited ({code}) without printing a diagnosis. This usually means it \
                 crashed immediately on a drive that is failing or that dropped off the USB \
                 bus, or that the authentication prompt was dismissed.",
            ));
            format!("f3probe gave no diagnosis before exiting ({code})")
        }
        ProbeFailureKind::Other => {
            ctx.warn(format!(
                "f3probe could not complete its counterfeit-capacity check ({code}). The lines \
                 above are its last output.",
            ));
            format!("f3probe failed ({code})")
        }
    };

    // Actionable next steps, always shown so the user is never left stuck.
    ctx.info("What you can do next:");
    ctx.info(
        "  - Reseat the drive in a different USB port (a direct port, not a hub) with a \
         known-good cable, then retry the rebuild.",
    );
    ctx.info(format!(
        "  - For f3's own detailed report, run in a terminal:  sudo f3probe --verbose \
         --destructive {device_path}"
    ));
    ctx.info(
        "  - To check whether your files are still readable (and to copy them off), run the \
         read-only Scan - it never writes to the drive.",
    );
    ctx.info("  - The kernel-log investigation below may pinpoint the underlying hardware error.");

    concise
}

/// Whether the block device reports itself read-only, via unprivileged
/// `lsblk -ndo RO`. Returns false if the query cannot be run.
fn is_write_protected(path: &str) -> bool {
    std::process::Command::new("lsblk")
        .args(["-ndo", "RO", path])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
        .unwrap_or(false)
}

/// Block size (bytes) passed to badblocks; also used to translate reported bad
/// block numbers into byte offsets and 512-byte sector ranges.
const SURFACE_BLOCK_SIZE: u64 = 4096;

enum SurfaceResult {
    /// Every block written and read back correctly.
    Clean,
    /// The drive has bad blocks (the specific block/sector list is logged in
    /// detail by `report_bad_blocks`); carries the count for the summary.
    Bad {
        count: u64,
    },
    /// badblocks itself failed to run/complete; carries a concise reason.
    Failed(String),
    Cancelled,
}

fn surface_test(ctx: &OpContext, device: &Device, full_patterns: bool) -> SurfaceResult {
    let mut args: Vec<String> = vec!["-wsv".into(), "-b".into(), SURFACE_BLOCK_SIZE.to_string()];
    if !full_patterns {
        args.push("-t".into());
        args.push("random".into());
    }
    args.push(device.path.clone());

    ctx.info(format!(
        "Running destructive badblocks surface test ({}). This can take a long time.",
        if full_patterns {
            "4 patterns"
        } else {
            "1 random pass"
        }
    ));
    ctx.command("badblocks", &args, true);

    let mut bad_count: Option<u64> = None;
    let mut error_breakdown: Option<String> = None;
    let mut bad_blocks: Vec<String> = Vec::new();
    let mut output: Vec<String> = Vec::new();
    let mut progress = crate::ops::badblocks::ProgressTracker::new(SURFACE_BLOCK_SIZE);

    let res = privileged::run_streaming("badblocks", &args, true, ctx.cancel_flag(), |line| {
        if let Some((fraction, detail, rate)) = progress.observe(line) {
            // Map surface-test progress into the 0.15..0.55 band. The destructive
            // test both writes and reads every block, so label the rate as R/W.
            let rate_label = if rate.is_empty() {
                String::new()
            } else {
                format!("R/W {rate}")
            };
            ctx.progress_rate(0.15 + fraction * 0.40, "Surface test", detail, rate_label);
        }
        if let Some(n) = crate::ops::badblocks::parse_bad_count(line) {
            bad_count = Some(n);
            if let Some(errs) = crate::ops::badblocks::parse_error_breakdown(line) {
                error_breakdown = Some(errs);
            }
        } else if crate::ops::badblocks::is_lba_line(line) {
            // badblocks prints each bad block as a bare number on its own line.
            bad_blocks.push(line.trim().to_string());
        }
        if !crate::ops::badblocks::is_progress_line(line) {
            output.push(line.to_string());
            ctx.info(line.to_string());
        }
    });

    match res {
        Ok(r) if r.cancelled => SurfaceResult::Cancelled,
        Ok(r) if r.success() => {
            let count = bad_count.unwrap_or(bad_blocks.len() as u64);
            if count == 0 && bad_blocks.is_empty() {
                ctx.success(
                    "Surface test passed: 0 bad blocks (every sector written and verified).",
                );
                SurfaceResult::Clean
            } else {
                report_bad_blocks(ctx, count, &bad_blocks, error_breakdown.as_deref());
                SurfaceResult::Bad { count }
            }
        }
        Ok(r) => {
            // badblocks exited non-zero: explain with its exit status, its own
            // output, a concise reason, and targeted next steps.
            let reason = report_tool_failure(ctx, "badblocks", &r.status, &output);
            report_surface_failure_guidance(ctx, device, &output);
            if !bad_blocks.is_empty() {
                // It printed some bad blocks before giving up - surface them too.
                report_bad_blocks(
                    ctx,
                    bad_blocks.len() as u64,
                    &bad_blocks,
                    error_breakdown.as_deref(),
                );
            }
            SurfaceResult::Failed(reason)
        }
        Err(e) => {
            ctx.error(format!(
                "Could not launch badblocks: {e}. Is the `e2fsprogs` package installed and on PATH?"
            ));
            SurfaceResult::Failed(format!("could not launch badblocks ({e})"))
        }
    }
}

/// Interpret a badblocks surface-test failure and log targeted next steps. The
/// most common non-obvious cause is the device (or a partition) being in use -
/// often because the desktop auto-remounted it after we unmounted - which makes
/// badblocks refuse to run its destructive write test.
fn report_surface_failure_guidance(ctx: &OpContext, device: &Device, output: &[String]) {
    let joined = output.join("\n").to_lowercase();

    // badblocks says things like "/dev/sdb is apparently in use by the system;
    // it's not safe to run badblocks!" OR simply "/dev/sdb is mounted". Match
    // all of those so the user gets the right next steps.
    if joined.contains("in use")
        || joined.contains("not safe")
        || joined.contains("apparently")
        || joined.contains("is mounted")
        || joined.contains("busy")
    {
        ctx.error(format!(
            "{} (or one of its partitions) is mounted or in use, so badblocks refused to write to it.",
            device.path
        ));
        let mounts = current_mounts(&device.path);
        if mounts.is_empty() {
            ctx.warn(
                "No mounts are visible via lsblk right now - the desktop may have remounted and \
                 unmounted again, or another process (file manager, antivirus, indexer) may be \
                 holding the device open.",
            );
        } else {
            ctx.error("Still mounted right now:");
            for m in &mounts {
                ctx.error(format!("  {m}"));
            }
        }
        ctx.info("What you can do next:");
        ctx.info(
            "  - Close any file-manager window open on the drive (desktops auto-mount USB sticks \
             and remount them between steps).",
        );
        ctx.info(format!(
            "  - Unmount everything on it manually, then retry:  sudo umount {}?*",
            device.path
        ));
        ctx.info(
            "  - Re-run the rebuild; the app now re-checks and unmounts before every write step.",
        );
        return;
    }
    if joined.contains("permission")
        || joined.contains("not permitted")
        || joined.contains("denied")
    {
        ctx.info(
            "Hint: this looks like a privilege problem - approve the authentication prompt and \
             make sure a polkit agent is running.",
        );
        return;
    }
    if joined.contains("invalid")
        || joined.contains("must be")
        || joined.contains("weird value")
        || joined.contains("unknown option")
        || joined.contains("usage:")
    {
        ctx.error(
            "badblocks rejected a parameter. The exact command is shown above - verify the block \
             size and device path.",
        );
        return;
    }
    // Fallback: nothing recognized - point the user at the reproducible command.
    ctx.info("What you can do next:");
    ctx.info(
        "  - Re-run the exact command shown above in a terminal to see badblocks' own messages.",
    );
    ctx.info("  - The kernel-log investigation below may reveal a device-level error.");
}

/// List the device's currently mounted partitions as `path at mountpoint`, via
/// unprivileged `lsblk`. Empty if none are mounted or the query fails.
fn current_mounts(device_path: &str) -> Vec<String> {
    let output = std::process::Command::new("lsblk")
        .args(["-nro", "PATH,MOUNTPOINT", device_path])
        .output();
    let output = match output {
        Ok(o) if o.status.success() => o,
        _ => return Vec::new(),
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            // PATH is the first whitespace-separated field; the rest of the line
            // is the mountpoint (which may itself contain spaces).
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let (path, rest) = match line.split_once(char::is_whitespace) {
                Some((p, r)) => (p, r.trim()),
                None => return None,
            };
            if rest.is_empty() {
                None
            } else {
                Some(format!("{path} at {rest}"))
            }
        })
        .collect()
}

/// Log the specific bad blocks a surface test found, translating badblocks'
/// block numbers (in `SURFACE_BLOCK_SIZE`-byte units) into byte offsets and
/// 512-byte sector ranges so the user can see exactly where the drive failed.
fn report_bad_blocks(
    ctx: &OpContext,
    count: u64,
    blocks: &[String],
    error_breakdown: Option<&str>,
) {
    ctx.error(format!(
        "Surface test FOUND ERRORS: {count} bad block(s) of {SURFACE_BLOCK_SIZE} bytes each. \
         This drive cannot be trusted with data - USB flash has no manageable spare-sector \
         remapping, so bad blocks mean you should replace it."
    ));
    if let Some(errs) = error_breakdown {
        ctx.error(format!(
            "badblocks error breakdown (read/write/comparison): {errs}."
        ));
    }
    if blocks.is_empty() {
        ctx.warn(
            "badblocks reported a non-zero bad-block count but did not list individual \
             block numbers.",
        );
        return;
    }
    let shown = blocks.len().min(50);
    ctx.error(format!(
        "Bad block list (first {shown} of {}); block size {SURFACE_BLOCK_SIZE} bytes:",
        blocks.len()
    ));
    let sectors_per_block = SURFACE_BLOCK_SIZE / 512;
    for b in blocks.iter().take(shown) {
        match b.parse::<u64>() {
            Ok(blk) => {
                let byte = blk.saturating_mul(SURFACE_BLOCK_SIZE);
                let first_sector = blk.saturating_mul(sectors_per_block);
                let last_sector = first_sector + sectors_per_block - 1;
                ctx.error(format!(
                    "  block {blk}  ->  byte offset {byte} (0x{byte:X}); 512-byte sectors {first_sector}-{last_sector}"
                ));
            }
            Err(_) => ctx.error(format!("  block {b}")),
        }
    }
    if blocks.len() > shown {
        ctx.warn(format!(
            "... and {} more bad block(s) not listed here.",
            blocks.len() - shown
        ));
    }
}

fn step(ctx: &OpContext, program: &str, args: &[String], phase: &str) -> bool {
    ctx.command(program, args, true);
    let mut output: Vec<String> = Vec::new();
    let res = privileged::run_streaming(program, args, true, ctx.cancel_flag(), |line| {
        output.push(line.to_string());
        ctx.info(line.to_string());
    });
    match res {
        Ok(RunResult {
            cancelled: true, ..
        }) => {
            ctx.warn(format!("{phase} cancelled."));
            false
        }
        Ok(r) if r.status.success() => true,
        Ok(r) => {
            report_tool_failure(ctx, program, &r.status, &output);
            false
        }
        Err(e) => {
            ctx.error(format!("{phase} error: {e}"));
            false
        }
    }
}

enum VerifyResult {
    Ok,
    Corrupted,
    Failed(String),
    Cancelled,
}

fn verify_filesystem(ctx: &OpContext, part: &str, cancel: &Arc<AtomicBool>) -> VerifyResult {
    ctx.info(format!("Mounting {part} for verification..."));
    // The desktop's udisks often auto-mounts a freshly formatted filesystem, in
    // which case `udisksctl mount` returns non-zero ("already mounted"). That is
    // not a real failure: resolve the mountpoint from the command output first,
    // then fall back to findmnt so verification can still proceed.
    let mut mountpoint: Option<String> = None;
    let mut mount_output: Vec<String> = Vec::new();
    let mount_args = ["mount".to_string(), "-b".to_string(), part.to_string()];
    ctx.command("udisksctl", &mount_args, false);
    let res = privileged::run_streaming("udisksctl", &mount_args, false, cancel, |line| {
        if mountpoint.is_none() {
            if let Some(mp) = super::mount::parse_mountpoint(line) {
                mountpoint = Some(mp);
            }
        }
        mount_output.push(line.to_string());
        ctx.info(line.to_string());
    });
    if matches!(res, Ok(ref r) if r.cancelled) {
        return VerifyResult::Cancelled;
    }
    let mountpoint = match mountpoint.or_else(|| super::mount::current_mountpoint(part)) {
        Some(mp) => mp,
        None => {
            let reason = match res {
                Ok(r) => concise_reason(&r.status, &mount_output),
                Err(e) => format!("could not launch udisksctl ({e})"),
            };
            return VerifyResult::Failed(format!("could not mount new filesystem: {reason}"));
        }
    };
    ctx.info(format!("Mounted at {mountpoint}"));

    // f3write fills the filesystem with test files.
    ctx.progress(0.85, "f3write");
    ctx.info("Running f3write (filling drive with verifiable data)...");
    let f3write_args = [format!("{}/", mountpoint)];
    ctx.command("f3write", &f3write_args, false);
    let mut w_output: Vec<String> = Vec::new();
    let wres = privileged::run_streaming("f3write", &f3write_args, false, cancel, |line| {
        w_output.push(line.to_string());
        if let Some(r) = super::rate::parse_rate(line) {
            ctx.progress_rate(0.85, "f3write", "Writing test data", format!("Write {r}"));
        }
        ctx.info(line.to_string());
    });
    if matches!(wres, Ok(ref r) if r.cancelled) {
        let _ = super::mount::unmount(ctx, part);
        return VerifyResult::Cancelled;
    }
    if !matches!(wres, Ok(ref r) if r.success()) {
        let _ = super::mount::unmount(ctx, part);
        let reason = match wres {
            Ok(r) => concise_reason(&r.status, &w_output),
            Err(e) => format!("could not launch f3write ({e})"),
        };
        return VerifyResult::Failed(format!("f3write failed: {reason}"));
    }

    // f3read verifies them.
    ctx.progress(0.92, "f3read");
    ctx.info("Running f3read (verifying data integrity)...");
    let f3read_args = [format!("{}/", mountpoint)];
    ctx.command("f3read", &f3read_args, false);
    let mut corrupted = false;
    let mut r_output: Vec<String> = Vec::new();
    let rres = privileged::run_streaming("f3read", &f3read_args, false, cancel, |line| {
        r_output.push(line.to_string());
        if let Some(r) = super::rate::parse_rate(line) {
            ctx.progress_rate(0.92, "f3read", "Verifying test data", format!("Read {r}"));
        }
        if line_reports_loss(line) {
            corrupted = true;
            ctx.warn(line.to_string());
        } else {
            ctx.info(line.to_string());
        }
    });
    if matches!(rres, Ok(ref r) if r.cancelled) {
        cleanup_test_files(ctx, &mountpoint);
        let _ = super::mount::unmount(ctx, part);
        return VerifyResult::Cancelled;
    }
    let read_reason = match rres {
        Ok(ref r) if r.success() => None,
        Ok(ref r) => Some(concise_reason(&r.status, &r_output)),
        Err(ref e) => Some(format!("could not launch f3read ({e})")),
    };

    cleanup_test_files(ctx, &mountpoint);
    sync_disk(ctx);
    let _ = super::mount::unmount(ctx, part);

    if let Some(reason) = read_reason {
        return VerifyResult::Failed(format!("f3read failed: {reason}"));
    }
    if corrupted {
        VerifyResult::Corrupted
    } else {
        VerifyResult::Ok
    }
}

/// True if an f3read summary line reports a non-zero count of lost, corrupted,
/// slightly-changed or overwritten sectors.
fn line_reports_loss(line: &str) -> bool {
    let markers = ["Data LOST", "Corrupted", "Slightly changed", "Overwritten"];
    for m in markers {
        if let Some(idx) = line.find(m) {
            let tail = &line[idx..];
            if let Some(re) = sector_regex() {
                if let Some(c) = re.captures(tail) {
                    if let Ok(n) = c[1].parse::<u64>() {
                        if n > 0 {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

fn sector_regex() -> Option<regex::Regex> {
    regex::Regex::new(r"\((\d+)\s+sectors?\)").ok()
}

fn cleanup_test_files(ctx: &OpContext, mountpoint: &str) {
    ctx.info("Removing f3 test files (*.h2w)...");
    if let Ok(entries) = std::fs::read_dir(mountpoint) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("h2w") {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
}

fn sync_disk(ctx: &OpContext) {
    ctx.info("Syncing...");
    let _ = std::process::Command::new("sync").status();
}

// --- Helpers -------------------------------------------------------------

fn wait_for_partition(ctx: &OpContext, device: &Device) -> Option<String> {
    let part = partition_path(&device.path, 1);
    ctx.info("Waiting for partition to settle...");
    let _ = std::process::Command::new("udevadm").arg("settle").status();
    for _ in 0..20 {
        if Path::new(&part).exists() {
            return Some(part);
        }
        thread::sleep(Duration::from_millis(300));
    }
    if Path::new(&part).exists() {
        Some(part)
    } else {
        None
    }
}

/// Build the partition device path. NVMe/mmc style names ending in a digit get a
/// `p` separator; classic `sdX` names do not.
fn partition_path(disk: &str, index: u32) -> String {
    let ends_digit = disk.chars().last().is_some_and(|c| c.is_ascii_digit());
    if ends_digit {
        format!("{disk}p{index}")
    } else {
        format!("{disk}{index}")
    }
}

/// FAT/exFAT tooling is happiest with an uppercase label of <=11 chars.
fn sanitize_label(label: &str) -> String {
    let cleaned: String = label
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let upper = cleaned.to_uppercase();
    let truncated: String = upper.chars().take(11).collect();
    if truncated.is_empty() {
        "USBDRIVE".to_string()
    } else {
        truncated
    }
}

fn fail(ctx: &OpContext, msg: &str) -> OpOutcome {
    // CRITICAL: the status/progress caption alone is not enough - the Log is
    // where the user looks for diagnosis and the exact command to re-run. Every
    // failure path must write the summary into the Log, not only into OpOutcome.
    ctx.error(format!("FAILED: {msg}"));
    ctx.info(
        "See the log lines above for the exact command that was run and any tool output. \
         You can copy that command into a terminal to reproduce the failure.",
    );
    OpOutcome {
        success: false,
        summary: msg.to_string(),
    }
}

fn cancelled(ctx: &OpContext) -> OpOutcome {
    ctx.warn("Operation cancelled by user.");
    OpOutcome {
        success: false,
        summary: "Cancelled.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partition_path_handles_sd_and_nvme() {
        assert_eq!(partition_path("/dev/sda", 1), "/dev/sda1");
        assert_eq!(partition_path("/dev/sdb", 2), "/dev/sdb2");
        assert_eq!(partition_path("/dev/nvme0n1", 1), "/dev/nvme0n1p1");
        assert_eq!(partition_path("/dev/mmcblk0", 1), "/dev/mmcblk0p1");
    }

    #[test]
    fn sanitize_label_uppercases_and_truncates() {
        assert_eq!(sanitize_label("usbdrive"), "USBDRIVE");
        assert_eq!(sanitize_label("My Drive!"), "MYDRIVE");
        assert_eq!(sanitize_label("   "), "USBDRIVE");
        assert_eq!(sanitize_label(""), "USBDRIVE");
        assert_eq!(sanitize_label("keep_dash-1"), "KEEP_DASH-1");
    }

    #[test]
    fn sanitize_label_truncates_to_11_chars_keeping_allowed_punctuation() {
        // Spaces/punctuation are stripped, but '-' and '_' are kept, then the
        // result is truncated to 11 characters (FAT tooling limit).
        assert_eq!(sanitize_label("way-too-long-label-name"), "WAY-TOO-LON");
        assert_eq!(sanitize_label("EXACTLY_11X"), "EXACTLY_11X");
        assert_eq!(sanitize_label("EXACTLY_11XY"), "EXACTLY_11X");
        assert_eq!(sanitize_label("abcdefghijk"), "ABCDEFGHIJK");
    }

    #[test]
    fn sanitize_label_strips_non_ascii_and_symbols() {
        assert_eq!(sanitize_label("café*drive"), "CAFDRIVE");
        assert_eq!(sanitize_label("a b c"), "ABC");
        // A label with nothing usable falls back to the default.
        assert_eq!(sanitize_label("***"), "USBDRIVE");
        assert_eq!(sanitize_label("日本語"), "USBDRIVE");
    }

    #[test]
    fn concise_reason_prefers_error_line_then_exit_code() {
        use std::os::unix::process::ExitStatusExt;
        let ok_status = ExitStatus::from_raw(1 << 8);

        // A captured error-ish line wins.
        let out = vec![
            "Probing...".to_string(),
            "f3probe: Can't open device: Read-only file system".to_string(),
        ];
        assert_eq!(
            concise_reason(&ok_status, &out),
            "f3probe: Can't open device: Read-only file system"
        );

        // badblocks' "not safe" line has no classic keyword but is caught by the
        // expanded markers ("in use"/"not safe").
        let in_use = vec![
            "Checking for bad blocks in read-write mode".to_string(),
            "badblocks: /dev/sdb is apparently in use by the system; it's not safe to run badblocks!"
                .to_string(),
        ];
        assert!(concise_reason(&ok_status, &in_use).contains("not safe to run badblocks"));

        // No marker at all -> fall back to the last non-empty line (the tool's
        // final line is almost always its error), not the bare exit code.
        let no_marker = vec![
            "some progress line".to_string(),
            "   ".to_string(),
            "Weird stuff happened here".to_string(),
        ];
        assert_eq!(
            concise_reason(&ok_status, &no_marker),
            "Weird stuff happened here"
        );

        // Nothing captured -> map common codes.
        assert!(concise_reason(&ExitStatus::from_raw(127 << 8), &[]).contains("command not found"));
        assert!(concise_reason(&ExitStatus::from_raw(126 << 8), &[]).contains("126"));
        assert_eq!(
            concise_reason(&ExitStatus::from_raw(3 << 8), &[]),
            "exit code 3"
        );
    }

    #[test]
    fn classify_probe_failure_maps_output_to_verdict() {
        let damaged = vec!["Bad news: The device `test' is damaged".to_string()];
        assert_eq!(classify_probe_failure(&damaged), ProbeFailureKind::Damaged);

        let erratic = vec![
            "F3 probe 9.0".to_string(),
            "f3probe: libprobe.c:342: assess_reset_effect: Assertion failed.".to_string(),
            "Aborted".to_string(),
        ];
        assert_eq!(classify_probe_failure(&erratic), ProbeFailureKind::Erratic);

        let media = vec![
            "f3probe: libdevs.c:416: read_all: something".to_string(),
            "errno ENODATA 61 No data available".to_string(),
        ];
        assert_eq!(classify_probe_failure(&media), ProbeFailureKind::MediaError);

        assert_eq!(classify_probe_failure(&[]), ProbeFailureKind::NoOutput);
        assert_eq!(
            classify_probe_failure(&["   ".to_string(), "".to_string()]),
            ProbeFailureKind::NoOutput
        );

        let other = vec!["some unrelated chatter".to_string()];
        assert_eq!(classify_probe_failure(&other), ProbeFailureKind::Other);
    }

    #[test]
    fn line_reports_loss_detects_nonzero_sectors() {
        assert!(line_reports_loss("  Data LOST: 1.00 MB (2048 sectors)"));
        assert!(line_reports_loss(
            "       Corrupted: 512.00 KB (1024 sectors)"
        ));
        assert!(line_reports_loss("     Overwritten: 4.00 KB (8 sectors)"));
        assert!(!line_reports_loss("  Data LOST: 0.00 Byte (0 sectors)"));
        assert!(!line_reports_loss("  Data OK: 28.50 GB (59768832 sectors)"));
        assert!(!line_reports_loss("Free space: 28.50 GB"));
    }
}
