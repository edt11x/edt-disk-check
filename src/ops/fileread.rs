//! Pass 2 of the read-only scan: prove every *file* is fully readable.
//!
//! After the block-level `badblocks` pass, this mounts each filesystem on the
//! device read-only, walks it from the root, and reads every regular file end
//! to end (in-process, discarding the bytes). A block may pass a raw surface
//! scan yet still be unreadable through the filesystem (or vice-versa), so
//! exercising the actual file data is a stronger integrity guarantee. Nothing
//! is written: the filesystem is mounted `ro` and file contents are only read.

use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::model::Device;

use super::mount;
use super::rate::{format_rate, RateMeter};
use super::OpContext;

/// A mountable filesystem found on the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsEntry {
    pub path: String,
    pub fstype: String,
}

/// Result of the file-read pass.
#[derive(Debug, Default)]
pub struct FileReadOutcome {
    /// True if at least one filesystem was mounted and walked.
    pub ran: bool,
    /// True if the device had no mountable filesystem to test.
    pub no_filesystem: bool,
    pub cancelled: bool,
    pub files_total: u64,
    pub files_ok: u64,
    /// Files that failed with an I/O error (real media/read failures).
    pub io_failures: Vec<String>,
    /// Files that failed for another reason (e.g. permissions) - not a media
    /// fault, but the file could not be verified.
    pub other_failures: Vec<String>,
}

impl FileReadOutcome {
    /// The drive is healthy from this pass' perspective if no file hit an I/O
    /// error.
    pub fn healthy(&self) -> bool {
        self.io_failures.is_empty()
    }
}

struct FileItem {
    root: String,
    path: PathBuf,
}

/// Run the file-read pass, mapping its own 0..1 progress into `[lo, hi]` of the
/// overall scan progress bar.
pub fn run(ctx: &OpContext, device: &Device, lo: f32, hi: f32) -> FileReadOutcome {
    let map = |f: f32| lo + f * (hi - lo);
    let mut outcome = FileReadOutcome::default();

    ctx.info(
        "Pass 2/2: verifying every file is fully readable (read-only mount, reading every byte).",
    );
    ctx.progress_detail(map(0.0), "Reading files", "Enumerating filesystems");

    let filesystems = list_filesystems(&device.path);
    if filesystems.is_empty() {
        ctx.warn(
            "No mountable filesystem found on this device; skipping the file-read pass. \
             (The block-level scan still covered the raw media.)",
        );
        outcome.no_filesystem = true;
        return outcome;
    }

    // Mount each filesystem (read-only) and collect its regular files.
    let mut mounted_by_us: Vec<String> = Vec::new();
    let mut items: Vec<FileItem> = Vec::new();
    for fs in &filesystems {
        if ctx.is_cancelled() {
            outcome.cancelled = true;
            break;
        }
        let (mountpoint, ours) = match mount::current_mountpoint(&fs.path) {
            Some(mp) => {
                ctx.info(format!(
                    "{} already mounted at {mp}; reading in place.",
                    fs.path
                ));
                (mp, false)
            }
            None => {
                ctx.info(format!("Mounting {} read-only...", fs.path));
                match mount::mount(ctx, &fs.path, true, ctx.cancel_flag()) {
                    Some(mp) => (mp, true),
                    None => {
                        ctx.warn(format!(
                            "Could not mount {} ({}); skipping.",
                            fs.path, fs.fstype
                        ));
                        continue;
                    }
                }
            }
        };
        if ours {
            mounted_by_us.push(fs.path.clone());
        }
        ctx.info(format!("Walking {mountpoint} ({})...", fs.fstype));
        let files = walk_files(Path::new(&mountpoint));
        ctx.info(format!("Found {} file(s) under {mountpoint}.", files.len()));
        for path in files {
            items.push(FileItem {
                root: mountpoint.clone(),
                path,
            });
        }
    }

    outcome.ran = true;
    outcome.files_total = items.len() as u64;

    if items.is_empty() {
        if !outcome.cancelled {
            ctx.info("No files found to read (filesystem is empty).");
        }
        unmount_all(ctx, &mounted_by_us);
        outcome.cancelled = ctx.is_cancelled();
        return outcome;
    }

    ctx.info(format!("Reading {} file(s)...", items.len()));
    let total = items.len();
    let mut meter = RateMeter::new();
    let mut bytes_done: u64 = 0;
    for (i, item) in items.iter().enumerate() {
        if ctx.is_cancelled() {
            outcome.cancelled = true;
            break;
        }
        let rel = display_path(&item.root, &item.path);
        let frac = i as f32 / total as f32;
        let rate = match meter.sample(bytes_done) {
            Some(bps) => format!("Read {}", format_rate(bps)),
            None => String::new(),
        };
        ctx.progress_rate(
            map(frac),
            "Reading files",
            format!("{rel}  [{}/{}]", i + 1, total),
            rate,
        );
        match read_file(ctx, &item.path) {
            ReadResult::Ok(n) => {
                outcome.files_ok += 1;
                bytes_done = bytes_done.saturating_add(n);
            }
            ReadResult::IoError(msg) => {
                ctx.error(format!("UNREADABLE (I/O error): {rel} - {msg}"));
                outcome.io_failures.push(rel);
            }
            ReadResult::OtherError(msg) => {
                ctx.warn(format!("Could not read {rel}: {msg}"));
                outcome.other_failures.push(rel);
            }
            ReadResult::Cancelled => {
                outcome.cancelled = true;
                break;
            }
        }
    }

    unmount_all(ctx, &mounted_by_us);

    let detail = format!(
        "{} / {} files read OK",
        outcome.files_ok, outcome.files_total
    );
    ctx.progress_detail(map(1.0), "File read complete", detail);
    outcome
}

fn unmount_all(ctx: &OpContext, parts: &[String]) {
    for p in parts {
        ctx.info(format!("Unmounting {p}..."));
        mount::unmount(ctx, p);
    }
}

enum ReadResult {
    /// File read fully; carries the number of bytes read (for throughput).
    Ok(u64),
    IoError(String),
    OtherError(String),
    Cancelled,
}

/// Size of the throwaway buffer used to stream file contents. Also the interval
/// at which we re-check the cancellation flag while reading a large file.
const READ_CHUNK: usize = 1 << 20; // 1 MiB

/// Read the whole file end to end, discarding the bytes, to confirm every byte
/// is retrievable. Reads in-process (as the current user); cancellation is
/// checked between chunks so a huge file does not block a cancel.
fn read_file(ctx: &OpContext, path: &Path) -> ReadResult {
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => return error_result(&e),
    };
    let mut buf = vec![0u8; READ_CHUNK];
    let mut read_total: u64 = 0;
    loop {
        if ctx.is_cancelled() {
            return ReadResult::Cancelled;
        }
        match file.read(&mut buf) {
            Ok(0) => return ReadResult::Ok(read_total),
            Ok(n) => read_total = read_total.saturating_add(n as u64),
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return error_result(&e),
        }
    }
}

fn error_result(e: &std::io::Error) -> ReadResult {
    let msg = e.to_string();
    if is_media_error(e) {
        ReadResult::IoError(msg)
    } else {
        ReadResult::OtherError(msg)
    }
}

/// Whether an I/O error reflects a hardware/media read failure rather than a
/// non-media condition such as a permission or missing-file error. EIO
/// ("Input/output error") is the classic media fault; permission/not-found are
/// not media problems, and anything else during a read is treated as a fault.
fn is_media_error(e: &std::io::Error) -> bool {
    if e.raw_os_error() == Some(EIO) {
        return true;
    }
    !matches!(
        e.kind(),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
    )
}

/// `errno` for "Input/output error" on Linux.
const EIO: i32 = 5;

/// Display a file path relative to its mount root, e.g. `/photos/img.jpg`.
fn display_path(root: &str, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) => format!("/{}", rel.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Recursively collect regular files under `root`, skipping symlinks (matching
/// `find -type f`) so we never follow links out of the mounted tree or loop.
///
/// The walk stays on a *single* filesystem: any entry whose device id differs
/// from `root`'s is skipped. This is essential when the target is a system disk
/// mounted at `/` - it keeps us out of `/proc`, `/sys`, `/dev`, `/run`, nested
/// mounts, and even the USB stick itself, where reading pseudo-files could hang
/// or never terminate. It also matches `find -xdev` semantics for data drives.
fn walk_files(root: &Path) -> Vec<PathBuf> {
    let root_dev = match std::fs::metadata(root) {
        Ok(m) => m.dev(),
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            // Stay on the same filesystem: a differing device id means a nested
            // mount (procfs, sysfs, tmpfs, another disk, ...) - never descend.
            if meta.dev() != root_dev {
                continue;
            }
            let ft = meta.file_type();
            if ft.is_symlink() {
                continue;
            } else if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Enumerate mountable filesystems on `device_path` via `lsblk --json`.
pub fn list_filesystems(device_path: &str) -> Vec<FsEntry> {
    let output = Command::new("lsblk")
        .args(["--json", "-o", "PATH,TYPE,FSTYPE", device_path])
        .output();
    let output = match output {
        Ok(o) if o.status.success() => o,
        _ => return Vec::new(),
    };
    match serde_json::from_slice::<Value>(&output.stdout) {
        Ok(json) => collect_filesystems(&json),
        Err(_) => Vec::new(),
    }
}

/// Filesystem types we never try to mount as a plain data filesystem.
const NON_DATA_FSTYPES: &[&str] = &["swap", "crypto_LUKS", "LVM2_member", "linux_raid_member"];

/// Walk the lsblk JSON tree collecting nodes that carry a real filesystem.
fn collect_filesystems(json: &Value) -> Vec<FsEntry> {
    let mut out = Vec::new();
    if let Some(list) = json.get("blockdevices").and_then(Value::as_array) {
        for node in list {
            collect_node(node, &mut out);
        }
    }
    out
}

fn collect_node(node: &Value, out: &mut Vec<FsEntry>) {
    let ty = node.get("type").and_then(Value::as_str).unwrap_or("");
    let fstype = node.get("fstype").and_then(Value::as_str).unwrap_or("");
    let path = node.get("path").and_then(Value::as_str).unwrap_or("");
    if !path.is_empty()
        && !fstype.is_empty()
        && (ty == "part" || ty == "disk")
        && !NON_DATA_FSTYPES.contains(&fstype)
    {
        out.push(FsEntry {
            path: path.to_string(),
            fstype: fstype.to_string(),
        });
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            collect_node(child, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_errors_are_distinguished_from_permission_errors() {
        // EIO is a media fault.
        assert!(is_media_error(&std::io::Error::from_raw_os_error(EIO)));
        // Permission / missing file are not media faults.
        assert!(!is_media_error(&std::io::Error::from(
            std::io::ErrorKind::PermissionDenied
        )));
        assert!(!is_media_error(&std::io::Error::from(
            std::io::ErrorKind::NotFound
        )));
        // Any other read failure is treated as a media fault by default.
        assert!(is_media_error(&std::io::Error::other("unexpected")));
    }

    #[test]
    fn display_path_is_relative_to_mount_root() {
        let p = PathBuf::from("/run/media/user/USB/photos/a.jpg");
        assert_eq!(display_path("/run/media/user/USB", &p), "/photos/a.jpg");
        // Unrelated root falls back to the full path.
        assert_eq!(
            display_path("/other", &p),
            "/run/media/user/USB/photos/a.jpg"
        );
    }

    #[test]
    fn collect_filesystems_finds_partitions_and_superfloppy() {
        // Disk with two partitions, one a data fs, one a LUKS container.
        let with_parts = serde_json::json!({
            "blockdevices": [{
                "path": "/dev/sdb", "type": "disk", "fstype": null,
                "children": [
                    { "path": "/dev/sdb1", "type": "part", "fstype": "exfat" },
                    { "path": "/dev/sdb2", "type": "part", "fstype": "crypto_LUKS" },
                    { "path": "/dev/sdb3", "type": "part", "fstype": null }
                ]
            }]
        });
        assert_eq!(
            collect_filesystems(&with_parts),
            vec![FsEntry {
                path: "/dev/sdb1".into(),
                fstype: "exfat".into()
            }]
        );

        // Superfloppy: filesystem directly on the disk, no partition table.
        let superfloppy = serde_json::json!({
            "blockdevices": [
                { "path": "/dev/sdc", "type": "disk", "fstype": "vfat" }
            ]
        });
        assert_eq!(
            collect_filesystems(&superfloppy),
            vec![FsEntry {
                path: "/dev/sdc".into(),
                fstype: "vfat".into()
            }]
        );
    }

    #[test]
    fn walk_files_collects_regular_files_recursively() {
        let dir = std::env::temp_dir().join(format!("edt_walk_{}", std::process::id()));
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(dir.join("a.txt"), b"a").unwrap();
        std::fs::write(sub.join("b.txt"), b"b").unwrap();

        let files = walk_files(&dir);
        let names: Vec<String> = files
            .iter()
            .map(|p| p.strip_prefix(&dir).unwrap().to_string_lossy().to_string())
            .collect();

        std::fs::remove_dir_all(&dir).ok();
        assert!(names.iter().any(|n| n.ends_with("a.txt")));
        assert!(names.iter().any(|n| n.ends_with("b.txt")));
        assert_eq!(files.len(), 2);
    }
}
