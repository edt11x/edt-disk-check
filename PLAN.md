# Project Plan / Session Memory

Living record of what exists, key decisions, and what is pending. Update this at
the end of each working session (see the `commit-workflow` skill).

## Status: working

A functional Slint + Rust GUI that enumerates USB drives, refuses system/non-USB
disks, runs a read-only block scan, and (behind confirmations) destructively
rebuilds a drive as exFAT/FAT32. Installers (.deb + portable tarball) build.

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
- Destructive rebuild ends with a read-only `fsck.exfat -n` / `fsck.vfat -n`
  consistency check on the freshly built filesystem. End-to-end verify tolerates
  the desktop auto-mounting the new fs (findmnt fallback) and surfaces a concrete
  reason (tool output/exit code) in the summary on any incomplete verify.
- Live unmount-before-write: `ensure_unmounted` re-queries `lsblk` and unmounts
  (up to 3 rounds) before every destructive write step (f3probe, surface test,
  wipefs, parted, mkfs, fsck), because desktops remount USB sticks between steps.
- Actionable failure reporting: every step logs its exact command first
  (`OpContext::command`, pkexec-prefixed when elevated) so a failing step can be
  re-run manually. `fail()` always writes `FAILED: …` into the Log (not only the
  progress caption); `Finished` also mirrors `Result: …` into the Log. Privileged
  tool failures (f3probe, badblocks, wipefs, parted, mkfs, f3write/f3read,
  udisksctl, fsck) log exit status + the tool's own output (up to ~25 verbatim
  lines) + a hint for common pkexec exit codes (126 dismissed/denied, 127 not
  found), and a concise reason is carried into the operation summary. The concise
  reason prefers an error-marker line, then the tool's last non-empty line (a
  CLI's final line is almost always its real error), then the exit code - so
  vague "exit code N" summaries are gone. The surface test lists each bad block
  as a byte offset + 512-byte sector range with the read/write/comparison
  breakdown, and classifies a badblocks run failure (in-use/mounted/busy → lists
  current mounts + `umount` command, permission, bad parameter). f3probe has
  pre-flight checks (device node still present; not write-protected via
  `lsblk -ndo RO`) that name the common immediate-failure causes precisely. A
  non-zero f3probe exit is further classified from its output into a
  plain-language verdict (Damaged / MediaError / Erratic / NoOutput / Other)
  telling the user whether to retry, recover data, or replace the drive, always
  followed by a "What you can do next" block. The kernel-log diagnostics always
  print the manual `journalctl`/`dmesg` command and, when no fault keywords
  match, fall back to recent device/tail context.
- Warn/block-reason UI text darkened to `#ef6c00`; Log ListView items get an
  explicit width so wrapped lines are not zero-height.
- Shared udisks mount/unmount helper (`ops/mount.rs`), reused by scan + rebuild.
- Single self-contained release binary (LTO + strip).
- Installers: `packaging/build-deb.sh`, `install.sh`, `packaging/make-dist.sh`.
- Shared `badblocks` parsing extracted to `ops/badblocks.rs`; throughput metering
  in `ops/rate.rs`.
- 36 unit tests (safety invariant, JSON parsing, badblocks parsing +
  error-breakdown, label sanitization, partition paths, f3read loss detection,
  tool-failure concise reason incl. last-line fallback, f3probe failure
  classification, rate metering/formatting + f3 rate parsing, diagnostics
  filtering, mountpoint parsing, filesystem enumeration, file walking,
  read-error class).
- Reusable Cursor workflows: `build-and-install-workflow`, `commit-workflow`
  (skills under `.cursor/skills/` + commands under `.cursor/commands/`).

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
- Operations have not been exercised end-to-end against a real failing/fake USB
  stick in this environment (no removable device attached).
- `.deb` `Maintainer` field is a placeholder.

## Next steps

See `TODO.md`.
