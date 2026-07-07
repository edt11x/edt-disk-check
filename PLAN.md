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
- Header progress bar with processed/total block counts and percent.
- Failure diagnostics from `journalctl -k --since` / `dmesg` (`diagnostics.rs`).
- Read-only-only non-destructive scan (no writes; recoverable failing drives).
- Single self-contained release binary (LTO + strip).
- Installers: `packaging/build-deb.sh`, `install.sh`, `packaging/make-dist.sh`.
- Shared `badblocks` parsing extracted to `ops/badblocks.rs`.
- 17 unit tests (safety invariant, JSON parsing, badblocks parsing, label
  sanitization, partition paths, f3read loss detection, diagnostics filtering).
- Reusable Cursor workflows: `build-and-install-workflow`, `commit-workflow`
  (skills under `.cursor/skills/` + commands under `.cursor/commands/`).

## Key decisions

- Privilege via per-operation `pkexec` (not a single root helper).
- Safety gate: only USB + non-system disks; system detection follows LVM/LUKS.
- Non-destructive scan is strictly read-only; `badblocks -n` not offered.
- Commit convention: Conventional Commits; push directly to `main` (personal
  GitLab repo). No Jira ticket for this work.

## Known issues / limitations

- Mid-operation cancel of a root `pkexec` child is best-effort only.
- Reading kernel logs generally needs root, so diagnostics trigger a `pkexec`
  prompt on failure.
- Operations have not been exercised end-to-end against a real failing/fake USB
  stick in this environment (no removable device attached).
- `.deb` `Maintainer` field is a placeholder.

## Next steps

See `TODO.md`.
