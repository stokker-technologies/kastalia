# Contributing

## Development Setup

Install [mise](https://mise.jdx.dev). On Linux, building the GPUI window also needs its system
libraries, for example on Debian or Ubuntu:

```sh
sudo apt-get install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev \
  libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev libasound2-dev libssl-dev
```

Playing AAC, M4A and MP4 audio on Linux also needs the GStreamer plugins listed in the
[guide](docs/guide.md#installers).

On Windows it needs the Visual Studio C++ build tools, and on macOS Xcode. Then, from the
repository root, run `mise install` first (and again after pulling, since the pinned tools change):

```sh
mise install
mise run run
```

`mise run dev` runs the app on the [showcase graph](assets/showcase) instead, and rebuilds and
restarts it whenever a source file changes. It keeps its own settings and graphs in
`target/showcase/dev`, so your own graphs are never touched; `mise run dev --reset` rebuilds the
showcase graph from its source. `mise run screenshots` photographs the showcase in the light and
dark themes into `docs/images`, the pictures in the README (`--only journals,math` takes some).

Pass a database path to open another file without registering it:

```sh
mise run run ./scratch.db
```

The `KASTALIA_DB` environment variable selects the file as well. `mise run package` builds this
platform's installers into `target/package`.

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
| `mise run dev` | Run it on the showcase graph, rebuilding and restarting when sources change (`--reset` reseeds) |
| `mise run screenshots` | Photograph the showcase graph in light and dark into `docs/images` |
| `mise run serve <graph>` | Serve a graph to the SDKs without the app |
| `mise run sdk:python:test` | Test the Python SDK against `kastalia-serve` |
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

## Pull Requests

Fork the repository, branch from `dev`, and open a pull request into `dev`. Use a Conventional
Commit title (`feat:`, `fix:`, `docs:` …), since the release notes are generated from them.
Before you push, run `mise run check` and `mise run test`. Read
[docs/architecture.md](docs/architecture.md) before changing crate ownership or the edit model.

Code must be written from scratch: do not copy code from GPL projects, including Logseq and Zed's
GPL editor crates. New dependencies must use a license that `tools/config/deny.toml` allows.
By contributing you agree that your contribution is licensed under Apache-2.0.

## Releases

Releases follow the same flow as dokime and harmos, and nobody tags by hand. Every green
validation of `dev` runs **Release**, which opens or refreshes a `release/v<version>` pull request
into `dev` with the version bump and `CHANGELOG.md`. The next version is git-cliff's patch bump
while the project is in early development. Merging that pull request releases it: once `dev`
validates the merge, Release tags it, fast-forwards `main` to the tag, and publishes the installers
through `publish.yml`. A manual run of Publish rebuilds an existing tag.

Release opens the review with a `RELEASE_TOKEN` secret (a fine-grained token with Contents and
Pull requests write) so that CI validates it like any other pull request. Without that secret it falls back to the job
token, which needs Actions allowed to create pull requests (Settings > Actions > General >
Workflow permissions), and GitHub then holds the review's CI until a maintainer approves it. Publish stages the GitHub
release as a draft and publishes it once its assets match what the run built, as dokime does.

Each release also gets a **What's New** page: `assets/whats-new/pages/<version>.md`, written as a
Kastalia outline with drawings, diagrams and small pictures or GIFs, which the app shows on the first
start after updating. Add it to the release pull request, or to `dev` before merging it; a release
without one falls back to the latest page. [assets/whats-new/README.md](assets/whats-new/README.md)
describes the format.

## Reporting Issues

Open an issue with your platform, the Kastalia version (Help > About) and the steps to reproduce.
Report security problems privately as described in [SECURITY.md](SECURITY.md). Everyone taking
part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
