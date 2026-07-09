//! Shared data types used across the enumeration, worker, and operation modules.
//!
//! These are plain Rust types kept independent of the Slint-generated types so
//! the backend logic can be tested and reasoned about without the UI.

/// A whole-disk block device as reported by `lsblk`, enriched with the safety
/// classification we compute for it.
#[derive(Debug, Clone)]
pub struct Device {
    /// Resolved device node, e.g. `/dev/sda`. Always taken verbatim from lsblk,
    /// never string-built, to avoid ever targeting the wrong device.
    pub path: String,
    /// Kernel name, e.g. `sda`.
    pub name: String,
    /// Human readable size, e.g. `28.7G`.
    pub size: String,
    /// Model string, e.g. `SanDisk Ultra`.
    pub model: String,
    /// Vendor string.
    pub vendor: String,
    /// Transport, e.g. `usb`, `sata`, `nvme`.
    pub tran: String,
    /// Partition device nodes that are currently mounted, with their mountpoints.
    pub mounted_partitions: Vec<MountedPartition>,
    pub safety: SafetyClass,
}

impl Device {
    /// The read-only scan never writes, so it is safe to run on *any* real disk,
    /// including system and non-USB disks (e.g. to check an internal drive's
    /// media and files for integrity). Gates the scan action.
    pub fn can_scan(&self) -> bool {
        !self.path.is_empty()
    }

    /// The destructive rebuild erases the disk, so it may only ever run on a USB
    /// device that is not part of the running system. Gates the rebuild action.
    pub fn can_rebuild(&self) -> bool {
        self.safety.is_usb && !self.safety.is_system
    }

    /// Filesystem check unmounts and may repair metadata, so it is refused on
    /// system / OS-mounted disks. Non-USB disks are allowed (unlike rebuild)
    /// because nothing is erased.
    pub fn can_fsck(&self) -> bool {
        !self.path.is_empty() && !self.safety.is_system
    }

    /// A concise reason the *destructive rebuild* is refused for this device, or
    /// `None` when the rebuild is allowed. The read-only scan is always allowed.
    pub fn rebuild_block_reason(&self) -> Option<String> {
        if self.safety.is_system {
            Some(
                "System disk - destructive rebuild refused (read-only scan still allowed)"
                    .to_string(),
            )
        } else if !self.safety.is_usb {
            Some(format!(
                "Not a USB device (transport: {}) - destructive rebuild refused (read-only scan still allowed)",
                self.display_tran()
            ))
        } else {
            None
        }
    }

    /// Why the filesystem check is refused, or `None` when it is allowed.
    pub fn fsck_block_reason(&self) -> Option<String> {
        if self.safety.is_system {
            Some(
                "System / OS-mounted disk - filesystem check refused (could damage the running system)"
                    .to_string(),
            )
        } else {
            None
        }
    }

    pub fn display_tran(&self) -> String {
        if self.tran.is_empty() {
            "unknown".to_string()
        } else {
            self.tran.clone()
        }
    }

    pub fn display_model(&self) -> String {
        let combined = format!("{} {}", self.vendor.trim(), self.model.trim());
        let combined = combined.trim().to_string();
        if combined.is_empty() {
            "Unknown device".to_string()
        } else {
            combined
        }
    }
}

#[derive(Debug, Clone)]
pub struct MountedPartition {
    pub path: String,
    pub mountpoint: String,
}

/// The computed safety facts about a device that gate what we allow.
#[derive(Debug, Clone, Default)]
pub struct SafetyClass {
    pub is_usb: bool,
    /// Hosts the running root/boot/home/swap, so it must never be touched.
    pub is_system: bool,
    /// Any partition currently mounted.
    pub is_mounted: bool,
}

/// The kind of operation the user requested.
#[derive(Debug, Clone)]
pub enum OpKind {
    /// Strictly read-only block scan (no writes).
    Scan,
    /// Unmount + run the appropriate fsck on each data filesystem (may repair).
    Fsck,
    /// Destructive test + reformat to a fresh filesystem.
    Rebuild(RebuildOptions),
}

#[derive(Debug, Clone)]
pub struct RebuildOptions {
    pub filesystem: FsKind,
    pub label: String,
    /// Whether to run the (slow) destructive `badblocks -w` surface test.
    pub surface_test: bool,
    /// Four-pattern (full) vs single random pass for the surface test.
    pub surface_full_patterns: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsKind {
    Exfat,
    Fat32,
    Ntfs,
}

impl FsKind {
    /// Map a UI ComboBox index (0 exFAT, 1 FAT32, 2 NTFS) to a filesystem kind.
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Fat32,
            2 => Self::Ntfs,
            _ => Self::Exfat,
        }
    }

    /// Short display name for Log / summaries.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Exfat => "exFAT",
            Self::Fat32 => "FAT32",
            Self::Ntfs => "NTFS",
        }
    }
}

/// A progress/log/state update emitted by the worker toward the UI.
#[derive(Debug, Clone)]
pub enum Update {
    /// A line of log output to append.
    Log(LogLine),
    /// Progress fraction in [0.0, 1.0], a short status phrase, an optional
    /// granular detail line (e.g. processed/total block counts), and an optional
    /// throughput label (e.g. `Read 28.4 MB/s`) shown on the main page.
    Progress {
        fraction: f32,
        phase: String,
        detail: String,
        rate: String,
    },
    /// The current operation finished.
    Finished(OpOutcome),
}

#[derive(Debug, Clone)]
pub struct LogLine {
    pub level: LogLevel,
    pub text: String,
}

impl LogLine {
    pub fn info(text: impl Into<String>) -> Self {
        Self {
            level: LogLevel::Info,
            text: text.into(),
        }
    }
    pub fn warn(text: impl Into<String>) -> Self {
        Self {
            level: LogLevel::Warn,
            text: text.into(),
        }
    }
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            level: LogLevel::Error,
            text: text.into(),
        }
    }
    pub fn success(text: impl Into<String>) -> Self {
        Self {
            level: LogLevel::Success,
            text: text.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    Success,
}

#[derive(Debug, Clone)]
pub struct OpOutcome {
    pub success: bool,
    pub summary: String,
}
