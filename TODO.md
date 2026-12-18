# TODO / Next Steps

Ordered roughly by value. See `PLAN.md` for context.

## Testing & validation
- [ ] End-to-end test against a real USB stick: healthy drive (both scan passes
      pass), known-bad/fake drive (f3probe halts, diagnostics surface kernel
      errors), and a drive with unreadable files (file pass flags them).
- [ ] End-to-end read-only scan of a mounted system/internal disk: confirm the
      block pass runs (`badblocks -f`), the file pass stays on the target
      filesystem (never descends into /proc, /sys, /dev, or nested mounts), and
      the destructive rebuild stays disabled for it.
- [ ] Confirm the block-scan progress bar advances live (badblocks backspace
      meter is now parsed) on a real, slow USB scan.
- [ ] Confirm the live data-rate readout is sensible on real hardware for each
      pass (block scan, file read, surface test, f3write/f3read) and settles to
      the drive's steady read/write speed.
- [ ] Confirm the running test's button stays highlighted/relabeled for the whole
      operation and that re-clicks are ignored (no confirm-dialog reopen).
- [ ] Exercise an f3probe failure on a real bad/fake drive and confirm the
      verdict (damaged / media error / erratic) and "what to do next" guidance
      match reality.
- [ ] Verify the read-only file pass mounts `ro`, streams filenames, and unmounts
      cleanly; confirm the rebuild's final `fsck` reports clean on a fresh fs.
- [ ] On a drive with real bad sectors, confirm the surface test lists each bad
      block's byte offset + sector range and the read/write/comparison breakdown,
      and that an "in use"/permission/bad-param badblocks failure yields the
      targeted guidance.
- [ ] Confirm the Log scroll pane shows every step (`--- Step: ---`), `$` command,
      tool output, and `← tool: OK/FAILED (exit N)` live during a real rebuild,
      and that failures also show `FAILED:` / `Result:` lines. Also confirm the
      startup line (`Application started — … (built YYYY-MM-DD)`) and versioned
      title bar (`USB Disk Checker <semver>`) on a real desktop session.
      *(Automated: `ui_tests::*` covers title/startup Log/controls; Log geometry
      via `ui_log_panel_shows_entries_on_screen_and_is_scrollable` on every
      `cargo test`.)*
- [x] Healthy empty USB stick: read-only scan completed (0 bad blocks, empty fs).
- [x] Healthy USB stick: full destructive rebuild (exFAT) — post-format mount,
      f3write/f3read (7.4 GB OK), fsck clean. Mountability fix (MBR type +
      partprobe/udevadm + mount retries) validated on hardware.
- [x] Desktop `.deb` launch finds `/usr/sbin/badblocks` (absolute-path resolution
      + admin PATH + desktop Exec PATH); startup tool inventory banners missing
      tools. Re-verify after installing 0.2.2+ on a clean desktop session.
- [ ] End-to-end filesystem check on a real USB stick: confirm unmount + mapped
      fsck, system-disk button disabled, and Log trail for each partition.
- [ ] Confirm a rebuild with the desktop auto-mounting the stick between steps
      still unmounts before each write (no more "is mounted" surface-test abort
      from a stale one-shot unmount).
- [ ] Verify `.deb` install on a clean Debian/Ubuntu VM (`apt install ./*.deb`)
      and that Depends pulls in `e2fsprogs` (badblocks).
- [ ] Verify `install.sh` on Fedora and/or Arch (package-name coverage).
- [ ] Add integration tests that feed captured `badblocks`/`f3read` output through
      the parsers (fixtures), so parsing regressions are caught without hardware.

## Features / UX
- [ ] Show f3probe real-vs-reported capacity prominently (live read/write speeds
      are now shown on the main page during each pass).
- [ ] Optional read-only "rescue/image with ddrescue" action for failing drives
      (pull data off before any scan).
- [ ] Persist a per-run report (log + verdict) to a file the user can save.
- [ ] Desktop icon asset instead of the themed `drive-removable-media-usb` name.

## Packaging / release
- [x] Top-level `build.sh` installs missing build, runtime, and packaging
      packages (apt on Debian/Ubuntu, dnf on Fedora) and runs `make-dist.sh`.
- [x] `make-dist.sh` writes a git bundle (`dist/edt-disk-check-<ver>.bundle`)
      alongside the `.deb` and portable tarball.
- [ ] Set a real `Maintainer` in `packaging/build-deb.sh`.
- [ ] Consider an AppImage/Flatpak for fully self-contained GUI-lib bundling.
- [ ] Optional bundled polkit policy to reduce repeated prompts (security review
      required before doing this).
- [ ] CI pipeline (GitLab CI) to run fmt/clippy/test and build artifacts on tag.

## Robustness
- [x] After `mkfs`, force partition/FS re-probe (`partprobe`, `udevadm trigger`,
      FSTYPE poll) and retry `udisksctl mount` so verify is not blocked by stale
      udisks metadata; set Windows-friendly MBR type via parted fs-type.
- [ ] Handle remaining partition re-read edge cases after `parted` more
      gracefully if the node never appears.
- [ ] Investigate reliable cancellation of privileged children.
