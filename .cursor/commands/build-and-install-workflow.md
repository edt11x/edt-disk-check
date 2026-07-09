# Build and Install Workflow

Run the full build-and-install pipeline for this project by following the
`build-and-install-workflow` skill at
`.cursor/skills/build-and-install-workflow/SKILL.md`.

Execute every step in order (tests + expansion, lint, de-duplication, clean
build, installer + git bundle in `dist/`), fixing issues where feasible, and
report a summary of results plus any follow-up items.
