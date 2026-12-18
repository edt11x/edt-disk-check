# edt-disk-check — Specification

Authoritative functional specification for **edt-disk-check** (product name:
"USB Disk Checker"). This document is the behavioral contract: the *what* and the
*why*. For the *how* (architecture, module wiring) see `DESIGN.md`; for session
status and decisions see `PLAN.md`; for next steps see `TODO.md`.

Another engineer or model should be able to continue the work from this file plus
the source tree. Keep this file in sync when behavior changes (it is a step of
the Commit Workflow).

---

## 1. Purpose

A graphical Linux application that:
1. Tests USB flash drives for read errors and intermittent behavior **without
   writing to them** (so a failing drive stays recoverable).
2. Optionally, and only behind explicit multi-step confirmation, **destructively
   rebuilds** a USB drive as a clean exFAT, FAT32, or NTFS filesystem, testing it
   thoroughly in the process.

The GUI is written in Rust + [Slint](https://slint.dev). It stays unprivileged
and shells out to native Linux tools, escalating per-operation via `pkexec`.

---

## 2. Platform & runtime requirements

- **OS:** Linux (developed/tested on Debian 12, kernel 6.1). exFAT needs kernel
  ≥ 5.4.
- **Toolchain:** Rust edition 2021, Cargo, **rustc >= 1.92** (Slint 1.17 MSRV).
  `./build.sh` installs rustup stable when the compiler is missing or older.
- **Runtime:** a running polkit agent (for graphical `pkexec` prompts) and these
  tools installed (often under `/usr/sbin` on Debian/Ubuntu): `lsblk`, `findmnt`,
  `umount`, `udisksctl`, `wipefs`, `parted`, `badblocks`, `f3probe`, `f3write`,
  `f3read`, `mkfs.exfat`, `mkfs.vfat`, `mkfs.ntfs`, `fsck.exfat`, `fsck.vfat`,
  `ntfsfix`, `journalctl`/`dmesg`, `date`, `sync`, `udevadm`, `partprobe`,
  `pkexec`.
  At startup the app inventories every tool it may invoke
  (`tools::check_expected_tools`). Missing tools produce a top-of-window banner
  and WARN lines in the Log (with Debian/Ubuntu `apt install` hints). When all
  tools are present, a success Log line is written. Tool resolution always
  prefers absolute paths under `/usr/sbin` so desktop launches without sbin on
  PATH still work.
- Crate deps: `slint` 1.17, `serde`, `serde_json`, `regex`, `anyhow`,
  `thiserror`; build-dep `slint-build` 1.17.

---

## 3. Safety requirements (non-negotiable invariants)

These are the most important requirements. Any change MUST preserve them, and
they MUST remain covered by tests.

- **S1 — Only USB, non-system disks may be *destructively rebuilt*.** Rebuild
  eligibility is `can_rebuild() == is_usb && !is_system`. The read-only scan, by
  contrast, is allowed on *any* enumerated disk (`can_scan()`), because it never
  writes (see S3) — this lets a user check an internal or system disk's media
  and files for integrity. The rebuild guard is enforced in the UI (the rebuild
  button/confirmation is disabled for non-USB/system disks) and re-asserted
  inside `rebuild::run` as a final guard.
- **S2 — System-disk detection is conservative.** The disk backing `/`, `/boot`,
  `/boot/efi`, `/home`, `/var`, `/usr` is resolved through mount → partition →
  parent-disk (including LVM-on-LUKS chains) and flagged as a system disk. When
  in doubt, classify as system (i.e. refuse).
- **S3 — The read-only scan never writes.** Both scan passes are strictly read
  only, which is what makes scanning any disk (including a mounted system disk)
  safe. The block pass runs `badblocks -sv -f` (no `-w`); `-f` only bypasses the
  mount check so a mounted disk can be read, it does not enable any writes. The
  file pass mounts read-only (or reads an already-mounted fs in place) and stays
  on the target filesystem. `badblocks -n` (write-based "non-destructive") is
  intentionally NOT offered.
- **S4 — Destructive actions are gated.** The rebuild requires a 3-step,
  click-to-acknowledge confirmation, and the pipeline halts immediately if
  `f3probe` reports counterfeit/fake-capacity flash.
- **S5 — Device nodes are never string-built for targeting.** Paths come
  verbatim from `lsblk`. (Partition child paths are derived only for the freshly
  created partition during rebuild.)
- **S6 — Least privilege.** The GUI process runs unprivileged; only individual
  external commands are elevated via `pkexec`.

---

## 4. Functional requirements

### 4.1 Device enumeration & classification
- Enumerate whole disks with:
  `lsblk --json --bytes -o NAME,PATH,SIZE,MODEL,TRAN,TYPE,MOUNTPOINT,RM,HOTPLUG,RO,VENDOR`.
- For each `type == "disk"` compute `SafetyClass { is_usb, is_system, is_mounted }`.
  - `is_usb`: transport is `usb`.
  - `is_system`: any partition in the disk's subtree is a system mountpoint, or
    the disk backs a system mountpoint per the mount→disk resolution.
  - `is_mounted`: any partition currently mounted.
- Sort eligible devices first, then by name.
- Enumeration is unprivileged and may run at startup and on demand ("Refresh").

### 4.2 Read-only scan (two passes)
Runs on the worker thread; overall progress bar split 0.0–0.5 / 0.5–1.0.

Scanning is allowed on any enumerated disk (system/non-USB included).

- **Pass 1 — block scan.** `badblocks -sv -f -b 4096 <device>` via `pkexec`
  (`-f` allows a mounted device to be read). Parse
  `X% done` and the `Checking blocks 0 to N` preamble to show
  `processed / total blocks (percent)`. Collect bad-block LBAs and the
  `N bad blocks found` summary. Progress mapped to 0.0–0.5. A live read
  throughput (`Read <rate>`) is derived from block progress × block size via
  `ops::rate::RateMeter` and shown on the main page.
- **Pass 2 — file read.** Prove every file is retrievable through the
  filesystem:
  1. Enumerate filesystems on the device with
     `lsblk --json -o PATH,TYPE,FSTYPE <device>`; include `part`/`disk` nodes
     with a non-empty fstype, excluding `swap`, `crypto_LUKS`, `LVM2_member`,
     `linux_raid_member`.
  2. For each: if already mounted (per `findmnt`), read it in place; else mount
     read-only via `udisksctl mount -b <part> -o ro` and remember to unmount it
     afterward.
  3. Walk each mountpoint from the root, collecting regular files (skip symlinks,
     like `find -type f`), staying on a single filesystem — entries whose device
     id differs from the mount root's are skipped (`find -xdev` semantics). This
     keeps a system-disk scan out of `/proc`, `/sys`, `/dev`, `/run`, nested
     mounts, and the USB stick itself.
  4. Read each file end to end **in-process** (Rust `File::read`, 1 MiB chunks,
     bytes discarded). Show each file path in the live status, plus a live read
     throughput (`Read <rate>`) fed from bytes read into `ops::rate::RateMeter`.
     Check the cancel flag between chunks.
  5. Classify read failures: EIO (`raw_os_error == 5`) or any other read error =
     **media fault**; `PermissionDenied`/`NotFound` = **non-media** (reported,
     not counted as media failure).
  6. Unmount everything this pass mounted.
- **Verdict:** PASS iff 0 bad blocks AND no media read failures. Non-media file
  failures produce a warning but do not fail the drive. If the device has no
  mountable filesystem, pass 2 is skipped with a note and the block pass stands.

### 4.2a Filesystem check (fsck)
Unmounts the selected disk, then runs the appropriate filesystem checker on
each data filesystem found by `lsblk` (`fileread::list_filesystems`).

- **Eligibility:** `can_fsck() == !is_system` (and non-empty path). Refused on
  system / OS-mounted disks (same `is_system` definition as S2: disks backing
  `/`, `/boot`, `/boot/efi`, or with mounts at `/`, `/boot`, `/boot/efi`,
  `/home`, `/var`, `/usr`, or `[SWAP]`). Non-USB disks are allowed (unlike
  rebuild) because nothing is erased. Re-asserted inside `ops/fsck::run`.
- **Unmount:** `mount::ensure_unmounted` before the check and again before each
  partition's fsck (desktop remount races).
- **Tool mapping** (`ops/fsck::fsck_command`): `exfat` → `fsck.exfat`;
  `vfat`/`fat`/`fat32`/`msdos` → `fsck.vfat -a`; `ext2`/`ext3`/`ext4` →
  `fsck.ext4 -f`; `ntfs` → `ntfsfix -b`; `xfs` → `xfs_repair -n` (check-only);
  `btrfs` → `btrfs check`. Unsupported types are skipped with a warning.
- **Privilege:** each fsck via `pkexec` through `OpContext::run_command`.
- **Verdict:** success if every checked filesystem exits 0; non-zero fsck status
  (errors found/repaired) fails the operation with guidance to re-run or inspect
  the Log. No filesystems / all skipped → failure.

### 4.3 Destructive rebuild pipeline
Only reachable after the 3-step confirmation. Re-asserts eligibility (S1) first.
Each step is `pkexec`-elevated. Progress fractions in parentheses.

**Unmount-before-write invariant:** before *every* destructive write step
(f3probe, surface test, wipefs, parted, mkfs, fsck), `ensure_unmounted` live-
queries `lsblk -nro PATH,MOUNTPOINT` (not a stale device-list snapshot) and
unmounts any mounts (`umount` via pkexec, fallback `udisksctl unmount`), up to
three rounds with a short settle delay. Desktops often auto-remount USB sticks
between steps; a stale one-shot unmount at the start is not enough. If anything
is still mounted after the attempts, the pipeline aborts and logs the remaining
mounts plus `sudo umount <device>?*`.

1. **Unmount** (0.02): initial `ensure_unmounted` before any write; also logs any
   mounts known from the last device refresh for context.
2. **f3probe** `--destructive --time-ops <device>` (0.08), after another
   `ensure_unmounted`. Pre-flight first: if the device node no longer exists, or
   it is write-protected (`lsblk -ndo RO` returns `1`), abort with that precise
   reason before launching the tool. If output indicates counterfeit/"bad
   news"/damaged → **halt** (S4) with a plain-language verdict and a
   data-recovery hint. No explicit verdict but clean exit → treat as genuine
   with a warning. On any non-zero exit, classify the failure from f3probe's own
   output into a **verdict** the user can act on (`classify_probe_failure`):
   *Damaged* (unreadable/unwritable blocks → replace), *MediaError*
   (I/O/EIO/`read_all` → recover data then replace), *Erratic*
   (assertion/aborted → retry once on another port/cable, else replace),
   *NoOutput*, or *Other*. Always log a "What you can do next" block (reseat on a
   different port/cable, run `f3probe --verbose`, use the read-only Scan to check
   or recover files) and fold a concise reason into the summary. The kernel-log
   investigation (§4.4) then runs.
3. **Surface test (optional)** `badblocks -wsv -b 4096 [-t random] <device>`
   (0.15–0.55), after `ensure_unmounted`. Any bad blocks → abort (do not format a
   bad drive). Bad blocks are listed individually in the log, translating
   badblocks' block numbers into byte offsets and 512-byte sector ranges, plus
   the `(read/write/comparison)` error breakdown. If badblocks itself exits
   non-zero, the failure is reported with its own output and targeted guidance
   (`report_surface_failure_guidance`): *in use / not safe / is mounted / busy*
   (lists current mounts and the `umount` command), *permission*, or *bad
   parameter* (points at the logged command), else a generic "re-run the shown
   command" hint.
4. **Wipe signatures** `wipefs -a <device>` (0.55), after `ensure_unmounted`.
5. **Partition** `parted <device> --script mklabel msdos` then
   `parted <device> --script mkpart primary <fs-type> 1MiB 100%` (0.6), after
   `ensure_unmounted`. `<fs-type>` is `fat32` for FAT32, or `ntfs` for exFAT/NTFS
   (parted has no exfat token; both map to MBR type `0x07` instead of Linux
   `0x83`). Wait for the new partition node (`udevadm settle` + poll).
6. **Format** (0.7), after `ensure_unmounted`: exFAT → `mkfs.exfat -L <LABEL>
   <part>`; FAT32 → `mkfs.vfat -F 32 -n <LABEL> <part>`; NTFS →
   `mkfs.ntfs -Q -F -L <LABEL> <part>`. Label sanitized: keep
   `[A-Za-z0-9_-]`, uppercase; ≤ 11 chars for FAT/exFAT or ≤ 32 for NTFS;
   default `USBDRIVE`. Then **refresh identity**: `sync`, `partprobe`,
   `udevadm trigger --action=change`, `udevadm settle`, and poll `lsblk`/`blkid`
   until the expected `FSTYPE` appears (avoids udisks "not a mountable
   filesystem" right after mkfs).
7. **Verify end-to-end** (0.8–0.95): `udisksctl mount` (retried with short
   settle/re-trigger if udisks is still catching up), `f3write <mp>/`,
   `f3read <mp>/`, detect non-zero lost/corrupted/overwritten sectors, remove
   `*.h2w`, `sync`, unmount. The write/read throughput f3 prints is parsed
   (`ops::rate::parse_rate`) and shown live on the main page (`Write <rate>` /
   `Read <rate>`); the destructive `badblocks -w` surface test shows `R/W <rate>`.
   The desktop often auto-mounts the freshly formatted
   filesystem, so if `udisksctl mount` yields no mountpoint, fall back to
   `findmnt` (an already-mounted fs is not a failure). Corrupted data → fail; a
   genuine mount/tooling problem → "formatted but verify incomplete" (still
   success), and every failure path carries a concise reason (from the tool's
   output/exit code) into both the log and the summary.
8. **fsck** (0.96–1.0), after `ensure_unmounted`: read-only consistency check on
   the unmounted partition: exFAT → `fsck.exfat -n <part>`; FAT32 →
   `fsck.vfat -n <part>`; NTFS → `ntfsfix -n <part>`. Non-zero exit → fail;
   missing tool → skip with warning.

Partition path derivation: append `1` normally, `p1` when the disk name ends in a
digit (nvme/mmc).

### 4.4 Failure diagnostics
On any failure that is **not** a user cancellation, the worker calls
`diagnostics::investigate_failure`:
- Print the exact manual command up front:
  `sudo journalctl -k --since "<start>"` (or `sudo dmesg | tail -n 50`), so the
  user can proceed even if the diagnostics prompt is dismissed.
- Read the kernel log via `pkexec journalctl -k --no-pager -o short-iso --since
  "<test-start − 1s>"`, falling back to `pkexec dmesg --time-format=iso`.
- Keep lines mentioning the device (e.g. `sdb`, `[sdb]`, `sdb1`) or matching
  storage/USB fault keywords (I/O error, medium error, sense key, reset,
  timeout, usb disconnect, over-current, ext4-fs/exfat-fs error, …).
- If no keyword matches, still show the most recent device lines (or the log
  tail) as context.

**Reproducibility / mandatory command trail:** every external tool is invoked
only through `OpContext::run_command(step, program, args, privileged, on_line)`.
That helper **always** writes to the Log, for both success and failure:

1. `--- Step: <name> ---`
2. `$ [pkexec] <exact command line>` (copy-pasteable)
3. Non-progress tool output lines as `  | <line>`
4. `← <program>: OK (exit 0)` or `← <program>: FAILED (exit N)` (or launch error);
   on failure, also any `pkexec` hint (126 / 127)

Example: `$ pkexec /usr/sbin/badblocks -wsv -b 4096 -t random /dev/sdX`
(absolute path after tool resolution; bare `badblocks` is also accepted).

**Log must never be empty on failure:** `fail()` always writes `FAILED: <summary>`
into the Log (not only into the progress/status caption). When `Finished` is
drained, the UI also mirrors `Result: <summary>` into the Log. Warn-level and
"System disk…" block-reason text use a darker orange (`#ef6c00`).

**Log UI:** a `ListView` bound to `log-entries` (`LogEntry { text, level }`).
Each row has a **fixed height (18px)** and uses `overflow: elide` — never
`wrap: word-wrap` with a width derived from `parent.visible-width` (that
combination collapses rows to 0px and makes the Log look empty). The ListView
`min-height` is 200px so a typical operation history is scrollable.
Regression / UI suite: `ui_tests::*` (title/version, startup Log, controls,
Log panel on-screen/scrollable) — notably
`ui_tests::ui_log_panel_shows_entries_on_screen_and_is_scrollable`
(runs on every `cargo test`).

Additionally, when a privileged tool step itself fails, a concise one-line
reason is folded into the operation summary. The reason is chosen as (1) a line
matching an error marker, else (2) the tool's **last non-empty line**, else
(3) the mapped exit code. If a tool prints nothing at all, the log says so and
points at the reproducible `$` command above.

### 4.5 Progress, logging, cancellation
- One operation at a time. Long work runs on a worker thread; the UI polls an
  `mpsc<Update>` channel every 100 ms on the Slint event loop.
- `Update` variants: `Log(LogLine)`,
  `Progress { fraction, phase, detail, rate }` (`rate` is an optional throughput
  label like `Read 28.4 MB/s`, empty when a tick carries none), `Finished(OpOutcome)`.
- Log levels: Info, Warn, Error, Success (UI ints 0/1/2/3).
- Cancellation sets an `AtomicBool`, checked between pipeline steps and (for the
  file pass) between read chunks. Killing a root `pkexec` child from the
  unprivileged parent is best-effort; cancellation between steps is reliable.

---

## 5. UI specification

Single window (`AppWindow`, defined in `ui/app.slint`).

- **Window:** preferred ~1000×800 (min ~820×560); compact padding/spacing so a
  laptop display does not need full-screen height. The Log remains scrollable.
- **Header:** title (`app-title`, e.g. `USB Disk Checker 0.3.1` — semver from
  `Cargo.toml`, bumped when adding features; also drives the window chrome via
  `title: root.app-title`), "Refresh" button, a prominent `GranularProgress` bar
  (fraction + caption `"<phase> - <detail>"`, e.g. block or file counts), and a
  live throughput label below it (`rate`, e.g. `Read 28.4 MB/s`).
- **Left panel:** device list. Each `DeviceRow` shows path, name, size, model,
  transport, and badges. Every disk is selectable (all are scannable). Disks
  that cannot be rebuilt (system/non-USB) show a `block_reason` note; disks that
  cannot be fsck'd (system) show `fsck-block-reason`.
- **Right panel:**
  - "Read-only scan" group: description + "Scan for errors (read-only)" button →
    `scan(index)`. While the scan runs the button stays highlighted (accent,
    `primary`) and reads "Scanning… (running)"; re-clicks are ignored while busy.
  - "Filesystem check" group: description + "Check filesystem (fsck)" button →
    `fsck(index)`. Enabled only when `can-fsck`. While running: highlighted and
    labelled "Checking… (running)".
  - "Destructive rebuild" group: filesystem ComboBox (exFAT/FAT32/NTFS), label
    `LineEdit`, "Run full badblocks surface test" checkbox, "Four patterns"
    checkbox (enabled only when surface test is on), and "Destructive rebuild…"
    button that opens the confirmation overlay. While a rebuild runs this button
    stays highlighted and reads "Rebuilding… (running)"; re-clicks are ignored so
    the confirm dialog cannot reopen. Which button lights up is driven by the
    `running-op` property (0 none, 1 scan, 2 fsck, 3 rebuild).
  - "Operation" group: current phase/summary text + "Cancel" button (enabled
    while busy).
- **Log:** scrollable high-contrast panel (`log-frame` + `ScrollView`, fixed
  20px rows; never variable-height wrapped text). On startup the first line is
  `Application started — USB Disk Checker <version> (built <YYYY-MM-DD>)`
  (`version::startup_log_message`, build date stamped by `build.rs`). Then every
  step, command, tool output, and return code for the current/last operation.
- **Confirmation overlay (3 steps):** step 1 data-loss acknowledgement
  (`ack-data`), step 2 device acknowledgement (`ack-device`), step 3 final
  confirm → fires `rebuild(index, fs_kind, label, surface, full_patterns)`. A
  modal scrim swallows background clicks.

Callbacks (Rust ↔ Slint): `refresh()`, `scan(int index)`, `fsck(int index)`,
`rebuild(int index, int fs_kind, string label, bool surface, bool full_patterns)`,
`cancel-op()`. Key properties: `app-title`, `busy`, `running-op`, `progress`, `phase`,
`progress-caption`, `rate`, `status-summary`, `selected-index`, `devices`,
`log-entries`, `fs-index`, `rebuild-label`, `surface-test`, `surface-full`,
`confirm-visible`, `confirm-step`, `ack-data`, `ack-device`, `missing-tools-banner`.

---

## 6. Data model (`src/model.rs`)

- `Device { path, name, size, model, vendor, tran, mounted_partitions, safety }`
  with `can_scan()` (any disk), `can_fsck()` (non-system), `can_rebuild()` (USB,
  non-system), `fsck_block_reason()`, and `rebuild_block_reason()`.
- `OpKind::{ Scan, Fsck, Rebuild(RebuildOptions) }`.
- `MountedPartition { path, mountpoint }`.
- `SafetyClass { is_usb, is_system, is_mounted }`.
- `RebuildOptions { filesystem: FsKind, label, surface_test, surface_full_patterns }`.
- `FsKind::Exfat | Fat32 | Ntfs` (`from_index`: 0/1/2 from the ComboBox).
- `Update`, `LogLine`/`LogLevel`, `OpOutcome { success, summary }`.

Backend types are deliberately independent of the Slint-generated types so the
logic is unit-testable without a UI.

---

## 7. Module map (see `DESIGN.md` for detail)

`main.rs` (event loop/wiring) · `model.rs` · `lsblk.rs` (enumeration+safety) ·
`privileged.rs` (pkexec streaming runner + `exit_hint`) · `tools.rs` (absolute
path resolution + admin PATH) · `diagnostics.rs` ·
`worker.rs` (thread + triggers diagnostics) · `ops/mod.rs` (`OpContext`) ·
`ops/badblocks.rs` (shared parsing + progress/rate tracker + error-breakdown) ·
`ops/mount.rs` (udisks mount/unmount) · `ops/rate.rs` (throughput metering,
formatting, and f3 rate parsing) · `ops/fileread.rs` (scan pass 2) ·
`ops/scan.rs` (two-pass scan) · `ops/rebuild.rs` (destructive pipeline + fsck +
f3probe/surface-test failure verdicts + bad-block listing). Every external tool
runs through `OpContext::run_command` (step + `$` command + output + return
code). UI in `ui/app.slint` (Log is a fixed-row-height scrollable ListView;
regression test `ui_tests::ui_log_panel_shows_entries_on_screen_and_is_scrollable`).

---

## 8. Packaging & distribution

- `./build.sh` is the top-level release entry point (`-h`/`--help`,
  `-V`/`--version` print the `Cargo.toml` version). It detects the distro from
  `/etc/os-release` (`ID`, `ID_LIKE`):
  - Debian/Ubuntu-like: `dpkg-query` for installed status; `apt-get update &&
    apt-get install -y` for missing build (toolchain, pkg-config, Slint/winit
    headers), runtime (the tools in §2, plus fonts), and packaging
    (`dpkg-dev`, git, tar, gzip) packages. `sudo` when not root.
  - Fedora-like with `dnf`: `rpm -q`, then `dnf install -y` for the matching
    packages. The `.deb` is produced only when `dpkg-deb` is already present.
  - Other distros: print the dependency list and continue only if the required
    tools and pkg-config modules are already installed.
- `packaging/make-dist.sh` (invoked by `build.sh`) → release build + `dist/`
  artifacts:
  - `edt-disk-check_<ver>_<arch>.deb` (via `packaging/build-deb.sh`): library
    deps auto-derived from the binary (`ldd` + `dpkg -S`, paths canonicalized)
    plus the tool packages (exfatprogs, dosfstools, ntfs-3g, f3, parted, udisks2, pkexec,
    util-linux, coreutils); installs binary to `/usr/bin`, `.desktop` to
    `/usr/share/applications`, README to `/usr/share/doc`.
  - `edt-disk-check-<ver>-linux-<arch>.tar.gz`: binary + `install.sh` + desktop +
    README.
  - `edt-disk-check-<ver>.bundle`: git bundle of the repository (`git bundle
    create … --all`); clone with
    `git clone edt-disk-check-<ver>.bundle edt-disk-check-linux`.
- `install.sh` (universal): detects apt/dnf/pacman/zypper, installs tool deps,
  places binary and desktop entry; supports `--uninstall`, `--skip-deps`,
  `--help`.
- Release profile: LTO, `codegen-units = 1`, strip, `panic = "abort"` → one
  self-contained binary. `/target` and `/dist` are git-ignored.

---

## 9. Testing requirements

- All pure/parsing/classification logic MUST have `#[cfg(test)]` unit tests in
  the same file; tests must be deterministic and free of real device I/O.
- The safety invariant (S1/S2) is asserted against the host's real block devices
  in `lsblk.rs` tests: no system/non-USB disk is ever eligible.
- Current suite: **72 tests** covering safety (incl. `can_fsck`), lsblk JSON
  parsing, badblocks parsing/progress and error-breakdown parsing,
  filesystem-label sanitization, partition-path building, parted fs-type /
  blkid-type matching, f3read loss detection,
  tool-failure concise-reason distillation (incl. last-line fallback), f3probe
  failure classification, throughput metering/formatting and f3 rate parsing,
  filesystem enumeration, file-tree walking, read-error classification,
  mountpoint parsing, scan preview, diagnostics filtering + recent-context,
  pkexec exit-code hints, output sanitization, version/build-date identity, tool
  path resolution + startup inventory alerts, fsck command mapping, and the UI
  suite (title, startup Log, scan/fsck/rebuild controls, missing-tools banner,
  Log-panel visibility/scrollability).
- Quality gates (all must pass): `cargo test`, `cargo fmt --check`,
  `cargo clippy --all-targets` (warning-free), `shellcheck install.sh
  packaging/*.sh build.sh tests/build_sh_cli.sh`, and `tests/build_sh_cli.sh`.

---

## 10. Conventions & constraints

- Reusable Cursor workflows under `.cursor/`: **Build and Install Workflow** and
  **Commit Workflow** (skills + commands). Commit messages use Conventional
  Commits.
- Do not add write paths to the read-only scan. Do not weaken the safety gate.
  Prefer extending the shared helpers (`ops/badblocks.rs`, `ops/mount.rs`,
  `privileged::exit_hint`, `report_tool_failure`) over duplicating logic.

---

## 11. Known limitations

- Mid-operation cancel of a root `pkexec` child is best-effort.
- The file-read pass reads as the current user; root-only files on non-FAT
  filesystems report as non-media failures rather than being verified (typical
  USB media is FAT/exFAT/NTFS and fully readable by the mounting user).
- Reading kernel logs generally needs root, so diagnostics trigger a `pkexec`
  prompt.
- Not yet exercised end-to-end against real failing/fake hardware in CI.

## 12. Future work

See `TODO.md` (real-hardware validation, parser fixtures, ddrescue rescue
action, saveable report, AppImage/Flatpak, GitLab CI, real `.deb` maintainer,
partition re-read robustness).
