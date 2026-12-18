---
name: build-and-install-workflow
description: >-
  Full build-and-install pipeline for the edt-disk-check project: run and expand
  the test suite, lint (fmt/clippy/shellcheck), de-duplicate code, do a clean
  build, and build the installer artifacts. Use when the user asks to run the
  "build and install workflow", prepare a release, or do a full build/verify of
  this project.
disable-model-invocation: true
---

# Build and Install Workflow

Run this pipeline for the `edt-disk-check` Rust + Slint project. Stop and report
if any step fails and cannot be fixed.

```
Progress:
- [ ] 1. Tests: run and expand
- [ ] 2. Lint: fmt, clippy, shellcheck
- [ ] 3. De-duplicate
- [ ] 4. Clean build
- [ ] 5. Build installer (+ git bundle)
- [ ] 6. (Optional) Commit Workflow
```

## 1. Tests: run and expand
- Run `cargo test`.
- If a test FAILS: first decide whether the code or the test is wrong. Fix it,
  then add extra tests around that area to cover the edge case that broke.
- Look for untested pure functions (parsers, formatters, classification) and add
  focused unit tests in a `#[cfg(test)] mod tests` in the same file. Keep tests
  deterministic and free of real device I/O.
- The UI Log regression
  (`ui_tests::ui_log_panel_shows_entries_on_screen_and_is_scrollable`) must pass:
  it proves Log rows have non-zero height and that content exceeds the viewport
  (scrollable). Do not disable or ignore it.

## 2. Lint
- `cargo fmt` (apply) and confirm `cargo fmt --check` is clean.
- `cargo clippy --all-targets` must be warning-free. Fix warnings where feasible.
- `shellcheck install.sh packaging/*.sh` must be clean.

## 3. De-duplicate
- Scan for copy-pasted logic (e.g. output parsing, progress formatting) and
  extract shared helpers. Shared `badblocks` parsing lives in
  `src/ops/badblocks.rs`; add to it rather than re-implementing in call sites.

## 4. Clean build
- `cargo clean && cargo build` must succeed with no warnings.
- Re-run `cargo test` to confirm the clean build still passes.

## 5. Build installer (+ git bundle)
- `./build.sh` installs distro dependencies and Rust >= 1.92 if needed, then
  runs `packaging/make-dist.sh`. Use it on a fresh machine; the steps below
  still call `make-dist.sh` directly when dependencies are already present.
- `packaging/make-dist.sh` builds the release binary and produces:
  - `dist/edt-disk-check_<ver>_<arch>.deb`
  - `dist/edt-disk-check-<ver>-linux-<arch>.tar.gz` (portable)
  - `dist/edt-disk-check-<ver>.bundle` (git bundle of the repository: all
    local branches + tags via `git bundle create … --all`)
- Sanity-check the `.deb` with `dpkg-deb -I dist/*.deb` (verify Depends) and
  `dpkg-deb -c dist/*.deb` (verify layout).
- Sanity-check the git bundle with `git bundle verify dist/*.bundle` (already
  run inside `make-dist.sh`; re-run if you need to confirm after the fact).
- Clone from the bundle later with:
  `git clone dist/edt-disk-check-<ver>.bundle edt-disk-check-linux`

## 6. Optional: Commit Workflow
- If the user also wants to commit/push, run the `commit-workflow` skill.
