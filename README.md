# Syllogos

[![License](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

<img src="https://stokkertechnologies.ch/logo.svg" height="256" alt="Stokker Technologies Mark">

[Website](https://stokkertechnologies.ch) · [Getting Started](#quick-start) · [Tutorials](#gui) · [Examples](#examples) · [Documentation](docs/architecture.md)

**A local-first outliner and knowledge base for your notes, written in Rust.**

Syllogos keeps every page and block in one graph. Write in nested blocks, link
pages with `[[Page]]` or `#tag`, and see every reference to a page under it.
Each edit can be undone, and everything is saved to a single SQLite file.

## Features

- **Outliner**: Create, edit, split, merge, indent, outdent, reorder and collapse blocks.
- **Pages and Journal**: Open or create named pages, and a daily journal page for today.
- **Links and Backlinks**: `[[Page]]`, `#tag` and `#[[Multi Word]]` link pages; each page lists its linked references.
- **Undo and Redo**: Every structural and text edit enters a managed history from [Harmos](https://github.com/stokker-technologies/harmos).
- **Open Property Model**: Pages and blocks are both nodes with typed properties (text, number, checkbox, date, node).
- **Local Storage**: The graph lives in one SQLite database that is updated after every accepted edit.

## Interfaces

### GUI

A GPUI desktop window with a page sidebar, the outline of the open page and its linked references.

#### Examples

| Key | Action |
| --- | --- |
| `Enter` | Split the block at the cursor |
| `Tab` / `Shift+Tab` | Indent / outdent the block |
| `Alt+Shift+Up` / `Alt+Shift+Down` | Move the block among its siblings |
| `Up` / `Down` | Edit the previous / next visible block |
| `Backspace` at the start | Merge the block into the one above |
| `Escape` | Stop editing |
| `Ctrl+Z` / `Ctrl+Shift+Z` or `Ctrl+Y` | Undo / redo |

Click a bullet to collapse or expand its children, and click a link to open its page.
Type a title in the sidebar finder and press `Enter` to open or create that page.

## Quick Start

Install [mise](https://mise.jdx.dev), then from the repository root:

```sh
mise install
cargo run
```

The graph is stored in `%APPDATA%\Syllogos\graph.db` on Windows and
`$XDG_DATA_HOME/syllogos/graph.db` elsewhere. Pass a path to use another file:

```sh
cargo run -- ./scratch.db
```

The `SYLLOGOS_DB` environment variable selects the file as well.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup and contribution routes.

## About

Syllogos is built by Stokker Technologies as an early MVP of a Logseq-style outliner.
It is written from scratch and licensed under Apache-2.0.
