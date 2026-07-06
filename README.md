# USB Disk Checker

A graphical Linux application (Rust + [Slint](https://slint.dev)) for testing USB
flash drives and, when explicitly confirmed, destructively rebuilding them as a
clean exFAT (or FAT32) drive. The GUI stays unprivileged and shells out to
native tools, requesting root per-operation via `pkexec` (polkit).

## Safety first

- Only devices whose transport is **USB** and that are **not part of the running
  system** can be selected. Internal/system disks are shown greyed-out and are
  non-selectable.
- The disk backing `/`, `/boot`, `/boot/efi` (including LVM-on-LUKS setups) is
  resolved via `findmnt` + `lsblk -s` and flagged as a system disk, in addition
  to a subtree mountpoint scan.
- The destructive rebuild requires a three-step, click-to-acknowledge
  confirmation and re-asserts device eligibility as a final guard before doing
  anything.

## What it does

**Non-destructive scan (default):** tests every block with `badblocks`.
- Read-only (`badblocks -sv`) - completely safe.
- Non-destructive read-write (`badblocks -nsv`) - writes and restores each
  block, catching write-side/intermittent faults without losing data.

**Destructive rebuild (gated):** mirrors the manual workflow:
1. Unmount every mounted partition.
2. `f3probe --destructive --time-ops` - detects counterfeit/fake-capacity flash
   (halts if fake).
3. Optional full `badblocks -w` surface test (4 patterns, or a single random
   pass).
4. `wipefs -a`, then a fresh MBR (`msdos`) table with one partition
   (`parted mkpart primary 1MiB 100%`).
5. `mkfs.exfat` (or `mkfs.vfat -F 32`).
6. End-to-end verify: mount via `udisksctl`, `f3write` then `f3read`, clean up
   `*.h2w`, `sync`, unmount.

## Requirements

- Rust (edition 2021) and Cargo.
- A polkit agent (for the graphical `pkexec` prompts).
- Native tools on `PATH`: `lsblk`, `findmnt`, `umount`, `udisksctl`, `wipefs`,
  `parted`, `badblocks`, `f3probe`, `f3write`, `f3read`, `mkfs.exfat`,
  `mkfs.vfat`.

On Debian/Ubuntu:

```bash
sudo apt install exfatprogs dosfstools f3 util-linux parted udisks2 policykit-1
```

## Build & run

```bash
cargo build --release
cargo run --release
```

## Test

```bash
cargo test
```

The tests assert the core safety invariant (no system/non-USB disk is ever
reported as eligible) against the host's real block devices.

## Notes

- Each privileged step raises its own polkit prompt (by design).
- Mid-operation cancellation of a root process launched via `pkexec` is
  best-effort; cancellation between discrete pipeline steps is reliable.
- USB flash has no manageable spare-sector remapping - any bad blocks mean you
  should stop trusting the drive.
