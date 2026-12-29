# Contributing

## Development Setup

Install [mise](https://mise.jdx.dev) and run `mise install` in the repository root.
It installs the pinned Rust toolchain, `cargo-nextest` and `cargo-llvm-cov`.
Run it again after pulling, since the pinned tools change. Building GPUI needs the Visual Studio C++
build tools on Windows, Xcode on macOS and its system libraries on Linux, on Debian or Ubuntu:

```sh
sudo apt-get install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev \
  libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev libasound2-dev libssl-dev
```

`mise run dev` runs the app on the [showcase graph](assets/showcase), or the graph last
opened there, with settings of its own, and restarts it when a source file changes; `--reset` rebuilds
the showcase. `mise run run` opens your own.

## Development Workflow

Work on a Conventional Commit task branch from `dev`. `mise tasks` lists the entry points:

| Command | Purpose |
| --- | --- |
| `mise run format` | Format Rust sources |
| `mise run lint` | Run Clippy with warnings denied |
| `mise run check` | Check formatting, lints, dependency licenses and repository conventions |
| `mise run build` | Build the desktop application |
| `mise run test` | Run unit, integration and headless GUI tests |
| `mise run run` | Run the desktop application |
| `mise run dev` | Run it on the showcase graph, or the graph last opened there, rebuilding and restarting when sources change (`--reset` reseeds) |
| `mise run screenshots` | Photograph the showcase graph in light and dark into `docs/screenshots`, as the nightly does |
| `mise run serve <graph>` | Serve a graph to the SDKs without the app |
| `mise run sdk:python:test` | Test the Python SDK against `kastalia serve` |
| `mise run docs:serve` | Preview the documentation site |
| `mise run docs:build` | Build it into `target/docs/site` and check its links; `DOCS_BASE` sets the path it is served under |
| `mise run docs:image` | Pack the built site into a Docker image with Caddy and try it |
| `mise run package` | Build the installers for this platform into `target/package` |

### Agent Skills

The GPUI Kit skills from [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit)
(Apache-2.0) are vendored for coding agents: `.agents/skills/` for Codex and other agents
that read it, and a copy in `.claude/skills/` for Claude Code. They are copies rather than
symlinks so they work on Windows checkouts. `skills-lock.json` records the upstream commit.
The skills track gpui-kit `main`, while Kastalia pins a gpui-kit release in `Cargo.toml`, so
check an API against the pinned version when they differ. Refresh both copies with
`npx skills update -p`, and review the diff before committing.

## Tests and Checks

Unit tests live beside their code. Tests that touch the filesystem live in each
crate's `tests/integration/`. The GUI test in `crates/kastalia-gui/src/outliner.rs`
drives the outliner headlessly through the `test-support` feature of gpui-kit.

## Documentation Site

[sites/docs](sites/docs) builds the pages from `docs/` in place. `sites/docs/src/pages.ts` lists the public
ones in sidebar order; a file it does not name, such as the architecture notes, stays in the repository
only. A page that moves names its old address in `was`, which then redirects. `sites/docs/src/theme.css`
holds the whole look.

`publish-docs.yml` publishes `ghcr.io/stokker-technologies/kastalia-docs`: `nightly` whenever `dev`
changes a page or the site, and the version and `latest` after each release. The image serves plain HTTP on
port 8080, or `PORT`, with its health at `/healthz`, under the path that workflow sets.

## Pull Requests

Fork the repository, branch from `dev`, and open a pull request into `dev`. Use a Conventional
Commit title (`feat:`, `fix:`, `docs:` …), since the release notes are generated from them.
Before you push, run `mise run check` and `mise run test`. Read
[docs/architecture.md](docs/architecture.md) before changing crate ownership or the edit model.

Examples, tests and documentation use made-up names (`example`, `lab`, `margaret`), never a real
company, customer or person.

Code must be written from scratch: do not copy code from GPL projects, including Logseq and Zed's
GPL editor crates. New dependencies must use a license that `tools/config/deny.toml` allows.
By contributing you agree that your contribution is licensed under Apache-2.0.

## Releases

Maintainers release from `dev`; [docs/releasing.md](docs/releasing.md) says how. Contributors have nothing to do.

## Reporting Issues

Open an issue with your platform, the Kastalia version (Help > About) and the steps to reproduce.
Report security problems privately as described in [SECURITY.md](SECURITY.md). Everyone taking
part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
