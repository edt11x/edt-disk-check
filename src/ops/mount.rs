//! Shared filesystem mount/unmount helpers.
//!
//! `udisksctl` mounts as the invoking (unprivileged) user under
//! `/run/media/$USER/...`, which is exactly what we want for both the
//! read-only file test and the post-format verification.
//!
//! Destructive / repair steps also need a live "fully unmounted" guarantee
//! before writing (`ensure_unmounted`), because desktops remount USB sticks
//! between pipeline steps.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use super::OpContext;

/// Extract the mountpoint from a `udisksctl mount` success line, e.g.
/// `Mounted /dev/sdb1 at /run/media/user/USBDRIVE.` -> `/run/media/user/USBDRIVE`.
pub fn parse_mountpoint(line: &str) -> Option<String> {
    let idx = line.find(" at ")?;
    let mp = line[idx + 4..].trim().trim_end_matches('.').trim();
    if mp.is_empty() {
        None
    } else {
        Some(mp.to_string())
    }
}

/// The current mountpoint of `part` according to `findmnt`, or `None` if it is
/// not mounted. Unprivileged.
pub fn current_mountpoint(part: &str) -> Option<String> {
    let output = std::process::Command::new("findmnt")
        .args(["-n", "-r", "-o", "TARGET", "--source", part])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.to_string())
}

/// Mount `part` via udisksctl and return its mountpoint. When `read_only` is
/// set the filesystem is mounted with the `ro` option so nothing is written.
pub fn mount(
    ctx: &OpContext,
    part: &str,
    read_only: bool,
    cancel: &Arc<AtomicBool>,
) -> Option<String> {
    let _ = cancel; // cancellation is polled inside run_command via ctx.cancel_flag()
    let mut args = vec!["mount".to_string(), "-b".to_string(), part.to_string()];
    if read_only {
        args.push("-o".to_string());
        args.push("ro".to_string());
    }
    let mut mountpoint: Option<String> = None;
    let step = if read_only {
        "mount read-only (udisksctl)"
    } else {
        "mount (udisksctl)"
    };
    let res = ctx.run_command(step, "udisksctl", &args, false, |line| {
        if mountpoint.is_none() {
            if let Some(mp) = parse_mountpoint(line) {
                mountpoint = Some(mp);
            }
        }
    });
    match res {
        Ok(r) if r.success() => mountpoint,
        _ => None,
    }
}

/// Unmount `part` via udisksctl. Best-effort; returns whether it succeeded.
pub fn unmount(ctx: &OpContext, part: &str) -> bool {
    let args = ["unmount".to_string(), "-b".to_string(), part.to_string()];
    let res = ctx.run_command("unmount (udisksctl)", "udisksctl", &args, false, |_| {});
    matches!(res, Ok(r) if r.success())
}

/// Live-query every currently mounted partition under `device_path` and unmount
/// them. Re-reads `lsblk` so a desktop auto-remount between steps is caught
/// before the next write/repair. Returns `false` if anything is still mounted.
pub fn ensure_unmounted(ctx: &OpContext, device_path: &str, before_step: &str) -> bool {
    ctx.info(format!(
        "Checking that {device_path} is fully unmounted before {before_step}..."
    ));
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
/// `udisksctl unmount` as a fallback.
fn unmount_one(ctx: &OpContext, path: &str) -> bool {
    let umount_args = [path.to_string()];
    let mut umount_output: Vec<String> = Vec::new();
    let res = ctx.run_command("unmount", "umount", &umount_args, true, |line| {
        umount_output.push(line.to_string());
    });
    match res {
        Ok(r) if r.success() => return true,
        Ok(r) if r.cancelled => return false,
        Ok(_) => {
            let joined = umount_output.join("\n").to_lowercase();
            if joined.contains("not mounted") || joined.contains("no mount") {
                ctx.info(format!("{path} was already unmounted."));
                return true;
            }
            ctx.warn(format!(
                "umount of {path} did not succeed; retrying with udisksctl."
            ));
        }
        Err(e) => {
            ctx.warn(format!(
                "umount error on {path}: {e}; retrying with udisksctl."
            ));
        }
    }
    let unmount_args = ["unmount".to_string(), "-b".to_string(), path.to_string()];
    let mut udisks_output: Vec<String> = Vec::new();
    let res2 = ctx.run_command(
        "unmount (udisksctl)",
        "udisksctl",
        &unmount_args,
        false,
        |line| {
            udisks_output.push(line.to_string());
        },
    );
    match res2 {
        Ok(r) if r.success() => true,
        Ok(r) if r.cancelled => false,
        Ok(_) => {
            let joined = udisks_output.join("\n").to_lowercase();
            if joined.contains("not mounted") || joined.contains("isn't mounted") {
                ctx.info(format!("{path} was already unmounted (udisks)."));
                return true;
            }
            // Soft-fail: ensure_unmounted re-queries and decides.
            true
        }
        Err(e) => {
            ctx.error(format!("udisksctl unmount error on {path}: {e}"));
            false
        }
    }
}

/// List the device's currently mounted partitions as `path at mountpoint`.
pub fn current_mounts(device_path: &str) -> Vec<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_mountpoint_from_udisks_output() {
        assert_eq!(
            parse_mountpoint("Mounted /dev/sdb1 at /run/media/user/USBDRIVE."),
            Some("/run/media/user/USBDRIVE".to_string())
        );
        assert_eq!(
            parse_mountpoint("Mounted /dev/sda1 at /media/user/My Disk"),
            Some("/media/user/My Disk".to_string())
        );
        assert_eq!(parse_mountpoint("Object /org/.../block_devices/sdb1"), None);
        assert_eq!(parse_mountpoint(""), None);
    }
}
