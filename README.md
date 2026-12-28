<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/organization/logos/transparent-on-dark.svg">
    <img src="assets/organization/logos/transparent-on-light.svg" width="140" alt="">
  </picture>
  <br>
  Kastalia
</h1>

<p align="center">
  <b>Think in blocks. Print like a book.</b><br>
  A native, local-first outliner with Typst math, live diagrams, a whiteboard and AI agents that ask first.
</p>

<p align="center">
  <a href="https://github.com/stokker-technologies/kastalia/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/stokker-technologies/kastalia"></a>
  <a href="https://github.com/stokker-technologies/kastalia/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/stokker-technologies/kastalia/ci.yml?branch=dev&label=CI"></a>
  <a href="LICENSE"><img alt="Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-blue"></a>
</p>

<p align="center">
  <a href="https://github.com/stokker-technologies/kastalia/releases/latest"><b>Download</b></a> ·
  <a href="#python">Python</a> ·
  <a href="#ai-agents">MCP</a> ·
  <a href="docs/usage.md">Using Kastalia</a> ·
  <a href="#coming-from-logseq">Coming from Logseq?</a>
</p>

> [!WARNING]
> **Kastalia is an alpha.** I use it daily, but data loss may occur. Keep a
> [backup of your notes](docs/usage.md#backups).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/project-dark.png">
  <img src="docs/screenshots/project-light.png" alt="A project page with properties, a D2 diagram, goals and decisions">
</picture>

## Outline

Blocks, journals, `[[links]]`, `#tags`, references and embeds you edit in place.

<table>
<tr>
<td width="50%">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/journals-dark.png">
  <img src="docs/screenshots/journals-light.png" alt="A journal day with a task, inline math, a live block reference and an embed">
</picture>
</td>
<td width="50%">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/graph-dark.png">
  <img src="docs/screenshots/graph-light.png" alt="The graph of pages and tags">
</picture>
</td>
</tr>
</table>

## Math

Real [Typst](https://typst.app), typeset as you write.

```typst
$ hat(f)(xi) = integral_(-oo)^(oo) f(t) e^(-2 pi i xi t) dif t $
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/math-dark.png">
  <img src="docs/screenshots/math-light.png" alt="A page of display formulas typeset with Typst">
</picture>

## Diagrams

Type [D2](https://d2lang.com). The drawing follows.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/d2-dark.png">
  <img src="docs/screenshots/d2-light.png" alt="D2 source in a block with its diagram below">
</picture>

## Queries

Ask your notes. The answer stays live, and you edit right in it. [Query language →](docs/queries.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/query-editing-dark.png">
  <img src="docs/screenshots/query-editing-light.png" alt="A three-line query with its table of open tasks below">
</picture>

## Whiteboard

Sketch in any page, then expand it to an infinite canvas.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/whiteboard-dark.png">
  <img src="docs/screenshots/whiteboard-light.png" alt="A hand-drawn mountain sketch on the full-window whiteboard">
</picture>

## Annotate

Draw on any image, or around it. The original file stays as it was.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/annotate-dark.png">
  <img src="docs/screenshots/annotate-light.png" alt="A contour map with an arrow, a circle and the label Swap this panel">
</picture>

## Callouts and Columns

```typst
#warning(title: "Station 4")[Swap the panel before the next storm.]
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/callouts-dark.png">
  <img src="docs/screenshots/callouts-light.png" alt="Two callout panels above a two-column layout">
</picture>

## Read

PDF and EPUB beside your outline. Every highlight becomes a block.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/reader-dark.png">
  <img src="docs/screenshots/reader-light.png" alt="A PDF open beside the outline, with two highlights kept as blocks">
</picture>

## Print

Pages in, typeset PDF out. Archival PDF/A-2b too, with [your own Typst template](docs/pdf-templates.md).

<table>
<tr>
<td width="50%">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/export-dark.png">
  <img src="docs/screenshots/export-light.png" alt="The Export Pages dialog with a project and its three subpages chosen">
</picture>
</td>
<td width="50%">
<img src="docs/screenshots/pdf-page-light.png" alt="The first page of the exported PDF">
</td>
</tr>
</table>

## AI Agents

Claude Code, Cursor or any [MCP](https://modelcontextprotocol.io) client works in your open graph.
You approve its first edit, watch its cursor and undo its changes without touching yours.

```sh
claude mcp add --scope user --transport http kastalia http://127.0.0.1:47630/mcp --header "Authorization: Bearer <token>"
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/agents-dark.png">
  <img src="docs/screenshots/agents-light.png" alt="Claude Code's cursor in the journal, and its edits listed beside it with Undo Last">
</picture>

**View > Panels > Agent Edits** pairs an agent and copies this command with its token.
[All 25 tools →](docs/mcp.md)

## Python

Script the graph you have open. Edits appear in the app as they land.

```python
import kastalia
from kastalia import Outline

with kastalia.connect() as graph:
    page = graph.create_page("Reading List", Outline("Books #book", "The Odyssey", "TODO The Iliad"))
    page.properties["rating"] = 5

    for task in graph.tasks("todo"):
        print(task.text, "on", task.page.title)

    graph.query("table title, deadline where status = todo sort deadline")
    graph.undo()  # takes back this script's last edit, never yours
```

```sh
uv add "kastalia @ git+https://github.com/stokker-technologies/kastalia#subdirectory=sdk/python"
```

No app running? `kastalia serve path/to/graph` serves it headless. [Command line →](docs/cli.md)
[Python SDK →](sdk/python) · [Rust SDK →](sdk/rust)

## Sync

End-to-end encrypted, through a server you own: this device, or one container.

```sh
docker run -d --name kastalia -p 8080:8080 -v kastalia-data:/data ghcr.io/stokker-technologies/kastalia-server
docker logs kastalia  # prints your setup code
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/server-dark.png">
  <img src="docs/screenshots/server-light.png" alt="Settings for the server built into the app">
</picture>

[Run a server →](docs/server.md)

## And

- **Tasks** with priorities, deadlines, repeats and a running clock. [→](docs/tasks.md)
- **Voice**: dictate and translate on your device. [→](docs/voice.md)
- **Anki** cards written in your notes. [→](plugins/anki/README.md)
- **Plugins** in sandboxed WebAssembly. [→](docs/plugins.md)
- **Vim mode**, a command palette and editable keybindings. [→](docs/usage.md#keyboard)
- **One SQLite file** per graph, in a documented format. [→](docs/storage.md)

## Coming from Logseq?

**File > Import > Logseq DB Graph.** Your pages, tasks, references and files come along. Markdown
graphs and Obsidian vaults import too, and Markdown export takes you back out.

| | Kastalia | Logseq DB |
| --- | --- | --- |
| App | Native, GPU-drawn Rust | [Electron](https://github.com/logseq/logseq/blob/master/resources/package.json) |
| Math | Typst | [KaTeX](https://github.com/logseq/logseq/blob/master/package.json) |
| Whiteboard | Built in | [Removed](https://github.com/logseq/docs/blob/master/db-version-changes.md) |
| Page export | PDF, PDF/A-2b, Markdown, website (HTML) | [Text, OPML, HTML, PNG](https://github.com/logseq/docs/blob/master/pages/Export.md) |
| Agents (MCP) | Ask first, visible cursor, own undo; full block trees, properties and tasks | [Shared undo; nested blocks and property edits to do](https://github.com/logseq/docs/blob/master/db-version.md#mcp-server) |
| Encrypted sync | Free, self-hosted | [Paid, or self-hosted](https://github.com/logseq/docs/blob/master/db-version.md#sync) |
| Web and mobile | Not yet | [Yes](https://github.com/logseq/logseq#-database-version) |
| License | Apache-2.0 | AGPL-3.0 |

<sub>Logseq 2.0.4, from its own repository and docs, December 2026.</sub>

## Install

Get the [latest release](https://github.com/stokker-technologies/kastalia/releases/latest). The Windows setup, the macOS app and the AppImage update themselves.

| | |
| --- | --- |
| **Windows** x86_64 | `-setup.exe`, `.msi` or `.zip` |
| **macOS** 11+, Apple Silicon and Intel | `.dmg` or `.tar.gz` |
| **Linux** x86_64 and arm64 | `.AppImage`, `.deb`, `.rpm` or `.tar.gz` |

Apple and Microsoft don't know Kastalia yet, so the first start [needs your OK](docs/getting-started.md#install).
There is no web or mobile version.

From 0.1.13 on, [minisign](https://jedisct1.github.io/minisign/) checks that a download is ours, with `SHA256SUMS` and
`SHA256SUMS.minisig` from the release beside it:

```sh
minisign -Vm SHA256SUMS -P RWRe8Q6mgoOQfRrmgCHjIKyCuz7rWG8PdnPiffl/XED88VzbGDWEo1f0 \
  && sha256sum --check --ignore-missing SHA256SUMS
```

Every file is [attested](SECURITY.md#verifying-releases) too.

## Build

With [mise](https://mise.jdx.dev) and your [platform's build tools](CONTRIBUTING.md#development-setup):

```sh
mise install
mise run dev  # the graph in these screenshots
```

[Contributing](CONTRIBUTING.md) · [Architecture](docs/architecture.md) · [Security](SECURITY.md) · [Code of Conduct](CODE_OF_CONDUCT.md)

<sub>Named after the Castalian spring at Delphi. Built from scratch by [Stokker Technologies](https://stokkertechnologies.ch), [Apache-2.0](LICENSE); see [NOTICE](NOTICE) for trademarks.</sub>
