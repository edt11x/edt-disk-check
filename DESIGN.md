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
| `main.rs` | Slint event loop; wires UI callbacks to the worker; drains `Update`s on a 100 ms timer and reflects them into UI properties/models. |
| `model.rs` | UI-independent types: `Device`, `SafetyClass`, `OpKind`, `RebuildOptions`, `Update`, `LogLine`, `OpOutcome`. |
| `lsblk.rs` | `lsblk --json` enumeration; resolves system disks via `findmnt` + `lsblk -s`; computes `is_usb` / `is_system` / `is_mounted`. |
| `privileged.rs` | Runs external commands (optionally via `pkexec`), streaming `\r`/`\n`-delimited output chunks; best-effort cancel. |
| `ops/mod.rs` | `OpContext`: log/progress/finish helpers, cancel flag, and test start time. |
| `ops/badblocks.rs` | Shared `badblocks` output parsing + `ProgressTracker` (block-count/percent detail). |
| `ops/scan.rs` | Read-only scan (`badblocks -sv`). |
| `ops/rebuild.rs` | Destructive pipeline: unmount, f3probe, optional surface test, wipefs, parted, mkfs, f3write/f3read verify. |
| `worker.rs` | Runs the chosen op on a thread; triggers diagnostics on failure. |
| `diagnostics.rs` | On failure, searches kernel logs (`journalctl -k --since`, fallback `dmesg`) for device-related faults. |

## Key decisions

- **Safety gate:** only `is_usb && !is_system` devices are operable. System-disk
  detection follows LVM/LUKS chains, so encrypted-root laptops are protected.
  Enforced in the UI (non-selectable rows) and re-asserted in `rebuild::run`.
- **Privilege model:** the GUI stays unprivileged; each privileged action runs
  through `pkexec` (per-operation polkit prompt). Chosen over a single root
  helper for simplicity and least privilege.
- **Read-only scan only:** the non-destructive scan never writes, so a failing
  drive stays recoverable. `badblocks -n` (write-based "non-destructive") is
  intentionally not offered.
- **Destructive path is gated:** a 3-step click-through confirmation, and the
  pipeline halts if `f3probe` flags counterfeit flash.
- **Progress detail:** `badblocks` block counts are parsed to show
  `processed / total blocks (percent)` in a header progress bar.
- **Single self-contained binary:** Slint UI compiled in; release profile uses
  LTO + strip. Runtime deps are system libs + the native tools.

## Threading & cancellation

Long operations run on a worker thread and communicate via `mpsc<Update>`, drained
by a Slint timer on the UI thread (`invoke`-free polling). Cancellation sets an
`AtomicBool`; between pipeline steps it is reliable, but a root child launched by
`pkexec` cannot always be killed by the unprivileged parent, so mid-step cancel is
best-effort.

## Packaging

`packaging/make-dist.sh` builds the release binary and produces a `.deb`
(dependencies auto-derived from the binary via `ldd` + `dpkg -S`, plus the tool
packages) and a portable tarball bundling `install.sh`. See `README.md`.
