# Contributing

## Development Setup

Install [mise](https://mise.jdx.dev) and run `mise install` in the repository root.
It installs the pinned Rust toolchain, `cargo-nextest` and `cargo-llvm-cov`.
On Windows, building GPUI needs the Visual Studio C++ build tools.

## Development Workflow

Work on a Conventional Commit task branch from `dev`. `mise tasks` lists the entry points:

| Command | Purpose |
| --- | --- |
| `mise run format` | Format Rust sources |
| `mise run lint` | Run Clippy with warnings denied |
| `mise run check` | Check formatting, lints and repository conventions |
| `mise run build` | Build the desktop application |
| `mise run test` | Run unit, integration and headless GUI tests |
| `mise run run` | Run the desktop application |

## Tests and Checks

Unit tests live beside their code. Tests that touch the filesystem live in each
crate's `tests/integration/`. The GUI test in `crates/syllogos-gui/src/outliner.rs`
drives the outliner headlessly through the `test-support` feature of gpui-kit.

## Pull Requests

The repository has no remote yet. Changes are committed locally on `dev`.

## Reporting Issues

Report issues to the maintainers directly until the repository is published.
