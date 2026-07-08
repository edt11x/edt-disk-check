//! Shared filesystem mount/unmount helpers built on `udisksctl`.
//!
//! `udisksctl` mounts as the invoking (unprivileged) user under
//! `/run/media/$USER/...`, which is exactly what we want for both the
//! read-only file test and the post-format verification.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::privileged;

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
    let mut args = vec!["mount".to_string(), "-b".to_string(), part.to_string()];
    if read_only {
        args.push("-o".to_string());
        args.push("ro".to_string());
    }
    ctx.command("udisksctl", &args, false);
    let mut mountpoint: Option<String> = None;
    let res = privileged::run_streaming("udisksctl", &args, false, cancel, |line| {
        if mountpoint.is_none() {
            if let Some(mp) = parse_mountpoint(line) {
                mountpoint = Some(mp);
            }
        }
        ctx.info(line.to_string());
    });
    match res {
        Ok(r) if r.success() => mountpoint,
        _ => None,
    }
}

/// Unmount `part` via udisksctl. Best-effort; returns whether it succeeded.
pub fn unmount(ctx: &OpContext, part: &str) -> bool {
    let args = ["unmount".to_string(), "-b".to_string(), part.to_string()];
    ctx.command("udisksctl", &args, false);
    let res = privileged::run_streaming(
        "udisksctl",
        &args,
        false,
        &Arc::new(AtomicBool::new(false)),
        |line| ctx.info(line.to_string()),
    );
    matches!(res, Ok(r) if r.success())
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
