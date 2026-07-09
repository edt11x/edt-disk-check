//! Device enumeration and safety classification.
//!
//! We shell out to `lsblk --json` (an unprivileged read) and to
//! `findmnt` to identify the disk backing the running root filesystem. From
//! that we compute, per whole-disk, whether it is a USB device and whether it
//! is part of the running system, which together gate everything else.

use std::collections::HashSet;
use std::process::Command;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::model::{Device, MountedPartition, SafetyClass};

/// Mountpoints that, if present anywhere in a disk's tree, mark it a system disk.
const SYSTEM_MOUNTPOINTS: &[&str] = &["/", "/boot", "/boot/efi", "/home", "/var", "/usr"];

/// Enumerate all whole-disk devices with their safety classification.
pub fn enumerate() -> Result<Vec<Device>> {
    let output = Command::new("lsblk")
        .args([
            "--json",
            "--bytes",
            "-o",
            "NAME,PATH,SIZE,MODEL,TRAN,TYPE,MOUNTPOINT,RM,HOTPLUG,RO,VENDOR",
        ])
        .output()
        .context("failed to run lsblk (is util-linux installed?)")?;

    if !output.status.success() {
        anyhow::bail!(
            "lsblk exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let json: Value =
        serde_json::from_slice(&output.stdout).context("failed to parse lsblk JSON output")?;

    let system_disks = system_backing_disks();

    let mut devices = Vec::new();
    if let Some(list) = json.get("blockdevices").and_then(Value::as_array) {
        for node in list {
            if get_str(node, "type").as_deref() != Some("disk") {
                continue;
            }
            devices.push(build_device(node, &system_disks));
        }
    }

    // Show rebuild-eligible (USB, non-system) disks first, then everything else
    // (still scannable), each group sorted by name.
    devices.sort_by(|a, b| {
        b.can_rebuild()
            .cmp(&a.can_rebuild())
            .then(a.name.cmp(&b.name))
    });
    Ok(devices)
}

/// The set of whole-disk names (e.g. `sda`, `nvme0n1`) that back the running
/// system, derived by resolving key mountpoints back to their parent disk.
fn system_backing_disks() -> HashSet<String> {
    let mut disks = HashSet::new();
    for mp in ["/", "/boot", "/boot/efi"] {
        if let Some(source) = findmnt_source(mp) {
            if let Some(parent) = parent_disk_of(&source) {
                disks.insert(parent);
            }
        }
    }
    disks
}

/// `findmnt -n -o SOURCE <mountpoint>` -> backing source device, if mounted.
fn findmnt_source(mountpoint: &str) -> Option<String> {
    let output = Command::new("findmnt")
        .args(["-n", "-o", "SOURCE", "--target", mountpoint])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// Resolve a source device (possibly a partition, dm/LVM/crypt device) to the
/// whole-disk name that ultimately backs it via `lsblk -s` (inverse tree).
fn parent_disk_of(source: &str) -> Option<String> {
    let output = Command::new("lsblk")
        .args(["-nso", "NAME,TYPE", source])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let name = it.next()?.to_string();
        let typ = it.next().unwrap_or("");
        if typ == "disk" {
            return Some(name);
        }
    }
    None
}

fn build_device(node: &Value, system_disks: &HashSet<String>) -> Device {
    let name = get_str(node, "name").unwrap_or_default();
    let path = get_str(node, "path").unwrap_or_else(|| format!("/dev/{name}"));
    let size_bytes = get_u64(node, "size");
    let model = get_str(node, "model").unwrap_or_default();
    let vendor = get_str(node, "vendor").unwrap_or_default();
    let tran = get_str(node, "tran").unwrap_or_default();

    let mut mounted_partitions = Vec::new();
    let mut subtree_mountpoints = Vec::new();
    collect_tree(node, &mut mounted_partitions, &mut subtree_mountpoints);

    let is_usb = tran.eq_ignore_ascii_case("usb");
    let is_mounted = !mounted_partitions.is_empty();

    let is_system = system_disks.contains(&name)
        || subtree_mountpoints
            .iter()
            .any(|mp| is_system_mountpoint(mp));

    Device {
        path,
        name,
        size: human_bytes(size_bytes),
        model,
        vendor,
        tran,
        mounted_partitions,
        safety: SafetyClass {
            is_usb,
            is_system,
            is_mounted,
        },
    }
}

/// Recursively walk a device node collecting mounted partitions, the first
/// partition node, and every mountpoint seen in the subtree.
fn collect_tree(node: &Value, mounted: &mut Vec<MountedPartition>, mountpoints: &mut Vec<String>) {
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            let cpath = get_str(child, "path")
                .unwrap_or_else(|| format!("/dev/{}", get_str(child, "name").unwrap_or_default()));

            if let Some(mp) = get_str(child, "mountpoint") {
                if !mp.is_empty() {
                    mountpoints.push(mp.clone());
                    mounted.push(MountedPartition {
                        path: cpath.clone(),
                        mountpoint: mp,
                    });
                }
            }

            collect_tree(child, mounted, mountpoints);
        }
    }
}

fn is_system_mountpoint(mp: &str) -> bool {
    mp == "[SWAP]" || SYSTEM_MOUNTPOINTS.contains(&mp)
}

// --- JSON helpers robust to lsblk version differences (strings vs booleans) ---

fn get_str(node: &Value, key: &str) -> Option<String> {
    match node.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn get_u64(node: &Value, key: &str) -> u64 {
    match node.get(key) {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

/// Format a byte count as a compact human-readable size using 1024-based units.
pub fn human_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0B".to_string();
    }
    const UNITS: &[&str] = &["B", "K", "M", "G", "T", "P"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}B")
    } else {
        format!("{value:.1}{}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The core safety invariant: a system or non-USB disk must never be
    /// rebuild-eligible (the destructive path). The read-only scan, by contrast,
    /// is allowed on every enumerated disk.
    #[test]
    fn system_and_non_usb_disks_are_never_rebuildable() {
        let devices = enumerate().expect("enumerate should succeed on a Linux host");
        for d in &devices {
            eprintln!(
                "{} usb={} system={} mounted={} can_scan={} can_fsck={} can_rebuild={} -> {:?} / {:?}",
                d.path,
                d.safety.is_usb,
                d.safety.is_system,
                d.safety.is_mounted,
                d.can_scan(),
                d.can_fsck(),
                d.can_rebuild(),
                d.fsck_block_reason(),
                d.rebuild_block_reason()
            );
            // Every real disk is scannable (read-only is always safe).
            assert!(d.can_scan(), "disk {} should be scannable", d.path);
            if d.safety.is_system {
                assert!(
                    !d.can_rebuild(),
                    "system disk {} must not be rebuildable",
                    d.path
                );
                assert!(
                    !d.can_fsck(),
                    "system disk {} must not be fsck-eligible",
                    d.path
                );
                assert!(d.fsck_block_reason().is_some());
            } else {
                assert!(
                    d.can_fsck(),
                    "non-system disk {} should allow filesystem check",
                    d.path
                );
            }
            if !d.safety.is_usb {
                assert!(
                    !d.can_rebuild(),
                    "non-USB disk {} must not be rebuildable",
                    d.path
                );
            }
        }
    }

    #[test]
    fn human_bytes_formats() {
        assert_eq!(human_bytes(0), "0B");
        assert_eq!(human_bytes(512), "512B");
        assert_eq!(human_bytes(1024), "1.0K");
        assert_eq!(human_bytes(1024 * 1024), "1.0M");
    }

    #[test]
    fn json_helpers_tolerate_lsblk_version_differences() {
        // lsblk emits SIZE as a number with --bytes but as a string otherwise;
        // MOUNTPOINT/MODEL can be null. The helpers must cope with all of these.
        let node = serde_json::json!({
            "name": "sdb",
            "size": 15678544896u64,
            "size_str": "14.6G",
            "model": null,
            "empty": ""
        });
        assert_eq!(get_str(&node, "name"), Some("sdb".to_string()));
        assert_eq!(get_str(&node, "model"), None);
        assert_eq!(get_str(&node, "empty"), None);
        assert_eq!(get_str(&node, "missing"), None);
        assert_eq!(get_u64(&node, "size"), 15678544896);

        let string_size = serde_json::json!({ "size": "12345" });
        assert_eq!(get_u64(&string_size, "size"), 12345);
        assert_eq!(get_u64(&string_size, "missing"), 0);
    }

    #[test]
    fn system_mountpoints_are_recognized() {
        assert!(is_system_mountpoint("/"));
        assert!(is_system_mountpoint("/boot"));
        assert!(is_system_mountpoint("[SWAP]"));
        assert!(!is_system_mountpoint("/media/user/USBDRIVE"));
        assert!(!is_system_mountpoint(""));
    }
}
