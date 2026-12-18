# Project Plan / Session Memory

Living record of what exists, key decisions, and what is pending. Update this at
the end of each working session (see the `commit-workflow` skill).

## Status: working

A functional Slint + Rust GUI that enumerates USB drives, refuses system/non-USB
disks, runs a read-only block scan, and (behind confirmations) destructively
rebuilds a drive as exFAT/FAT32/NTFS. Installers (.deb + portable tarball) build.

## Done

- Core app: enumeration + safety (`lsblk.rs`), read-only scan (`ops/scan.rs`),
  destructive rebuild pipeline (`ops/rebuild.rs`), privileged runner
  (`privileged.rs`), worker/threading (`worker.rs`), Slint UI (`ui/app.slint`).
- Header progress bar with processed/total block counts and percent, plus a live
  data-rate readout on the main page (`ops/rate.rs`): `Read`/`Write`/`R/W <rate>`
  during badblocks, the file-read pass, the destructive surface test, and
  f3write/f3read. Rates are computed from bytes×time (smoothed EMA meter) or
  parsed from f3's own output.
- Failure diagnostics from `journalctl -k --since` / `dmesg` (`diagnostics.rs`).
- Read-only scan in two passes (both no-write): (1) `badblocks -sv` block pass,
  (2) file pass in `ops/fileread.rs` that mounts each filesystem read-only and
  reads every file end to end in-process (Rust `File::read`, bytes discarded),
  streaming each filename to the live status. Progress bar split 0-0.5 (blocks)
  / 0.5-1.0 (files).
- Destructive rebuild ends with a read-only `fsck.exfat -n` / `fsck.vfat -n` /
  `ntfsfix -n` consistency check on the freshly built filesystem. End-to-end
  verify tolerates the desktop auto-mounting the new fs (findmnt fallback) and
  surfaces a concrete reason (tool output/exit code) in the summary on any
  incomplete verify. Rebuild filesystem choices: exFAT, FAT32, or NTFS
  (`mkfs.ntfs -Q -F`; package `ntfs-3g`).
- Live unmount-before-write: `ensure_unmounted` re-queries `lsblk` and unmounts
  (up to 3 rounds) before every destructive write step (f3probe, surface test,
  wipefs, parted, mkfs, fsck), because desktops remount USB sticks between steps.
- Centralized command trail: `OpContext::run_command` is the only way ops invoke
  external tools; it always logs step name, `$` command, output, and return code
  into a high-contrast scrollable Log (`log-frame` + fixed 20px rows; variable-
  height wrapped Text previously collapsed to 0px / near-white ink was invisible
  on light themes; guarded by
  `ui_tests::ui_log_panel_shows_entries_on_screen_and_is_scrollable`). `fail()` /
  `Finished` also write `FAILED:` / `Result:` into the Log. Every `log()` also
  mirrors to stderr (`[edt-disk-check] …`) for terminal diagnosis.
  Surface-test and f3probe failures still get targeted verdicts and next steps;
  kernel-log diagnostics print the manual `journalctl`/`dmesg` command.
- Version identity (0.3.3): `src/version.rs` + `build.rs` stamp `EDT_BUILD_DATE`;
  window/header title is `USB Disk Checker <semver>` via `app-title` (sourced
  from `CARGO_PKG_VERSION`, so a Cargo.toml bump updates the title bar); first
  Log line announces start + version + build date. Bump Cargo.toml minor/patch
  when adding user-visible features. `build.sh --version` reads the same field.
- `./build.sh` prepares a release: distro package check/install (apt or dnf),
  Rust >= 1.92 (Slint 1.17 MSRV) via rustup when needed, then
  `packaging/make-dist.sh`. CLI checks live in `tests/build_sh_cli.sh`.
- NTFS rebuild target (`FsKind::Ntfs`): ComboBox exFAT/FAT32/NTFS; `mkfs.ntfs`
  / `ntfsfix`; packaging depends on `ntfs-3g`.
- Post-format mountability: Windows-friendly MBR type via parted fs-type,
  `partprobe` + `udevadm trigger/settle`, poll FSTYPE, retry `udisksctl mount`
  so verify no longer fails with "not a mountable filesystem" right after mkfs.
- `make-dist.sh` also writes `dist/edt-disk-check-<ver>.bundle` (git bundle
  `--all`) for offline clone / archival.
- Filesystem check op (`OpKind::Fsck`, `ops/fsck.rs`): UI GroupBox between scan
  and rebuild; unmounts then runs mapped fsck per data filesystem; refused on
  system/OS disks (`can_fsck`); shared `mount::ensure_unmounted` with rebuild.
- Compact UI layout (preferred ~800px tall): shorter action blurbs, tighter
  GroupBox/device-row spacing, smaller Log mins — fits a laptop without
  full-screen height.
- Startup tool inventory (`tools::EXPECTED_TOOLS` / `check_expected_tools`):
  missing binaries produce a top banner + Log WARN with `apt install` hints;
  absolute-path resolution + admin PATH so `/usr/sbin/badblocks` is found from
  desktop launches. `.deb`/`install.sh` now depend on `e2fsprogs`.
- UI unit-test suite in `src/ui_tests.rs` (title, startup Log, primary controls
  incl. fsck, Log geometry/scroll/levels, missing-tools banner) using
  `i-slint-backend-testing`.
- Warn/block-reason UI text darkened to `#ef6c00`.
- Shared mount/unmount helper (`ops/mount.rs`), reused by scan, fsck, and rebuild.
- Single self-contained release binary (LTO + strip).
- Installers: `packaging/build-deb.sh`, `install.sh`, `packaging/make-dist.sh`.
- Shared `badblocks` parsing extracted to `ops/badblocks.rs`; throughput metering
  in `ops/rate.rs`.
- 72 unit/UI tests (safety invariant incl. can_fsck, JSON parsing, badblocks
  parsing + error-breakdown, label sanitization, partition paths, parted
  fs-type / blkid matching, f3read loss detection, tool-failure concise reason,
  f3probe failure classification, rate metering, diagnostics filtering,
  mountpoint parsing, filesystem enumeration, file walking, read-error class,
  version/build-date identity, tool path resolution + startup inventory, fsck
  command mapping, UI title/startup Log/fsck button/missing-tools banner,
  Log-panel visibility/scrollability).
- Reusable Cursor workflows: `build-and-install-workflow`, `commit-workflow`
  (skills under `.cursor/skills/` + commands under `.cursor/commands/`).
- Real USB stick exercised: read-only scan of an empty exFAT stick completed
  cleanly (0 bad blocks, 0 files).

## Key decisions

- Privilege via per-operation `pkexec` (not a single root helper).
- Per-operation safety gate: read-only scan allowed on ANY disk (`can_scan`);
  destructive rebuild only on USB + non-system (`can_rebuild`). System detection
  follows LVM/LUKS. Scanning a mounted/system disk is safe: block pass uses
  `badblocks -sv -f`, file pass stays on one filesystem (device-id check, no
  crossing into /proc,/sys,/dev,/run or nested mounts).
- Non-destructive scan is strictly read-only; `badblocks -n` not offered.
- badblocks progress uses backspaces, not newlines: the streaming reader
  interprets backspace runs as frame boundaries so live progress surfaces.
- Data rate is a smoothed recent average in decimal MB/s (matching how drive
  speeds are quoted); the meter rebases cleanly across badblocks pass boundaries
  (counter resets) instead of reporting negative rates.
- The button that launched the running op stays highlighted (`primary`) and
  labelled "…(running)" via a `running-op` property; it is kept enabled so it
  renders lit, but re-clicks are ignored while busy (so rebuild's confirm dialog
  can't reopen).
- Commit convention: Conventional Commits; push directly to `main` (personal
  GitLab repo). No Jira ticket for this work.

## Known issues / limitations

- File-read pass reads each file in-process as the current user (cancellation
  checked every 1 MiB). Root-only files on non-FAT filesystems report as
  "other" (non-media) failures rather than being verified; typical USB media
  (FAT/exFAT/NTFS) is fully readable by the mounting user.
- Mid-operation cancel of a root `pkexec` child is best-effort only.
- Reading kernel logs generally needs root, so diagnostics trigger a `pkexec`
  prompt on failure.
- Healthy empty USB stick: read-only scan and full destructive rebuild (exFAT)
  validated end-to-end — mount after format, f3write/f3read, fsck clean.
  Known-bad/fake-drive paths still need hardware validation.
- `.deb` `Maintainer` field is a placeholder.

## Next steps

See `TODO.md`.
