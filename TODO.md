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
- [ ] Verify the read-only file pass mounts `ro`, streams filenames, and unmounts
      cleanly; confirm the rebuild's final `fsck` reports clean on a fresh fs.
- [ ] Verify `.deb` install on a clean Debian/Ubuntu VM (`apt install ./*.deb`).
- [ ] Verify `install.sh` on Fedora and/or Arch (package-name coverage).
- [ ] Add integration tests that feed captured `badblocks`/`f3read` output through
      the parsers (fixtures), so parsing regressions are caught without hardware.

## Features / UX
- [ ] Show f3probe real-vs-reported capacity and read/write speeds prominently.
- [ ] Optional read-only "rescue/image with ddrescue" action for failing drives
      (pull data off before any scan).
- [ ] Persist a per-run report (log + verdict) to a file the user can save.
- [ ] Desktop icon asset instead of the themed `drive-removable-media-usb` name.

## Packaging / release
- [ ] Set a real `Maintainer` in `packaging/build-deb.sh`.
- [ ] Consider an AppImage/Flatpak for fully self-contained GUI-lib bundling.
- [ ] Optional bundled polkit policy to reduce repeated prompts (security review
      required before doing this).
- [ ] CI pipeline (GitLab CI) to run fmt/clippy/test and build artifacts on tag.

## Robustness
- [ ] Handle partition re-read failures after `parted` more gracefully
      (`partprobe` fallback).
- [ ] Investigate reliable cancellation of privileged children.
