<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/organization/logos/transparent-on-dark.svg">
  <img src="assets/organization/logos/transparent-on-light.svg" height="140" alt="Kastalia">
</picture>

# Kastalia

**Outline like Logseq. Typeset like Typst.**

A native, local-first knowledge base where any block can be a formula, a diagram, a drawing<br>or a live query, and your agents write beside you.

[![Release](https://img.shields.io/github/v/release/stokker-technologies/kastalia)](https://github.com/stokker-technologies/kastalia/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/stokker-technologies/kastalia/ci.yml?branch=dev&label=CI)](https://github.com/stokker-technologies/kastalia/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

[**Download**](https://github.com/stokker-technologies/kastalia/releases/latest) · [Guide](docs/guide.md) · [Python](#script-it-in-python) · [MCP](#invite-your-agents) · [Self-Host](#sync-through-your-own-server) · [vs Logseq](#kastalia-vs-logseq)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/project-dark.png">
  <img src="docs/images/project-light.png" alt="A project page with properties, a D2 diagram, goals and decisions">
</picture>

</div>

## Install

**[Download the latest release](https://github.com/stokker-technologies/kastalia/releases/latest)** for Windows, macOS (Apple Silicon and Intel) or Linux (x86_64 and arm64).

Coming from Logseq or Obsidian? **File > Import** brings your graph or vault, with its tasks, references and files.

## Write

### Journals, Links and Tasks

`[[Pages]]`, `#tags`, block references, embeds, and a clock on every task you are doing.

<table>
<tr>
<td width="50%" valign="top">

**Journals**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/journals-dark.png">
  <img src="docs/images/journals-light.png" alt="Journal with tasks, inline math, a live block reference and an embed">
</picture>

</td>
<td width="50%" valign="top">

**Graph View**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/graph-dark.png">
  <img src="docs/images/graph-light.png" alt="Graph of pages, journals and tags">
</picture>

</td>
</tr>
</table>

### Math

```typst
$ hat(f)(xi) = integral_(-oo)^(oo) f(t) e^(-2 pi i xi t) dif t $
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/math-dark.png">
  <img src="docs/images/math-light.png" alt="Display formulas typeset in place">
</picture>

### Diagrams

[D2](https://d2lang.com) in, drawing out, as you type.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/d2-dark.png">
  <img src="docs/images/d2-light.png" alt="D2 source with its diagram drawn below">
</picture>

### Whiteboards

Sketch in the page, then expand to an infinite canvas.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/whiteboard-dark.png">
  <img src="docs/images/whiteboard-light.png" alt="A sketch on the full-window whiteboard">
</picture>

### Annotated Images

Draw on a picture, or around it. The original stays untouched.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/annotate-dark.png">
  <img src="docs/images/annotate-light.png" alt="An image with an arrow, a shape and a label drawn on it">
</picture>

### Callouts and Columns

```typst
#warning(title: "Station 4")[Swap the panel before the next storm.]
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/callouts-dark.png">
  <img src="docs/images/callouts-light.png" alt="Callout panels and a two-column layout">
</picture>

## Read

### PDF and EPUB

Read beside your outline. Every highlight becomes a block.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/reader-dark.png">
  <img src="docs/images/reader-light.png" alt="A PDF open beside the outline, its highlights kept as notes">
</picture>

## Ask

### Queries

```sql
table title, status, priority, deadline, page
from #project
where status in (todo, doing) and deadline <= today+7d
sort priority desc
```

Results are the real blocks: edit them where they are. [Query language](docs/queries.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/queries-dark.png">
  <img src="docs/images/queries-light.png" alt="Open tasks across the graph as a live, editable table">
</picture>

## Publish

### Print-Ready PDF

Formulas, diagrams and drawings, typeset offline by Typst through [your own template](docs/pdf-templates.md). PDF/A-2b for the archive.

<table>
<tr>
<td width="50%" valign="top">

**Export**

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/export-dark.png">
  <img src="docs/images/export-light.png" alt="The Export Pages dialog">
</picture>

</td>
<td width="50%" valign="top">

**The PDF**

<img src="docs/images/pdf-page.png" alt="First page of the exported PDF">

</td>
</tr>
</table>

## Automate

### Script It in Python

```sh
uv add "kastalia @ git+https://github.com/stokker-technologies/kastalia@dev#subdirectory=sdk/python"
```

```python
import kastalia
from kastalia import Outline

with kastalia.connect("path/to/graph", principal="agent:lab") as graph:
    graph.append_outline(graph.journal(), [
        Outline("Calibration run #lab", [
            "Offset $Delta T = 0.3 degree$",
            Outline("Repeat at 80 % humidity", properties={"status": "todo", "priority": "high"}),
        ]),
    ])

    for row in graph.query("table title, priority, page where status = todo").rows:
        print(*(cell.text for cell in row.cells), sep=" | ")
```

```text
Repeat at 80 % humidity | high | Dec 22nd, 2026
```

Blocks appear in the open app at once, and `graph.undo()` takes back only what your script wrote. [Python](sdk/python) · [Rust](sdk/rust) · [How it works](docs/sdk.md)

### Invite Your Agents

The app is an [MCP](https://modelcontextprotocol.io) server. Pair an agent in **View > Panels > Agent Edits**, then paste:

```sh
claude mcp add --scope user --transport http kastalia http://127.0.0.1:47630/mcp --header "Authorization: Bearer <token>"
```

It asks before an agent's first edit, shows its cursor, and gives each agent its own undo. [24 tools](docs/mcp.md#tools), any MCP client.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/agents-dark.png">
  <img src="docs/images/agents-light.png" alt="Claude Code's edit in the journal, with its cursor and the Agent Edits panel">
</picture>

## Sync Through Your Own Server

```sh
docker run -d --name kastalia -p 8080:8080 -v kastalia-data:/data ghcr.io/stokker-technologies/kastalia-server
docker logs kastalia   # your setup code
```

End-to-end encrypted: the server stores what it cannot read. Or skip Docker and share straight from the app. [Server guide](docs/server.md)

## Own Your Notes

```sh
sqlite3 graph.db "select content from blocks limit 5"
```

One graph, one SQLite file, one [documented schema](docs/storage.md). No account needed.

## Kastalia vs Logseq

| | Kastalia | Logseq 2.0 |
| --- | --- | --- |
| **App** | Native, GPU-rendered Rust | Electron |
| **Markup** | Typst | Markdown |
| **PDF export** | PDF and PDF/A-2b, with templates | No |
| **Diagrams** | D2, built in | Through plugins |
| **Whiteboards** | Built in | [Removed from database graphs](https://github.com/logseq/docs/blob/master/db-version-changes.md) |
| **MCP** | Read and write, per-agent approval and undo | Read and write, [no property edits yet](https://github.com/logseq/docs/blob/master/db-version.md#mcp-server) |
| **Scripting** | Python and Rust SDKs | JavaScript plugin API, CLI |
| **Encrypted sync** | Free, server included | [Paid](https://github.com/logseq/docs/blob/master/db-version.md#sync), or self-hosted |
| **License** | Apache-2.0 | AGPL-3.0 |
| **Mobile and web** | Not yet | Yes |
| **Plugins** | [Early](docs/plugins.md) | Large ecosystem |

<sub>Checked against Logseq 2.0.4 in December 2026. Something out of date? [Open an issue](https://github.com/stokker-technologies/kastalia/issues).</sub>

## Contributing

```sh
mise install
mise run dev
```

That builds Kastalia and opens the notebook in these screenshots. See [CONTRIBUTING.md](CONTRIBUTING.md) and the [architecture](docs/architecture.md).

## License

[Apache-2.0](LICENSE), by [Stokker Technologies](https://stokkertechnologies.ch). Named after the spring at Delphi where poets went to drink, and the scholars' province in Hesse's *The Glass Bead Game*.
