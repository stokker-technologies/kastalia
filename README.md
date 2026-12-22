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

### Everything You Expect From an Outliner

If you have used Logseq, you already know your way around: blocks you nest and fold, a journal for
every day, pages linked by `[[links]]`, `#tags` and block references, tasks, and a graph of it all.

<table>
<tr>
<td width="50%" valign="top">

**Journals**, with tasks, math, a live block reference and an embed

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/journals-dark.png">
  <img src="docs/images/journals-light.png" alt="Today's journal with tasks, inline math, a live block reference and a block embed">
</picture>

</td>
<td width="50%" valign="top">

**Tasks** across the graph, with priorities, dates, repeats and a running clock

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/tasks-dark.png">
  <img src="docs/images/tasks-light.png" alt="Every open task in the graph">
</picture>

</td>
</tr>
</table>
<table>
<tr>
<td width="50%" valign="top">

**Tags**, each with a page listing everything tagged with it

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/tag-dark.png">
  <img src="docs/images/tag-light.png" alt="A tag's page listing everything tagged with it">
</picture>

</td>
<td width="50%" valign="top">

**Graph View** of pages, journals and tags

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/graph-dark.png">
  <img src="docs/images/graph-light.png" alt="The graph view of pages, journals and tags">
</picture>

</td>
</tr>
</table>

- **Outliner**: Create, edit, split, merge, indent, outdent, reorder and collapse blocks.
- **Pages and Journals**: Named pages, and a continuous scroll of daily journal pages.
- **Links, Tags and References**: `[[Page]]` links pages and each page lists its linked and unlinked references; `#tag` tags a block or page, and each tag has a page listing everything tagged with it; `@label` shows another block's text live (hover a bullet to see its label, right-click to copy a reference) and `#embed(<label>)` embeds it, editable in place.
- **Tasks**: `TODO`, `DOING`, `DONE` and `CANCELED` tasks with priorities, scheduled dates, deadlines, repeats and a time log that runs while a task is Doing; Go > Tasks lists them across the graph.
- **Namespaces and Templates**: `Projects/Parnassus` pages nest under their parent; any block or page can become a `/template` with Typst variables such as `#today`.
- **Navigation**: Favorites, recent pages, all pages, tags, properties and a graph view, with a right sidebar for side-by-side pages.
- **Recordings**: Play audio in a file block, seek, adjust speed and volume, and keep listening while browsing other pages. Drag to preview a time and release to seek. Arrow keys on the focused sliders move five seconds or adjust volume by five percentage points. Click the name in the bottom player to return to the block. Click a timestamp to play from that point. Kastalia remembers your speed, volume and listening positions on this device. Turn off Remember Positions in Settings > Appearance > Playback to clear them. Video opens in your system player.
- **Slash Commands**: Type `/` to insert a diagram, code, math, a link, a date or a file from a filtered list of kebab-case commands such as `/d2-diagram` and `/code-block`. Use `/audio` or `/video` to add recordings and `/timestamp` to insert the current time, or `#time()` if no recording is loaded.
- **Undo and Redo**: Every structural and text edit enters a managed history from [Harmos](https://github.com/stokker-technologies/harmos).
- **Themes and Branding**: an organization pack installed beside the app gives it its name, logos,
  app icon, light and dark themes that follow the system, fonts, corner radii and update policy;
  `mise run package --organization <folder>` builds installers branded with another pack. Add your
  own TOML or JSON themes on top.
- **Local Storage**: Each graph is one SQLite database, updated after every accepted edit, with a change log; switch between graphs from the sidebar.
- **Import**: File > Import brings in a Logseq DB graph, a Logseq file graph, an Obsidian vault or any folder of Markdown notes, with tasks, references and attached files; File > Export writes Markdown that Logseq and Obsidian open.

### And What You Have Been Waiting For

**Drawings and a whiteboard.** Sketch by hand in any page with a pen, highlighter and eraser, paste
pictures beside the strokes, and expand a drawing into a full-window whiteboard with pan and zoom.

<table>
<tr>
<td width="50%" valign="top">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/drawing-dark.png">
  <img src="docs/images/drawing-light.png" alt="A drawing block in a page">
</picture>

</td>
<td width="50%" valign="top">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/whiteboard-dark.png">
  <img src="docs/images/whiteboard-light.png" alt="The drawing expanded into the full-window whiteboard">
</picture>

</td>
</tr>
</table>

**D2 diagrams.** Write a [D2](https://d2lang.com) diagram as text in a block and Kastalia draws it in
your theme, with the drawing updating under the source as you type.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/d2-dark.png">
  <img src="docs/images/d2-light.png" alt="A D2 diagram being edited: its source above and the drawing below">
</picture>

**Print-ready PDF.** Export any pages, with their formulas, diagrams and drawings, as PDF or archival
PDF/A-2b, typeset by Typst offline, through a template you can change.

<table>
<tr>
<td width="50%" valign="top">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/export-dark.png">
  <img src="docs/images/export-light.png" alt="The Export Pages dialog with PDF/A-2b chosen">
</picture>

</td>
<td width="50%" valign="top">

<img src="docs/images/pdf-page.png" alt="The first page of the exported PDF">

</td>
</tr>
</table>

**Typst math and formatting.** Formulas and rich text are Typst: display math, headings, numbered
items, highlights, colours and links, drawn in place and shown as source only while you edit.

<table>
<tr>
<td width="50%" valign="top">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/math-dark.png">
  <img src="docs/images/math-light.png" alt="Display formulas typeset with Typst">
</picture>

</td>
<td width="50%" valign="top">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/formatting-dark.png">
  <img src="docs/images/formatting-light.png" alt="Inline styles, headings, numbered items, references and an embed">
</picture>

</td>
</tr>
</table>

**Agents as collaborators.** AI agents edit your graph through MCP like a colleague would: the app
asks before an agent's first edit, shows its cursor and changes in its colour, and lists them per
agent with their own undo.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/agents-dark.png">
  <img src="docs/images/agents-light.png" alt="An agent's edit in the journal with its cursor, and the Agent Edits panel">
</picture>

**Your own sync server.** Sync graphs between your devices and share them with people through a
server you run: the one built into the app, or `kastalia-server` from the Docker image published with every
release. No account with us, and your notes stay on machines you control.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/server-dark.png">
  <img src="docs/images/server-light.png" alt="Settings > Server with the server built into the app">
</picture>

- **Diagrams and Code**: ```` ```d2 ```` blocks draw [D2](https://d2lang.com) diagrams in your theme, with a live preview while you edit; other fences show code, highlighted for its language (D2, Rust, Python, JavaScript, TypeScript, Go, SQL and more) in your theme's colours. Fences edit in a code box; both have a Copy button.
- **Image annotations**: Annotate opens an image full screen to draw on it and around it with the pen, highlighter, shapes and text; the original file stays as it is, and the annotated image copies and exports as PNG, SVG or PDF.
- **Drawings**: `/drawing` adds a canvas for handwriting and sketches with a pen, highlighter, rectangles, ellipses, lines, arrows, text boxes and an eraser in five colours; paste or insert images and move or resize them; Expand opens a full-screen whiteboard, an infinite canvas with pan and zoom; each stroke is one undo step, and drawings copy as images and export to PDF as vectors.
- **Typst Markup**: `*strong*`, `_emph_`, `` `raw` ``, `$math$`, `= ` headings, `+ ` numbered items and Typst calls such as `#highlight[…]`, `#text(fill: teal)[…]` and `#link("…")[…]`, rendered in place and shown as source while you edit; other Typst calls are typeset in a sandbox.
- **Math**: `$a^2$` inline and `$ sum_(i=1)^n i $` display formulas typeset with Typst, offline, shown as source while you edit.
- **PDF Export**: File > Export > Page as PDF… opens a dialog to pick the page and writes it as PDF or PDF/A-2b through Typst, with blocks as paragraphs, D2 diagrams as vector art, the app's fonts and no network; Settings picks a Typst template (a `.typ` file or a folder with images and fonts).
- **Open Property Model**: Pages and blocks are both nodes with typed properties (text, number, checkbox, date, node).
- **SDKs**: Rust and Python clients that read and edit graphs over a local gRPC service.
- **MCP Server**: `kastalia mcp` gives AI agents search, reading and editing tools, with their own undo history. The app asks before an agent's first edit, shows agents' cursors and changes in their colour, and lists them in View > Panels > Agent Edits, which also shows how to pair an agent.
- **Updates**: The app checks for new releases on launch and every hour, downloads and verifies them in the background, and installs them on restart or quit (the Windows setup, the macOS app and the AppImage; packages link to the download); Help > Check for Updates… asks at once. The feed is configurable for self-hosted builds ([docs/updates.md](docs/updates.md)).

The screenshots show the [showcase graph](assets/showcase), which `mise run dev` opens, and
`mise run screenshots` takes them again in both themes.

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
| `Ctrl+Shift+T` | Insert the current recording time at the caret, even when paused |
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

With audio enabled, the `[Editor]` binding `"secondary-shift-t" = "InsertTimestamp"` runs
Edit > Insert Timestamp. It replaces selected text with a call such as `#time(1:40)`.
If the nearest enclosing or preceding recording is different, the call names the loaded
block explicitly. Code, raw text and math get just the time.

Import a Logseq DB graph from File > Import > Logseq DB Graph, and a Logseq file graph, an Obsidian
vault or any folder of Markdown notes from File > Import > Markdown Folder. File > Export writes pages
as PDF or Markdown, and Graph as Markdown writes the whole graph as a folder Logseq and Obsidian open. File > New Graph, Open Graph and Manage Graphs
add, open and forget graphs. Use Publish in Graphs to link a graph to another server.
Each account's token stays in the system keychain.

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

Linux audio output requires ALSA (`libasound2` or `libasound2t64` on Debian and Ubuntu,
`alsa-lib` on Fedora). Only AAC, M4A and MP4 audio need GStreamer at runtime.
Install `gstreamer1.0-plugins-good` and `gstreamer1.0-libav` on Debian or Ubuntu,
or `gstreamer1-plugins-good` and `gstreamer1-plugin-libav` on Fedora.
WAV PCM, MP3, FLAC, Ogg Vorbis and Ogg Opus work without GStreamer.

`SHA256SUMS` lists every file's digest, and each file carries a GitHub build provenance
attestation; see [SECURITY.md](SECURITY.md#verifying-releases) to check a download.

## SDKs

The app serves the graph it has open to scripts and agents over gRPC, and `kastalia serve <graph>`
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

See [docs/sdk.md](docs/sdk.md), and [docs/cli.md](docs/cli.md) for every command.

AI agents use the graph through `kastalia mcp <graph>`, an MCP server over stdio or
streamable HTTP; see [docs/mcp.md](docs/mcp.md).

## Quick Start

Install [mise](https://mise.jdx.dev). On Linux, building the GPUI window also needs its system
libraries, for example on Debian or Ubuntu:

```sh
sudo apt-get install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev \
  libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev libasound2-dev libssl-dev
```

Playing AAC, M4A and MP4 audio on Linux also needs the GStreamer plugins listed under
[Install](#install).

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
