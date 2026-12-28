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
only. `sites/docs/src/theme.css` holds the whole look.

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

Nobody tags by hand. Every green validation of `dev` runs **Release**, which opens or refreshes a
`release/v<version>` pull request into `dev` with the version bump and `CHANGELOG.md`, and nothing else. The
next version is git-cliff's patch bump. Merging that pull request is the release: `dev`'s validation of the
merge also builds, tests and packages every platform from that exact commit (`package.yml`), and only when all
of it is green does Release tag the commit, fast-forward `main` to it and publish those packages (`publish.yml`).

When that validation fails, nothing is tagged or published. Re-run its failed jobs, or merge a fix into `dev`:
the next green push opens a pull request for the same version again.

The organization's GitHub App (variable `STKR_BOT_CLIENT_ID`, secret `STKR_BOT_PRIVATE_KEY`) opens the
release and update pull requests, so CI validates them like any other. It also tags the release, moves `main`
and publishes the GitHub release. The app needs Contents, Pull requests and Workflows write, a place on the
list of who may push `main`, and one on the bypass list of the ruleset that protects `v*` tags. Publish stages the GitHub release as a
draft and publishes it once its assets match what the run built, as dokime does.

Publish signs `SHA256SUMS` with [minisign](https://jedisct1.github.io/minisign/) and then checks the published
files against it. `SIGNING_PUBLIC_KEY` in `publish.yml` holds the public key's second line, which the README and
[SECURITY.md](SECURITY.md#verifying-releases) show too. The secret `STKR_SIGNING_KEY` in the `release`
environment holds the secret key's second line, created without a password. That environment has to admit `dev`,
where releases run. With a public key but no secret, nothing is tagged or published; with neither, a release
ships unsigned. CI rehearses with a throwaway key: `mise run release:sign --rehearse` (Linux only). App updates have
[a key of their own](docs/updates.md#release-signing).

The macOS build is signed with the Developer ID certificate and notarized with an App Store Connect team key
once all of these secrets exist: `APPLE_CERTIFICATE` (the `.p12` in base64), `APPLE_CERTIFICATE_PASSWORD`,
`APPLE_SIGNING_IDENTITY`, `APPLE_API_KEY` (the key's id), `APPLE_API_ISSUER` and `APPLE_API_PRIVATE_KEY` (the
`.p8` in base64). It then checks the app and the DMG as a Mac would. With only some of them, or when Apple
refuses the build, packaging fails and nothing is released; with none, the build is unsigned. Windows signs its
programs, and then the installers made from them, once the `AZURE_*` secrets exist.

Each release also gets a **What's New** page: `assets/whats-new/pages/<version>.md`, written as a
Kastalia outline with drawings, diagrams and small pictures or GIFs, which the app shows on the first
start after updating. Add it to `dev` before merging the release pull request, which every refresh writes
anew from `dev`; a release without one falls back to the latest page.
[assets/whats-new/README.md](assets/whats-new/README.md) describes the format.

The nightly photographs the showcase graph and commits the new `docs/screenshots` to the open release pull
request, so the README in the tag shows that release. A manual run of **Screenshots** does it sooner. If it
fails, the pull request keeps the pictures it has. A scene is a few lines in `tools/scripts/showcase.py`; try
one with `mise run screenshots --only <scene>`.

## Reporting Issues

Open an issue with your platform, the Kastalia version (Help > About) and the steps to reproduce.
Report security problems privately as described in [SECURITY.md](SECURITY.md). Everyone taking
part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
