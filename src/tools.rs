//! Resolve native tool names to absolute paths, and verify expected tools exist.
//!
//! Desktop-launched GUI apps (and some `pkexec` lookups) often inherit a PATH
//! that omits `/usr/sbin` / `/sbin`, where Debian/Ubuntu install `badblocks`,
//! `wipefs`, `parted`, `mkfs.*`, and `fsck.*`. Resolving to an absolute path
//! before spawn makes those tools findable regardless of the caller's PATH.
//!
//! At startup the app also inventories every tool it may invoke and surfaces
//! missing ones in the Log and a banner so the user can install packages before
//! a scan/rebuild fails mid-flight.

use std::env;
use std::path::{Path, PathBuf};

/// Directories searched after (and in addition to) `$PATH`. Order matches the
/// usual FHS layout: local overrides first, then sbin, then bin.
const EXTRA_DIRS: &[&str] = &[
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
];

/// How a missing tool affects the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolRole {
    /// Device enumeration / mounts / everyday helpers.
    Core,
    /// Read-only scan path.
    Scan,
    /// Destructive rebuild path.
    Rebuild,
    /// Post-failure kernel-log investigation (best-effort).
    Diagnostics,
}

/// One expected tool (or alternative set) the app may invoke.
#[derive(Debug, Clone, Copy)]
pub struct ExpectedTool {
    /// Primary name shown to the user (first of `names` for Exact; joined for AnyOf).
    pub label: &'static str,
    /// One or more executable names; any match satisfies the requirement when
    /// `any_of` is true, otherwise every name must be present (always len 1 today).
    pub names: &'static [&'static str],
    /// If true, finding *any* of `names` is enough (e.g. journalctl **or** dmesg).
    pub any_of: bool,
    pub role: ToolRole,
    /// What the tool is used for (shown in the alert).
    pub purpose: &'static str,
    /// Debian/Ubuntu package that typically provides it.
    pub package: &'static str,
}

/// Every external program the application can call. Keep in sync with
/// `run_command` / `Command::new` call sites.
pub const EXPECTED_TOOLS: &[ExpectedTool] = &[
    ExpectedTool {
        label: "pkexec",
        names: &["pkexec"],
        any_of: false,
        role: ToolRole::Core,
        purpose: "elevate privileged steps (polkit)",
        package: "pkexec",
    },
    ExpectedTool {
        label: "lsblk",
        names: &["lsblk"],
        any_of: false,
        role: ToolRole::Core,
        purpose: "enumerate disks and safety classification",
        package: "util-linux",
    },
    ExpectedTool {
        label: "findmnt",
        names: &["findmnt"],
        any_of: false,
        role: ToolRole::Core,
        purpose: "detect system mounts and current mountpoints",
        package: "util-linux",
    },
    ExpectedTool {
        label: "umount",
        names: &["umount"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "unmount partitions before destructive writes",
        package: "util-linux",
    },
    ExpectedTool {
        label: "udisksctl",
        names: &["udisksctl"],
        any_of: false,
        role: ToolRole::Core,
        purpose: "mount/unmount filesystems for scan verify and rebuild",
        package: "udisks2",
    },
    ExpectedTool {
        label: "badblocks",
        names: &["badblocks"],
        any_of: false,
        role: ToolRole::Scan,
        purpose: "read-only block scan and optional surface test",
        package: "e2fsprogs",
    },
    ExpectedTool {
        label: "wipefs",
        names: &["wipefs"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "clear existing filesystem signatures",
        package: "util-linux",
    },
    ExpectedTool {
        label: "parted",
        names: &["parted"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "create a fresh partition table",
        package: "parted",
    },
    ExpectedTool {
        label: "mkfs.exfat",
        names: &["mkfs.exfat"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "format exFAT during rebuild",
        package: "exfatprogs",
    },
    ExpectedTool {
        label: "mkfs.vfat",
        names: &["mkfs.vfat"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "format FAT32 during rebuild",
        package: "dosfstools",
    },
    ExpectedTool {
        label: "mkfs.ntfs",
        names: &["mkfs.ntfs"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "format NTFS during rebuild",
        package: "ntfs-3g",
    },
    ExpectedTool {
        label: "fsck.exfat",
        names: &["fsck.exfat"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "filesystem check / post-rebuild consistency (exFAT)",
        package: "exfatprogs",
    },
    ExpectedTool {
        label: "fsck.vfat",
        names: &["fsck.vfat"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "filesystem check / post-rebuild consistency (FAT32)",
        package: "dosfstools",
    },
    ExpectedTool {
        label: "ntfsfix",
        names: &["ntfsfix"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "filesystem check / post-rebuild consistency (NTFS)",
        package: "ntfs-3g",
    },
    ExpectedTool {
        label: "f3probe",
        names: &["f3probe"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "detect counterfeit / damaged flash",
        package: "f3",
    },
    ExpectedTool {
        label: "f3write",
        names: &["f3write"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "end-to-end write verify after rebuild",
        package: "f3",
    },
    ExpectedTool {
        label: "f3read",
        names: &["f3read"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "end-to-end read verify after rebuild",
        package: "f3",
    },
    ExpectedTool {
        label: "sync",
        names: &["sync"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "flush caches after verify",
        package: "coreutils",
    },
    ExpectedTool {
        label: "udevadm",
        names: &["udevadm"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "settle/reprobe device nodes after repartition and format",
        package: "udev",
    },
    ExpectedTool {
        label: "partprobe",
        names: &["partprobe"],
        any_of: false,
        role: ToolRole::Rebuild,
        purpose: "reread partition table after format so udisks sees the FS",
        package: "parted",
    },
    ExpectedTool {
        label: "date",
        names: &["date"],
        any_of: false,
        role: ToolRole::Diagnostics,
        purpose: "timestamp kernel-log searches",
        package: "coreutils",
    },
    ExpectedTool {
        label: "journalctl or dmesg",
        names: &["journalctl", "dmesg"],
        any_of: true,
        role: ToolRole::Diagnostics,
        purpose: "kernel-log investigation after failures",
        package: "systemd / util-linux",
    },
];

/// A tool (or alternative set) that could not be resolved on this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingTool {
    pub label: String,
    pub purpose: String,
    pub package: String,
    pub role: ToolRole,
}

/// Result of scanning [`EXPECTED_TOOLS`] against the filesystem.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolCheckReport {
    pub missing: Vec<MissingTool>,
}

impl ToolCheckReport {
    pub fn ok(&self) -> bool {
        self.missing.is_empty()
    }

    /// Multi-line banner / Log summary for the user. Empty when nothing is missing.
    pub fn alert_text(&self) -> String {
        if self.missing.is_empty() {
            return String::new();
        }

        let mut lines = Vec::new();
        lines.push(format!(
            "Missing {} required tool(s) — install before scanning or rebuilding:",
            self.missing.len()
        ));
        for m in &self.missing {
            lines.push(format!("  • {} ({}) — {}", m.label, m.package, m.purpose));
        }

        let mut pkgs: Vec<&str> = self
            .missing
            .iter()
            .map(|m| m.package.as_str())
            // Skip compound hints from the apt one-liner.
            .filter(|p| !p.contains('/'))
            .collect();
        pkgs.sort_unstable();
        pkgs.dedup();
        if !pkgs.is_empty() {
            lines.push(format!(
                "Debian/Ubuntu: sudo apt install {}",
                pkgs.join(" ")
            ));
        }
        lines.join("\n")
    }

    /// Single-line status suitable for a compact UI banner (first line + count).
    pub fn banner_text(&self) -> String {
        if self.missing.is_empty() {
            return String::new();
        }
        let names: Vec<&str> = self.missing.iter().map(|m| m.label.as_str()).collect();
        format!(
            "Missing tools: {}. See Log for install hints.",
            names.join(", ")
        )
    }
}

/// Probe the host for every tool listed in [`EXPECTED_TOOLS`].
pub fn check_expected_tools() -> ToolCheckReport {
    let mut missing = Vec::new();
    for tool in EXPECTED_TOOLS {
        let present = if tool.any_of {
            tool.names.iter().any(|n| resolve_program(n).is_some())
        } else {
            tool.names.iter().all(|n| resolve_program(n).is_some())
        };
        if !present {
            missing.push(MissingTool {
                label: tool.label.to_string(),
                purpose: tool.purpose.to_string(),
                package: tool.package.to_string(),
                role: tool.role,
            });
        }
    }
    ToolCheckReport { missing }
}

/// Ensure admin tool directories are present on this process's `PATH`.
///
/// Call once at startup so any `Command::new("name")` (and relative `pkexec`
/// lookups that honour the caller's PATH) can find sbin tools. Absolute-path
/// resolution in [`resolve_program`] remains the primary fix for privileged
/// launches.
pub fn ensure_admin_path() {
    let current = env::var_os("PATH").unwrap_or_default();
    let current_str = current.to_string_lossy();
    let existing: Vec<&str> = current_str.split(':').filter(|s| !s.is_empty()).collect();

    let mut prepended = Vec::new();
    for dir in EXTRA_DIRS {
        if !existing.iter().any(|p| p == dir) {
            prepended.push(*dir);
        }
    }
    if prepended.is_empty() {
        return;
    }

    let mut parts = prepended;
    parts.extend(existing);
    env::set_var("PATH", parts.join(":"));
}

/// Resolve `program` to an absolute executable path.
///
/// * Already-absolute paths are returned as-is when the file exists.
/// * Otherwise search `$PATH` (current process env) then [`EXTRA_DIRS`].
/// * Returns `None` if nothing is found (caller should still attempt the bare
///   name so the OS error surfaces in the Log).
pub fn resolve_program(program: &str) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    let as_path = Path::new(program);
    if as_path.is_absolute() {
        return is_runnable(as_path).then(|| as_path.to_path_buf());
    }

    // Prefer the process PATH (after ensure_admin_path) so user overrides win.
    if let Some(path_os) = env::var_os("PATH") {
        for dir in env::split_paths(&path_os) {
            let candidate = dir.join(program);
            if is_runnable(&candidate) {
                return Some(candidate);
            }
        }
    }

    for dir in EXTRA_DIRS {
        let candidate = Path::new(dir).join(program);
        if is_runnable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Resolve when possible; otherwise return the original name unchanged.
pub fn resolve_or_name(program: &str) -> String {
    resolve_program(program)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| program.to_string())
}

fn is_runnable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_finds_badblocks_under_sbin() {
        // On this Debian host badblocks lives in /usr/sbin (or /sbin).
        let resolved = resolve_program("badblocks");
        assert!(
            resolved.is_some(),
            "badblocks must resolve; is e2fsprogs installed?"
        );
        let p = resolved.unwrap();
        let s = p.to_string_lossy();
        assert!(
            s.ends_with("/badblocks"),
            "resolved path should end with /badblocks, got {s}"
        );
        assert!(
            s.contains("/sbin/") || s.ends_with("/sbin/badblocks"),
            "expected an sbin path, got {s}"
        );
        assert!(p.is_absolute());
    }

    #[test]
    fn resolve_absolute_path_passthrough() {
        let abs =
            resolve_program("/usr/sbin/badblocks").or_else(|| resolve_program("/sbin/badblocks"));
        if let Some(p) = abs {
            assert_eq!(resolve_program(p.to_str().unwrap()), Some(p));
        }
    }

    #[test]
    fn resolve_missing_tool_returns_none() {
        assert!(resolve_program("edt-disk-check-no-such-tool-xyz").is_none());
    }

    #[test]
    fn resolve_or_name_falls_back_to_bare_name() {
        assert_eq!(
            resolve_or_name("edt-disk-check-no-such-tool-xyz"),
            "edt-disk-check-no-such-tool-xyz"
        );
    }

    #[test]
    fn ensure_admin_path_adds_sbin_dirs() {
        // Snapshot and restore PATH so other tests are unaffected.
        let before = env::var("PATH").unwrap_or_default();
        // Strip sbin entries, then ensure they come back.
        let stripped: Vec<&str> = before
            .split(':')
            .filter(|p| *p != "/usr/sbin" && *p != "/sbin" && !p.is_empty())
            .collect();
        env::set_var("PATH", stripped.join(":"));
        ensure_admin_path();
        let after = env::var("PATH").unwrap_or_default();
        assert!(
            after.split(':').any(|p| p == "/usr/sbin"),
            "PATH missing /usr/sbin after ensure_admin_path: {after}"
        );
        assert!(
            after.split(':').any(|p| p == "/sbin"),
            "PATH missing /sbin after ensure_admin_path: {after}"
        );
        env::set_var("PATH", before);
    }

    #[test]
    fn expected_tools_catalog_covers_known_call_sites() {
        let labels: Vec<&str> = EXPECTED_TOOLS.iter().map(|t| t.label).collect();
        for required in [
            "pkexec",
            "lsblk",
            "findmnt",
            "umount",
            "udisksctl",
            "badblocks",
            "wipefs",
            "parted",
            "mkfs.exfat",
            "mkfs.vfat",
            "mkfs.ntfs",
            "fsck.exfat",
            "fsck.vfat",
            "ntfsfix",
            "f3probe",
            "f3write",
            "f3read",
            "sync",
            "udevadm",
            "partprobe",
            "date",
            "journalctl or dmesg",
        ] {
            assert!(
                labels.contains(&required),
                "EXPECTED_TOOLS missing {required}"
            );
        }
    }

    #[test]
    fn check_expected_tools_finds_badblocks_on_this_host() {
        ensure_admin_path();
        let report = check_expected_tools();
        assert!(
            !report.missing.iter().any(|m| m.label == "badblocks"),
            "badblocks should be present on the CI/dev host; missing={:?}",
            report.missing
        );
    }

    #[test]
    fn alert_text_empty_when_nothing_missing() {
        let report = ToolCheckReport::default();
        assert!(report.ok());
        assert!(report.alert_text().is_empty());
        assert!(report.banner_text().is_empty());
    }

    #[test]
    fn alert_text_lists_missing_tools_and_apt_hint() {
        let report = ToolCheckReport {
            missing: vec![
                MissingTool {
                    label: "badblocks".into(),
                    purpose: "read-only block scan".into(),
                    package: "e2fsprogs".into(),
                    role: ToolRole::Scan,
                },
                MissingTool {
                    label: "f3probe".into(),
                    purpose: "counterfeit check".into(),
                    package: "f3".into(),
                    role: ToolRole::Rebuild,
                },
            ],
        };
        let text = report.alert_text();
        assert!(text.contains("Missing 2 required tool"));
        assert!(text.contains("badblocks"));
        assert!(text.contains("e2fsprogs"));
        assert!(text.contains("f3probe"));
        assert!(text.contains("sudo apt install"));
        assert!(text.contains("e2fsprogs"));
        assert!(text.contains("f3"));

        let banner = report.banner_text();
        assert!(banner.contains("badblocks"));
        assert!(banner.contains("f3probe"));
        assert!(banner.contains("See Log"));
    }

    #[test]
    fn any_of_requirement_satisfied_by_one_alternative() {
        // journalctl OR dmesg: at least one exists on a normal Linux host.
        ensure_admin_path();
        let report = check_expected_tools();
        assert!(
            !report
                .missing
                .iter()
                .any(|m| m.label == "journalctl or dmesg"),
            "expected journalctl or dmesg to be present"
        );
    }
}
