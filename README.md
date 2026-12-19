# Kastalia

[![Release](https://img.shields.io/github/v/release/stokker-technologies/kastalia)](https://github.com/stokker-technologies/kastalia/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/stokker-technologies/kastalia/ci.yml?branch=dev&label=CI)](https://github.com/stokker-technologies/kastalia/actions/workflows/ci.yml)
[![CI / Nightly](https://img.shields.io/github/actions/workflow/status/stokker-technologies/kastalia/nightly.yml?branch=dev&label=CI%20%2F%20Nightly)](https://github.com/stokker-technologies/kastalia/actions/workflows/nightly.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

<img src="https://stokkertechnologies.ch/logo.svg" height="256" alt="Stokker Technologies Mark">

[Website](https://stokkertechnologies.ch) · [Download](#install) · [Getting Started](#quick-start) · [Tutorials](#gui) · [Examples](#examples) · [Documentation](docs/architecture.md)

**A local-first outliner and knowledge base for your notes, written in Rust.**

Kastalia keeps every page and block in one graph. Write in nested blocks with
Typst-style markup, link pages with `[[Page]]` or `#tag`, and see every reference
to a page under it. Each edit can be undone, and everything is saved to a single
SQLite file with a [documented format](docs/storage.md).

The name comes from the Castalian spring at Delphi, where poets went for inspiration, and from
the Castalia of Hesse's *The Glass Bead Game*, whose scholars link every field of knowledge into
one game. The project was called Syllogos until December 2026.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/project-dark.png">
  <img src="docs/images/project-light.png" alt="A project page in Kastalia with properties, a D2 diagram, goals and referenced decisions">
</picture>

## Features

<table>
<tr>
<td width="50%" valign="top">

**Journals**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/journals-dark.png">
  <img src="docs/images/journals-light.png" alt="Today's journal with tasks, inline math, a live block reference and a block embed">
</picture>

</td>
<td width="50%" valign="top">

**Math**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/math-dark.png">
  <img src="docs/images/math-light.png" alt="Display formulas typeset with Typst">
</picture>

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Drawings**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/drawing-dark.png">
  <img src="docs/images/drawing-light.png" alt="A drawing block, a numbered itinerary and tasks with dates">
</picture>

</td>
<td width="50%" valign="top">

**Tasks**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/tasks-dark.png">
  <img src="docs/images/tasks-light.png" alt="Every open task in the graph, with priorities, dates, repeats and a running clock">
</picture>

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Typst Formatting**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/formatting-dark.png">
  <img src="docs/images/formatting-light.png" alt="Inline styles, headings, numbered items, references and an embed">
</picture>

</td>
<td width="50%" valign="top">

**Graph View**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/graph-dark.png">
  <img src="docs/images/graph-light.png" alt="The graph view of pages, journals and tags">
</picture>

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Code**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/telemetry-dark.png">
  <img src="docs/images/telemetry-light.png" alt="A namespaced page with highlighted Rust and a block reference">
</picture>

</td>
<td width="50%" valign="top">

**Tags**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/tag-dark.png">
  <img src="docs/images/tag-light.png" alt="A tag's page listing everything tagged with it">
</picture>

</td>
</tr>
</table>

The screenshots show the [showcase graph](assets/showcase), which `mise run dev` opens, and
`mise run screenshots` takes them again in both themes.

- **Outliner**: Create, edit, split, merge, indent, outdent, reorder and collapse blocks.
- **Pages and Journals**: Named pages, and a continuous scroll of daily journal pages.
- **Typst Markup**: `*strong*`, `_emph_`, `` `raw` ``, `$math$`, `= ` headings, `+ ` numbered items and Typst calls such as `#highlight[…]`, `#text(fill: teal)[…]` and `#link("…")[…]`, rendered in place and shown as source while you edit; other Typst calls are typeset in a sandbox.
- **Diagrams and Code**: ```` ```d2 ```` blocks draw [D2](https://d2lang.com) diagrams in your theme, with a live preview while you edit; other fences show code, highlighted for its language (D2, Rust, Python, JavaScript, TypeScript, Go, SQL and more) in your theme's colours. Fences edit in a code box; both have a Copy button.
- **Drawings**: `/drawing` adds a canvas for handwriting and sketches with a pen, highlighter and eraser in five colours; paste or insert images and move or resize them; Expand opens a full-screen whiteboard, an infinite canvas with pan and zoom; each stroke is one undo step, and drawings copy as images and export to PDF as vectors.
- **Slash Commands**: Type `/` to insert a diagram, code, math, a link, a date or a file from a filtered list of kebab-case commands such as `/d2-diagram` and `/code-block`.
- **Math**: `$a^2$` inline and `$ sum_(i=1)^n i $` display formulas typeset with Typst, offline, shown as source while you edit.
- **PDF Export**: File > Export > Page as PDF… opens a dialog to pick the page and writes it as PDF or PDF/A-2b through Typst, with blocks as paragraphs, D2 diagrams as vector art, the app's fonts and no network; Settings picks a Typst template (a `.typ` file or a folder with images and fonts).
- **Links, Tags and References**: `[[Page]]` links pages and each page lists its linked and unlinked references; `#tag` tags a block or page, and each tag has a page listing everything tagged with it; `((block))` shows another block's text live and `{{embed ((block))}}` embeds it, editable in place.
- **Tasks**: `TODO`, `DOING`, `DONE` and `CANCELED` tasks with priorities, scheduled dates, deadlines, repeats and a time log that runs while a task is Doing; Go > Tasks lists them across the graph.
- **Namespaces and Templates**: `Projects/Parnassus` pages nest under their parent; any block or page can become a `/template` with variables such as `<% today %>`.
- **Navigation**: Favorites, recent pages, all pages, tags, properties and a graph view, with a right sidebar for side-by-side pages.
- **Themes**: a theme pack installed beside the app with its name, logos and light and dark themes that
  follow the system, plus your own TOML or JSON themes.
- **Undo and Redo**: Every structural and text edit enters a managed history from [Harmos](https://github.com/stokker-technologies/harmos).
- **Open Property Model**: Pages and blocks are both nodes with typed properties (text, number, checkbox, date, node).
- **SDKs**: Rust and Python clients that read and edit graphs over a local gRPC service.
- **MCP Server**: `kastalia-mcp` gives AI agents search, reading and editing tools, with their own undo history. The app asks before an agent's first edit, shows agents' cursors and changes in their colour, and lists them in View > Panels > Agent Edits, which also shows how to pair an agent.
- **Updates**: The app checks for new releases on launch and every hour, downloads and verifies them in the background, and installs them on restart or quit (the Windows setup, the macOS app and the AppImage; packages link to the download); Help > Check for Updates… asks at once. The feed is configurable for self-hosted builds ([docs/updates.md](docs/updates.md)).
- **Local Storage**: Each graph is one SQLite database, updated after every accepted edit, with a change log; switch between graphs from the sidebar.

## Interfaces

### GUI

A GPUI desktop window with a menu bar (File, Edit, View, Go, Help; the system menu bar on macOS), a navigation sidebar, a centred page column with its references, and an optional right sidebar.

#### Examples

| Key | Action |
| --- | --- |
| `Enter` | Split the block at the cursor; inside a ```` ``` ```` fence, start a new line |
| `/` | Open the slash commands; type to filter, `Up` / `Down` to pick, `Enter` or `Tab` to insert, `Escape` to close |
| `Tab` / `Shift+Tab` | Indent / outdent the block |
| `Alt+Shift+Up` / `Alt+Shift+Down` | Move the block among its siblings |
| `Ctrl+Shift+A` | Attach files to the block; dropping files on a block attaches them too |
| `Up` / `Down` | Edit the previous / next visible block |
| Click a bullet, or `Alt+.` / `Alt+,` | Zoom into the block / step back out; View > Collapse All Blocks / Expand All Blocks fold the whole page |
| `Ctrl+Up` / `Ctrl+Down` | Fold / unfold the edited or selected blocks |
| `Backspace` at the start | Merge the block into the one above |
| `Escape` | Stop editing |
| `Ctrl+Z` / `Ctrl+Shift+Z` or `Ctrl+Y` | Undo / redo |
| `Alt+1` … `Alt+5` | Go to Journals, Pages, Tags, Properties or Graph View |
| `Ctrl+Alt+B` | Show or hide the right sidebar |
| `Ctrl+,` (`Cmd+,` on macOS) | Settings |
| `Ctrl+Q` (`Cmd+Q` on macOS) | Quit |
| `Ctrl+K` or `Ctrl+P` | Search pages |
| `Ctrl+Shift+P` | Command palette: every menu command with its shortcut, also in Help |
| `Ctrl+F` / `Ctrl+Alt+F` | Find / find and replace in the page, also in Edit; `Enter` / `Shift+Enter` or `F3` / `Shift+F3` step through matches, `Alt+C` / `Alt+W` / `Alt+R` toggle Match Case / Whole Word / Regular Expression, `Ctrl+Alt+Enter` replaces all |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Increase / decrease / reset text size, also in View and Settings |
| `F11` (`Ctrl+Cmd+F` on macOS) | Full screen, also View > Full Screen |
| `Alt+←` / `Alt+→` (or `Ctrl+[` / `Ctrl+]`, mouse back/forward) | Back / forward through the views you opened |
| `Ctrl+/` | Keyboard Shortcuts sheet, also in Help |

Keybindings are editable: the config folder's `keybindings/default.toml` lists the shipped ones, a
mix of Logseq and VS Code conventions, and a binding in `keybindings/user.toml` replaces the same
keys (`""` turns one off). `secondary` means Ctrl on Windows and Linux and Cmd on macOS. Restart
after editing; a binding that cannot be read is named in the status bar. Web addresses written in a
block (`https://…`) are links that open in the browser.

Import a Logseq DB graph from File > Import > Logseq DB Graph, and a Logseq file graph, an Obsidian
vault or any folder of Markdown notes from File > Import > Markdown Folder. File > Export writes pages
as PDF or Markdown, and Graph as Markdown writes the whole graph as a folder Logseq and Obsidian open. File > New Graph, Open Graph and Manage Graphs
add, open and forget graphs; a graph can carry a sync remote, whose password or token is kept in
the system keychain.

Click the arrow beside a bullet to collapse or expand its children, and click a link to
open its page; `Shift`-click opens it in the right sidebar. Type a title in the sidebar
finder and press `Enter` to open or create that page. Add a page property as `key: value`
under its title, and star a page to pin it to Favorites.

#### Themes

The theme button at the bottom of the sidebar, or View > Theme, cycles System, Light, Dark
and your own themes. Put TOML or JSON files in the `themes` folder of the config directory
(`%APPDATA%\Kastalia\themes` on Windows); copy `example.toml.sample` there to start.

The installed look lives in the `theme` folder beside the app (in `Contents/Resources` on macOS and
`/usr/lib/kastalia` on Linux): `theme.toml` names the app, its logos and the light and dark themes,
and `themes/` holds the themes every user of that install gets. Edit it to rebrand an install;
reinstalling or updating restores the shipped files, so keep personal themes in the config folder.

## Install

Each [release](https://github.com/stokker-technologies/kastalia/releases) ships installers for
every desktop platform, plus a portable archive:

| Platform | Installers |
| --- | --- |
| Windows x86_64 | `-setup.exe` (NSIS, per user), `.msi`, portable `.zip` |
| macOS 11+ (Apple Silicon and Intel) | Universal `.dmg`, portable `.tar.gz` |
| Linux x86_64 and arm64 | `.deb`, `.rpm`, `.AppImage`, portable `.tar.gz` |

`SHA256SUMS` lists every file's digest, and each file carries a GitHub build provenance
attestation; see [SECURITY.md](SECURITY.md#verifying-releases) to check a download.

## SDKs

The app serves the graph it has open to scripts and agents over gRPC, and `kastalia-serve <graph>`
does the same without the app (`--create` makes a new graph). Clients for [Rust](sdk/rust) and
[Python](sdk/python), installed from this repository as their READMEs show, read pages, search,
follow backlinks, watch changes and make edits that show in the app at once and undo separately
from yours. They take the graph's folder, which View > Panels > Agent Edits shows under Pair an
Agent:

```python
import kastalia

with kastalia.connect("path/to/graph", principal="agent:notes") as graph:
    page = graph.create_page("Reading List", [kastalia.Outline("Books", ["The Odyssey"])])
```

See [docs/sdk.md](docs/sdk.md).

AI agents use the graph through `kastalia-mcp --graph <folder>`, an MCP server over stdio or
streamable HTTP; see [docs/mcp.md](docs/mcp.md).

## Quick Start

Install [mise](https://mise.jdx.dev). On Linux, building the GPUI window also needs its system
libraries, for example on Debian or Ubuntu:

```sh
sudo apt-get install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev \
  libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev libasound2-dev libssl-dev
```

On Windows it needs the Visual Studio C++ build tools, and on macOS Xcode. Then, from the
repository root:

```sh
mise install
mise run run
```

`mise run dev` runs the app on the [showcase graph](assets/showcase) instead, and rebuilds and
restarts it whenever a source file changes. It keeps its own settings and graphs in
`target/showcase/dev`, so your own graphs are never touched; `mise run dev --reset` rebuilds the
showcase graph from its source. `mise run screenshots` photographs the showcase in the light and
dark themes into `docs/images`, the pictures in this README (`--only journals,math` takes some).

Graphs live in the graph library, `%APPDATA%\Kastalia\graphs` on Windows and
`$XDG_DATA_HOME/kastalia/graphs` elsewhere, one folder per graph with its `graph.db` and
attachments. Pass a database path to open another file without registering it:

```sh
mise run run ./scratch.db
```

The `KASTALIA_DB` environment variable selects the file as well. `mise run package` builds this
platform's installers into `target/package`.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup and contribution routes.

## About

Kastalia is built by [Stokker Technologies](https://stokkertechnologies.ch) as a local-first
outliner in the spirit of Logseq. It is written from scratch and licensed under
[Apache-2.0](LICENSE); see [NOTICE](NOTICE) for trademarks and bundled assets. Report security
issues as described in [SECURITY.md](SECURITY.md), and follow the
[Code of Conduct](CODE_OF_CONDUCT.md) in project spaces.
