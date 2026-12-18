# USB Disk Checker

A graphical Linux application (Rust + [Slint](https://slint.dev)) for testing USB
flash drives and, when explicitly confirmed, destructively rebuilding them as a
clean exFAT, FAT32, or NTFS drive. The GUI stays unprivileged and shells out to
native tools, requesting root per-operation via `pkexec` (polkit).

## Safety first

- The **destructive rebuild** is restricted to devices whose transport is
  **USB** and that are **not part of the running system**. Internal/system disks
  have the rebuild controls disabled and show why.
- The **read-only scan** is allowed on **any** disk (it never writes), so you can
  integrity-check an internal or system disk too.
- The disk backing `/`, `/boot`, `/boot/efi` (including LVM-on-LUKS setups) is
  resolved via `findmnt` + `lsblk -s` and flagged as a system disk, in addition
  to a subtree mountpoint scan.
- The destructive rebuild requires a three-step, click-to-acknowledge
  confirmation and re-asserts rebuild eligibility as a final guard before doing
  anything.

## What it does

**Read-only scan (default):** runs in two strictly read-only passes.
1. **Block pass** - reads every block with `badblocks -sv -f` (the `-f` lets it
   read a mounted device).
2. **File pass** - reads every regular file on each filesystem end to end
   (in-process, discarding the bytes), mounting *read-only* if not already
   mounted. The walk stays on a single filesystem, so it never wanders into
   `/proc`, `/sys`, `/dev`, or other mounts. The live status shows each file as
   it is read. A block can pass the raw scan yet be unreadable through the
   filesystem (or vice-versa), so this proves the actual data is retrievable.

No writes are ever made to the device, so a failing drive stays intact and its
data remains recoverable. Because it never writes, the scan is safe on **any**
disk - including a mounted system disk, so you can integrity-check an internal
drive too. (The write-based `badblocks -n` "non-destructive read-write" test is
intentionally not offered, since it still writes to every block.)

**Filesystem check:** unmounts the selected drive, then runs the appropriate
`fsck` on each data filesystem (may repair metadata). Refused on **system /
OS-mounted** disks. Non-USB disks are allowed when they are not part of the
running system.

While reading or writing, a **live data rate** (e.g. `Read 28.4 MB/s`,
`Write 14.5 MB/s`) is shown on the main page for every heavy pass - the block
scan, the file-read pass, the destructive surface test, and f3write/f3read.
The button that started the running test stays highlighted so it is always clear
which operation is in progress.

**Destructive rebuild (gated):** mirrors the manual workflow. Before every
destructive write step the drive is live-checked and unmounted if needed
(desktops often remount USB sticks between steps):
1. Unmount every currently mounted partition (live `lsblk` query, not a stale
   snapshot).
2. `f3probe --destructive --time-ops` - detects counterfeit/fake-capacity flash
   (halts if fake); unmount check first.
3. Optional full `badblocks -w` surface test (4 patterns, or a single random
   pass); unmount check first.
4. `wipefs -a`, then a fresh MBR (`msdos`) table with one partition
   (`parted mkpart primary <fat32|ntfs> 1MiB 100%` — Windows-friendly MBR type);
   unmount check first.
5. `mkfs.exfat`, `mkfs.vfat -F 32`, or `mkfs.ntfs -Q -F` (per ComboBox); unmount check first.
   Then `partprobe` + `udevadm trigger/settle` so udisks sees the new filesystem.
6. End-to-end verify: mount via `udisksctl` (with retries), `f3write` then `f3read`, clean up
   `*.h2w`, `sync`, unmount.
7. Final consistency check: `fsck.exfat -n`, `fsck.vfat -n`, or `ntfsfix -n` on the
   unmounted, freshly built filesystem (unmount check first).

## Installing

Prebuilt installers bundle the app and pull in every required tool
automatically. Build them on a machine with the Rust toolchain:

```bash
packaging/make-dist.sh
```

This produces, in `dist/`:

- `edt-disk-check_<ver>_<arch>.deb` - Debian/Ubuntu package.
- `edt-disk-check-<ver>-linux-<arch>.tar.gz` - portable bundle for any distro.
- `edt-disk-check-<ver>.bundle` - git bundle of the repository (all local
  branches + tags). Clone with
  `git clone edt-disk-check-<ver>.bundle edt-disk-check-linux`.

### Debian / Ubuntu (.deb)

`apt` resolves and installs all dependencies (exfatprogs, dosfstools, f3,
parted, udisks2, pkexec, GUI libraries, ...):

```bash
sudo apt install ./dist/edt-disk-check_<ver>_amd64.deb
```

### Any other distro (portable tarball)

The bundled `install.sh` detects the package manager (apt / dnf / pacman /
zypper), installs the dependencies, and places the prebuilt binary and desktop
launcher:

```bash
tar xzf edt-disk-check-<ver>-linux-x86_64.tar.gz
cd edt-disk-check-<ver>-linux-x86_64
sudo ./install.sh            # add --skip-deps to install the app only
```

Uninstall with `sudo ./install.sh --uninstall` (or `sudo apt remove
edt-disk-check` for the .deb).

After installing, launch **USB Disk Checker** from your application menu or run
`edt-disk-check`. Run it as your normal user; privileged steps prompt via
pkexec.

## Requirements

- Rust edition 2021 and Cargo, **rustc >= 1.92** (Slint 1.17's minimum). Distro
  packages are often older; `./build.sh` installs stable with rustup when needed.
- A polkit agent (for the graphical `pkexec` prompts).
- Native tools on `PATH` (or under `/usr/sbin`): `lsblk`, `findmnt`, `umount`,
  `udisksctl`, `wipefs`, `parted`, `badblocks`, `f3probe`, `f3write`, `f3read`,
  `mkfs.exfat`, `mkfs.vfat`, `mkfs.ntfs`, `fsck.exfat`, `fsck.vfat`, `ntfsfix`. The app checks for these
  at startup and shows a banner + Log warning if any are missing.

On Debian/Ubuntu:

```bash
sudo apt install e2fsprogs exfatprogs dosfstools ntfs-3g f3 util-linux parted udisks2 policykit-1
```

## Build & run

`./build.sh` is the release entry point. It detects Debian/Ubuntu (apt) or
Fedora (dnf), installs only the missing build, runtime, and packaging packages,
ensures rustc >= 1.92, then runs `packaging/make-dist.sh`:

```bash
./build.sh            # also: ./build.sh --help, ./build.sh --version
```

That writes `dist/` (`.deb` when `dpkg-deb` is available, portable tarball, and
git bundle). On an unrecognized distro it prints the dependency list and
continues only when those tools are already installed.

A manual release build, without the dependency installer:

```bash
cargo build --release
./target/release/edt-disk-check
```

Or run directly during development:

```bash
cargo run            # debug build
cargo run --release
```

The window title and heading show **USB Disk Checker \<version\>** (from
`Cargo.toml`; bump the minor when adding features). The Log opens with a startup
line that includes the version and UTC build date. The release profile enables
LTO and strips symbols, producing one portable executable you can copy and run
on any matching Linux desktop.

## Failure diagnostics

When a scan or rebuild fails (and it was not cancelled), the app automatically
investigates the kernel log for clues, scoped to the device under test and to
the time window since the test started:

- It records the test start time and runs `journalctl -k --since <start>`
  (falling back to `dmesg` if journalctl is unavailable).
- It keeps log lines that mention the device (e.g. `sdb`, `[sdb]`, `sdb1`) or
  match storage/USB fault keywords (I/O error, medium error, sense key, USB
  disconnect, controller reset/timeout, etc.) and appends them to the log.
- If no fault keywords match, it still shows the most recent kernel lines for
  the device (or the log tail) as context, and it always prints the exact
  `journalctl`/`dmesg` command so you can inspect the log yourself.

Reading the kernel log usually requires root on modern distros
(`kernel.dmesg_restrict=1`, journal ACLs), so this step also goes through
`pkexec` and may prompt for authentication.

Every external command goes through one helper that always writes a full trail
into the scrollable **Log** panel: step name, exact `$ [pkexec] …` command,
tool output, and `← tool: OK (exit 0)` / `← tool: FAILED (exit N)`. Example:
`$ pkexec badblocks -wsv -b 4096 -t random /dev/sdX`. Copy that line into a
terminal to reproduce a failure. Failures also add `FAILED: …` and a final
`Result: …` in the Log (not only the progress caption). On non-zero exit the
Log includes any `pkexec` hint (126 = auth dismissed/denied, 127 = not
installed) and a concise reason is carried into the operation summary (e.g.
`f3probe failed: device is write-protected (read-only)`). Before running
`f3probe`, the app also checks that the device node still exists and is not
write-protected (`lsblk -ndo RO`).

When the destructive **surface test** (`badblocks -w`) finds bad blocks, each one
is listed as a byte offset and 512-byte sector range together with the
read/write/comparison error breakdown, so you can see exactly which sectors are
bad. If `badblocks` itself fails to run, the app diagnoses why - a partition
being mounted/in use (it lists the current mounts and the `umount` command to
fix it), a permission problem, or a bad parameter - and points you at the logged
command to reproduce it.

For `f3probe` specifically, a failure is interpreted into a plain-language
**verdict** so you know what to do with the drive: *damaged* (unreadable/
unwritable blocks - replace it), a *media/I/O error* (the drive is failing - use
the read-only scan to recover data first, then replace it), *erratic/aborted*
(retry once on another USB port/cable, otherwise replace it), or no diagnosis at
all. Every f3probe failure is followed by a short "What you can do next" list
(reseat on a different port/cable, run `f3probe --verbose` yourself, use the
read-only scan to check or copy off files), and the kernel-log investigation
above then runs.

## Test

```bash
cargo test
```

`tests/build_sh_cli.sh` checks `build.sh` `--help` / `--version` and distro
detection without installing packages. The Rust suite covers the core safety
invariant (no system/non-USB disk is ever rebuild-eligible, while every disk is
scannable, checked against the host's real
block devices), lsblk JSON
parsing, `badblocks` output parsing/progress tracking and error-breakdown
parsing, filesystem-label sanitization, partition-path construction, `f3read`
data-loss detection, tool-failure concise-reason distillation (including the
last-line fallback), kernel-log diagnostic filtering, mountpoint parsing,
filesystem enumeration, file-tree walking, read-error (media vs. non-media)
classification, `f3probe` failure classification, throughput metering/formatting
plus f3 rate parsing, version/build-date identity, and a UI unit-test array
(`ui_tests`) for the versioned title, startup Log line, primary controls, and
Log-panel visibility/scrollability.

## Project layout

```
build.sh              dependency install + release/packaging entry point
tests/build_sh_cli.sh CLI, version, and distro-detection checks
src/
  main.rs         Slint event loop + UI wiring
  version.rs      semver + build date helpers
  tools.rs        tool path resolution + startup inventory
  ui_tests.rs     UI unit/regression tests (test-only)
  model.rs        UI-independent shared types
  lsblk.rs        device enumeration + safety classification
  privileged.rs   pkexec streaming command runner
  diagnostics.rs  kernel-log investigation on failure
  worker.rs       background op orchestration
  ops/
    mod.rs        OpContext (log/progress/rate/cancel/start-time)
    badblocks.rs  shared badblocks parsing + progress/rate tracker
    mount.rs      shared udisks mount/unmount helpers
    rate.rs       throughput metering + f3 rate parsing/formatting
    fileread.rs   scan pass 2: read every file in-process
    fsck.rs       unmount + filesystem check (mapped fsck tools)
    scan.rs       read-only scan (two passes)
    rebuild.rs    destructive test + reformat pipeline (+ fsck, f3probe verdicts)
ui/app.slint      the entire UI
packaging/        desktop entry, build-deb.sh, make-dist.sh
install.sh        universal installer
```

See [SPEC.md](SPEC.md) for the full application specification, [DESIGN.md](DESIGN.md)
for architecture and rationale, [PLAN.md](PLAN.md) for session memory/status, and
[TODO.md](TODO.md) for next steps.

## Development workflows

Two reusable Cursor workflows live under `.cursor/` (as skills and commands):

- **Build and Install Workflow** - run/expand tests, lint (fmt/clippy/
  shellcheck), de-duplicate, clean build, and build installers.
- **Commit Workflow** - review state, update CLI help/docs/memory files, stage,
  write a Conventional Commits message, commit, and push.

Invoke them by asking Cursor to run the named workflow.

## Notes

- Each privileged step raises its own polkit prompt (by design).
- Mid-operation cancellation of a root process launched via `pkexec` is
  best-effort; cancellation between discrete pipeline steps is reliable.
- USB flash has no manageable spare-sector remapping - any bad blocks mean you
  should stop trusting the drive.
