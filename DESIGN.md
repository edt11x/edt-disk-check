# Design

Architecture and key design decisions for **edt-disk-check**, a Slint + Rust
Linux GUI that tests USB drives and rebuilds them.

## High-level architecture

```
Slint UI (ui/app.slint)
   |  callbacks (refresh / scan / rebuild / cancel)  ^ properties + timer-drained updates
   v                                                 |
main.rs  --- spawns --->  worker thread (worker.rs)
                              |  OpContext (mpsc Sender<Update> + cancel flag + start time)
                              v
                          ops/scan.rs      ops/rebuild.rs
                              \                /
                               ops/badblocks.rs (shared parsing)
                              |
                          privileged.rs  --- pkexec <tool> --->  native binaries (root)
                              ^
                          diagnostics.rs (on failure: journalctl/dmesg)
   lsblk.rs (unprivileged enumeration + safety classification)
```

## Modules

| Module | Responsibility |
|--------|----------------|
| `main.rs` | Slint event loop; wires UI callbacks to the worker; drains `Update`s on a 100 ms timer and reflects them into UI properties/models; sets `app-title`, pushes the startup Log line, and runs the tool inventory. |
| `version.rs` | Semver (`CARGO_PKG_VERSION`) + build date (`EDT_BUILD_DATE`); `window_title()` / `startup_log_message()`. |
| `tools.rs` | Absolute-path resolution + admin PATH; `EXPECTED_TOOLS` catalog and `check_expected_tools` startup inventory. |
| `ui_tests.rs` | UI unit/regression tests (title, startup Log, controls, Log panel, missing-tools banner) via `i-slint-backend-testing` (test-only). |
| `model.rs` | UI-independent types: `Device`, `SafetyClass`, `OpKind`, `RebuildOptions`, `Update`, `LogLine`, `OpOutcome`. |
| `lsblk.rs` | `lsblk --json` enumeration; resolves system disks via `findmnt` + `lsblk -s`; computes `is_usb` / `is_system` / `is_mounted`. |
| `privileged.rs` | Runs external commands (optionally via `pkexec`), streaming `\r`/`\n`-delimited output chunks; best-effort cancel. |
| `ops/mod.rs` | `OpContext`: log/progress/rate/finish helpers, cancel flag, and test start time. |
| `ops/badblocks.rs` | Shared `badblocks` output parsing + `ProgressTracker` (block-count/percent detail + throughput via `RateMeter`). |
| `ops/mount.rs` | Shared udisks mount/unmount helpers (`parse_mountpoint`, `current_mountpoint`, `mount` ro/rw, `unmount`); reused by scan pass 2 and rebuild verify. |
| `ops/rate.rs` | Throughput metering (`RateMeter`, smoothed EMA over cumulative-byte samples), `format_rate`, and `parse_rate` (lifts f3write/f3read's own speed from output). |
| `ops/fileread.rs` | Scan pass 2: enumerate filesystems (lsblk JSON), mount read-only, walk the tree, read every file in-process (metering throughput), classify media vs. non-media read errors. |
| `ops/fsck.rs` | Standalone filesystem check: unmount then run mapped fsck per data filesystem; refused on system disks. |
| `ops/scan.rs` | Two-pass read-only scan: pass 1 `badblocks -sv` (0-0.5 progress), pass 2 file-read (0.5-1.0); combines both into one verdict. |
| `ops/rebuild.rs` | Destructive pipeline: live `ensure_unmounted` before every write, f3probe (+ failure verdict classification), optional surface test, wipefs, parted (Windows-friendly MBR fs-type), mkfs (exFAT/FAT32/NTFS), post-mkfs identity refresh (`partprobe`/`udevadm` + FSTYPE poll), f3write/f3read verify with mount retries, final read-only `fsck`/`ntfsfix`; `fail()` always logs to the Log. |
| `worker.rs` | Runs the chosen op on a thread; triggers diagnostics on failure. |
| `diagnostics.rs` | On failure, searches kernel logs (`journalctl -k --since`, fallback `dmesg`) for device-related faults. |

## Key decisions

- **Safety gate (per-operation):** the *destructive rebuild* is restricted to
  `can_rebuild() == is_usb && !is_system` (enforced in the UI and re-asserted in
  `rebuild::run`). The *filesystem check* is restricted to
  `can_fsck() == !is_system` (may repair metadata; non-USB allowed). The
  *read-only scan* is allowed on any disk (`can_scan()`) since it never writes,
  so a user can integrity-check an internal or system disk. System-disk
  detection follows LVM/LUKS chains, so encrypted-root laptops are still
  protected from fsck and the destructive path.
- **Privilege model:** the GUI stays unprivileged; each privileged action runs
  through `pkexec` (per-operation polkit prompt). Chosen over a single root
  helper for simplicity and least privilege.
- **Read-only scan only:** the non-destructive scan never writes, so a failing
  drive stays recoverable and it is safe on any disk (including a mounted system
  disk: pass 1 adds `badblocks -f` to read a mounted device; pass 2 stays on the
  target filesystem via a device-id check so it never wanders into `/proc`,
  `/sys`, `/dev`, or other mounts). `badblocks -n` (write-based "non-destructive")
  is intentionally not offered.
- **Two-pass scan:** a block-level pass (`badblocks`) plus a filesystem-level
  file-read pass, because a block can pass the raw surface scan yet be
  unreadable through the filesystem (or vice-versa). Pass 2 mounts read-only
  and reads files in-process (Rust `File::read`, bytes discarded) rather than
  spawning `dd` per file - no per-file process overhead and precise `io::Error`
  classification (EIO = media fault; permission/not-found = non-media).
- **Rebuild proves integrity twice:** end-to-end `f3write`/`f3read` through the
  new filesystem, then a read-only `fsck.exfat -n` / `fsck.vfat -n` on the
  unmounted partition. Verification tolerates the desktop auto-mounting the new
  filesystem (falls back to `findmnt` when `udisksctl mount` reports it is
  already mounted) and reports a concrete reason if a verify step genuinely
  fails.
- **Unmount before every write:** `ensure_unmounted` live-queries `lsblk` and
  unmounts (up to 3 rounds) before f3probe, surface test, wipefs, parted, mkfs,
  and fsck. A one-shot unmount from the device-list snapshot is not enough -
  desktops remount USB sticks between steps, which is what produced
  "Surface test failed: /dev/sdX is mounted".
- **Version in the chrome:** `Cargo.toml` semver is the source of truth (bump
  minor when adding features). `build.rs` stamps `EDT_BUILD_DATE` (UTC). The
  window title and in-window heading are `USB Disk Checker <version>` via the
  `app-title` property; the first Log line announces start + version + build date.
- **Startup tool inventory:** every binary the app may invoke is listed in
  `tools::EXPECTED_TOOLS`. At launch, missing tools produce a top banner
  (`missing-tools-banner`) and Log WARN lines with package/`apt install` hints;
  when all are present a success Log line is written. `run_command` resolves
  tools to absolute paths (and startup enriches PATH with `/usr/sbin`) so
  desktop launches without sbin still find `badblocks` et al. under `pkexec`.
- **Failures are self-explanatory:** every external tool runs only through
  `OpContext::run_command`, which always logs step name, exact `$` command,
  tool output, and return code (OK or FAILED) into a high-contrast scrollable
  Log (`log-frame`, fixed 20px rows; variable-height wrapped Text previously
  collapsed / near-white ink was invisible on light themes; regression:
  `ui_tests::ui_log_panel_shows_entries_on_screen_and_is_scrollable`).
  `log()` also mirrors to stderr. `fail()` also writes `FAILED: <summary>`;
  `Finished` mirrors `Result:`.
  `concise_reason` prefers an error-marker line, then the tool's last non-empty
  line, then the exit code. The surface test lists each bad block as a byte
  offset + 512-byte sector range with the read/write/comparison breakdown, and
  classifies a badblocks *run* failure (in-use/mounted/busy → lists mounts +
  `umount` command, permission, bad parameter). `f3probe` also runs pre-flight
  checks (device node still present; not write-protected via `lsblk -ndo RO`)
  so the common immediate-failure causes are named before the tool even launches.
  A non-zero `f3probe` exit is additionally classified from its output
  (`classify_probe_failure`) into a plain-language verdict - Damaged, MediaError,
  Erratic, NoOutput, or Other - so the user is told whether to retry, recover
  data, or replace the drive, always with a "What you can do next" block.
  `diagnostics` always prints the manual `journalctl`/`dmesg` command (so the
  user has a path forward even if its own prompt is dismissed) and, absent fault
  keywords, shows recent device/tail context.
- **Destructive path is gated:** a 3-step click-through confirmation, and the
  pipeline halts if `f3probe` flags counterfeit flash.
- **Progress detail:** `badblocks` block counts are parsed to show
  `processed / total blocks (percent)` in a header progress bar. A live data rate
  is shown alongside it: computed from bytes×time via a smoothed `RateMeter`
  (block scan, file-read pass, surface test) or parsed from f3's own output
  (`f3write`/`f3read`). The meter rebases across `badblocks` pass boundaries so a
  counter reset never yields a negative rate.
- **Which test is running is obvious:** the launching button stays highlighted
  (`primary`) and relabels to "…(running)" via a `running-op` property; it is kept
  enabled so it renders lit but ignores re-clicks while busy (so the rebuild
  confirm dialog cannot reopen mid-run).
- **Single self-contained binary:** Slint UI compiled in; release profile uses
  LTO + strip. Runtime deps are system libs + the native tools.

## Threading & cancellation

Long operations run on a worker thread and communicate via `mpsc<Update>`, drained
by a Slint timer on the UI thread (`invoke`-free polling). Cancellation sets an
`AtomicBool`; between pipeline steps it is reliable, but a root child launched by
`pkexec` cannot always be killed by the unprivileged parent, so mid-step cancel is
best-effort.

## Packaging

`./build.sh` installs distro build, runtime, and packaging dependencies (apt on
Debian/Ubuntu, dnf on Fedora; Rust >= 1.92 via rustup when the system compiler
is older than Slint 1.17) and then runs `packaging/make-dist.sh`. That script
builds the release binary and produces a `.deb` (dependencies auto-derived from
the binary via `ldd` + `dpkg -S`, plus the tool packages) and a portable
tarball bundling `install.sh`. See `README.md`.
