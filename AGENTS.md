# Repository Instructions

Syllogos is a Stokker Technologies Rust desktop outliner built on GPUI, Harmos and SQLite.

- Use repository mise tasks and run targeted tasks locally.
- Read `docs/architecture.md` before changing crate ownership or the edit model.
- `syllogos-domain` owns the graph and its edits, `syllogos-storage` owns SQLite,
  `syllogos-runtime` composes Harmos with the store, and `syllogos-gui` owns view state only.
- Every graph change is an `Edit` committed through the workspace, so it enters the undo
  history and reaches SQLite. Do not write to the store or the graph around it.
- Write code from scratch. Do not copy code from GPL projects, including Logseq-like apps and
  Zed's GPL editor crates; gpui and gpui-kit are the permitted UI dependencies.
- Cargo metadata owns Apache-2.0 licensing. `AGENTS.md` is hand-owned; `CLAUDE.md` references it.
- Use Conventional Commits.
