//! Standalone filesystem check: unmount the selected disk, then run the
//! appropriate `fsck` on each data filesystem.
//!
//! Unlike the read-only scan this may repair filesystem metadata (no `-n`), so
//! it is refused on system / OS-mounted disks. Unlike the destructive rebuild
//! it does not erase the drive, so non-USB disks are allowed when they are not
//! part of the running system.

use crate::model::{Device, OpOutcome};

use super::fileread::{self, FsEntry};
use super::mount;
use super::OpContext;

/// Run the filesystem-check operation against `device`.
pub fn run(ctx: &OpContext, device: &Device) -> OpOutcome {
    if !device.can_fsck() {
        let reason = device
            .fsck_block_reason()
            .unwrap_or_else(|| "filesystem check refused".to_string());
        return fail(ctx, &reason);
    }

    ctx.info(format!(
        "Filesystem check on {} ({}) — will unmount, then run fsck on each data filesystem.",
        device.path,
        device.display_model()
    ));
    ctx.progress(0.0, "Preparing");

    if !mount::ensure_unmounted(ctx, &device.path, "filesystem check (fsck)") {
        return fail(
            ctx,
            "Could not unmount before filesystem check; close file-manager windows and retry.",
        );
    }
    if ctx.is_cancelled() {
        return cancelled(ctx);
    }

    let filesystems = fileread::list_filesystems(&device.path);
    if filesystems.is_empty() {
        return fail(
            ctx,
            &format!(
                "No data filesystems found on {}. The disk may be empty, encrypted, or use an unsupported layout.",
                device.path
            ),
        );
    }

    ctx.info(format!(
        "Found {} filesystem(s) to check:",
        filesystems.len()
    ));
    for fs in &filesystems {
        ctx.info(format!("  {} ({})", fs.path, fs.fstype));
    }

    let mut clean = 0usize;
    let mut repaired_or_dirty = 0usize;
    let mut skipped = 0usize;
    let total = filesystems.len();

    for (i, fs) in filesystems.iter().enumerate() {
        if ctx.is_cancelled() {
            return cancelled(ctx);
        }
        let frac = (i as f32) / (total as f32).max(1.0);
        ctx.progress_detail(
            frac,
            "Filesystem check",
            format!("{} ({})", fs.path, fs.fstype),
        );

        // Remount races between partitions: re-confirm before each fsck.
        if !mount::ensure_unmounted(ctx, &device.path, &format!("fsck {}", fs.path)) {
            return fail(
                ctx,
                &format!(
                    "Could not keep {} unmounted before checking {}; aborting.",
                    device.path, fs.path
                ),
            );
        }

        match check_one(ctx, fs) {
            CheckResult::Clean => clean += 1,
            CheckResult::NeedsAttention => repaired_or_dirty += 1,
            CheckResult::Skipped => skipped += 1,
            CheckResult::Cancelled => return cancelled(ctx),
            CheckResult::Failed(reason) => {
                return fail(ctx, &format!("fsck failed on {}: {reason}", fs.path));
            }
        }
    }

    ctx.progress(1.0, "Done");
    let summary = format!(
        "Filesystem check complete on {}: {clean} clean, {repaired_or_dirty} with errors/repairs, {skipped} skipped.",
        device.path
    );
    if repaired_or_dirty > 0 {
        ctx.warn(summary.clone());
        ctx.info(
            "Non-zero fsck status usually means the tool found and may have fixed problems, \
             or that further manual repair is needed. Re-run the check or inspect the Log.",
        );
        OpOutcome {
            success: false,
            summary,
        }
    } else if clean == 0 && skipped > 0 {
        ctx.warn(summary.clone());
        OpOutcome {
            success: false,
            summary,
        }
    } else {
        ctx.success(summary.clone());
        OpOutcome {
            success: true,
            summary,
        }
    }
}

enum CheckResult {
    Clean,
    NeedsAttention,
    Skipped,
    Cancelled,
    Failed(String),
}

fn check_one(ctx: &OpContext, fs: &FsEntry) -> CheckResult {
    let Some((program, mut args)) = fsck_command(&fs.fstype) else {
        ctx.warn(format!(
            "Skipping {}: unsupported filesystem type `{}` (no fsck mapping).",
            fs.path, fs.fstype
        ));
        return CheckResult::Skipped;
    };
    args.push(fs.path.clone());

    ctx.info(format!(
        "Running {program} on {} (fstype {})...",
        fs.path, fs.fstype
    ));
    let res = ctx.run_command(
        &format!("filesystem check ({program} {})", fs.path),
        program,
        &args,
        true,
        |_| {},
    );
    match res {
        Ok(r) if r.cancelled => CheckResult::Cancelled,
        Ok(r) if r.success() => {
            ctx.success(format!("{}: filesystem clean.", fs.path));
            CheckResult::Clean
        }
        Ok(r) => {
            // fsck exit codes are bitmasks; non-zero often means "errors corrected"
            // or "errors remain" rather than a launch failure.
            let code = r.status.code().unwrap_or(-1);
            ctx.warn(format!(
                "{}: {program} exited with status {code} (errors found and/or repaired).",
                fs.path
            ));
            CheckResult::NeedsAttention
        }
        Err(e) => CheckResult::Failed(e),
    }
}

/// Map an lsblk `fstype` to `(program, base_args)` for a repair-capable check.
/// Returns `None` for types we do not know how to check.
pub fn fsck_command(fstype: &str) -> Option<(&'static str, Vec<String>)> {
    let t = fstype.to_ascii_lowercase();
    match t.as_str() {
        "exfat" => Some(("fsck.exfat", Vec::new())),
        "vfat" | "fat" | "fat32" | "msdos" => Some(("fsck.vfat", vec!["-a".into()])),
        "ext2" | "ext3" | "ext4" => Some(("fsck.ext4", vec!["-f".into()])),
        "ntfs" => Some(("ntfsfix", vec!["-b".into()])),
        "xfs" => Some(("xfs_repair", vec!["-n".into()])), // check-only; xfs_repair without -n needs unmounted + careful use
        "btrfs" => Some(("btrfs", vec!["check".into()])),
        _ => None,
    }
}

fn fail(ctx: &OpContext, summary: &str) -> OpOutcome {
    ctx.error(format!("FAILED: {summary}"));
    OpOutcome {
        success: false,
        summary: summary.to_string(),
    }
}

fn cancelled(ctx: &OpContext) -> OpOutcome {
    ctx.warn("Filesystem check cancelled.");
    OpOutcome {
        success: false,
        summary: "Cancelled.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fsck_command_maps_common_usb_types() {
        let (p, a) = fsck_command("exfat").unwrap();
        assert_eq!(p, "fsck.exfat");
        assert!(a.is_empty());

        let (p, a) = fsck_command("vfat").unwrap();
        assert_eq!(p, "fsck.vfat");
        assert_eq!(a, vec!["-a".to_string()]);

        let (p, a) = fsck_command("FAT32").unwrap();
        assert_eq!(p, "fsck.vfat");
        assert_eq!(a, vec!["-a".to_string()]);

        let (p, a) = fsck_command("ext4").unwrap();
        assert_eq!(p, "fsck.ext4");
        assert!(a.contains(&"-f".to_string()));
    }

    #[test]
    fn fsck_command_rejects_unknown() {
        assert!(fsck_command("crypto_LUKS").is_none());
        assert!(fsck_command("swap").is_none());
        assert!(fsck_command("").is_none());
    }
}
