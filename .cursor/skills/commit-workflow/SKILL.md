---
name: commit-workflow
description: >-
  Prepare the edt-disk-check project for a commit and push: review state, update
  CLI help and docs, refresh memory/plan files, stage the right files, write a
  Conventional Commits message, commit, and push to the current remote branch.
  Use when the user asks to run the "commit workflow", commit and push, or
  prepare this project for a commit.
disable-model-invocation: true
---

# Commit Workflow

Prepare and land a commit for `edt-disk-check`. Do NOT guess about intent; if
anything is ambiguous (branch strategy, whether to push, message convention),
ask first.

```
Progress:
- [ ] 1. Review state
- [ ] 2. CLI help
- [ ] 3. .gitignore
- [ ] 4. Memory/plan files
- [ ] 5. SPEC.md
- [ ] 6. README
- [ ] 7. Format
- [ ] 8. Stage
- [ ] 9. Commit
- [ ] 10. Push
```

## 1. Review state
- Run `git status` and `git diff --stat`. Understand what changed and why.

## 2. CLI help
- If an executable script changed (`install.sh`, `packaging/*.sh`, `build.sh`),
  verify its `--help`/`--version` text and header comments still match its
  behavior; update them. `build.sh --version` must match `Cargo.toml`.
- The GUI binary has no CLI flags; nothing to update there.

## 3. .gitignore
- Ensure build outputs stay untracked: `/target` and `/dist` must be ignored.
  Update `.gitignore` before staging if it is missing entries.

## 4. Memory/plan files
- Update `PLAN.md`, `DESIGN.md`, and `TODO.md` to reflect what was done this
  session, key decisions, known issues, and next steps.

## 5. SPEC.md
- Create or update `SPEC.md`, the application specification (behavioral contract:
  requirements, safety invariants, functional behavior, UI, data model, exact
  tool commands, testing, limitations). It must stay sufficient for another
  engineer/model to continue the work from `SPEC.md` + the source tree. Keep it
  in sync whenever behavior changes this session.

## 6. README
- Update `README.md` for any new features, setup steps, usage, dependencies, or
  structure changes.

## 7. Format
- Run `cargo fmt` to normalize formatting before staging, so the committed code
  is already rustfmt-clean and the build-and-install workflow's `cargo fmt
  --check` gate passes without a follow-up fixup commit.
- Confirm it is clean with `cargo fmt --check` (should report no diffs).

## 8. Stage
- `git add` the source, configs, docs, scripts, packaging, and `.cursor/`
  workflow files. Never stage `target/`, `dist/`, secrets, or `.env`.

## 9. Commit
- Use Conventional Commits: an imperative subject `<type>[scope]: summary`
  (<=72 chars), a blank line, then a body explaining what and why. Types:
  feat, fix, chore, docs, refactor, test, build.
- Reference GitLab issues as `#<number>` when applicable.
- Pass the message via a heredoc.

**Example:**
```
feat(installer): add .deb and universal install.sh

Ship a prebuilt binary via an apt-resolvable .deb and a distro-agnostic
install.sh; both pull in the native tool dependencies.
```

## 10. Push
- Push to the current upstream branch: `git push`. If no upstream is set,
  `git push --set-upstream origin <current-branch>`.
- Do not force-push. Report the resulting commit hash and remote branch.
