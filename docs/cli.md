# Command Line

`kastalia` is one program: it opens the app, and its commands work with graphs without it.

```sh
kastalia                                   # open the app
kastalia notes                             # open the app on a graph
kastalia serve notes                       # serve a graph to scripts and SDKs
kastalia mcp notes                         # serve a graph to an AI agent
kastalia export notes notes.pdf            # export a graph as PDF or Markdown
kastalia export team out.pdf --delete-copy # export a graph from a server, keeping no copy
kastalia import ~/vault notes --create     # import Logseq or Markdown into a graph
kastalia graphs                            # list the graphs the app knows
```

`kastalia --help` and `kastalia <command> --help` list every option.

## Naming a Graph

Wherever a command takes a graph, give its name in the app, its folder, or its `graph.db`. A graph at
that path wins over one with that name, and a folder named like a command is written `./serve`. Left
out, it is the default graph; `import` and `export` always need one.

A graph that does not exist is an error, so a mistyped command never leaves an empty graph behind.
`--create` makes one.

## Graphs on a Server

`export` and `serve` also take the name or id of a graph on a [server](server.md) this device is
signed in to. They use the sign-in the app keeps in the system keychain, so on a machine where the
app is signed in, the same person's commands and scheduled tasks need no setup.

The graph is downloaded still encrypted and opened on this device, with this device's own keys; no
key is ever sent to a server. The copy goes to the Graph Library and into the app's list, as Sync Here
does it. `export --delete-copy` keeps none, for a build machine: it downloads into a temporary folder
and deletes it whether or not the export worked.

A graph that already has a copy here syncs instead: `serve` keeps syncing while it runs, and `export`
catches up first. When a server cannot be reached, `export` says so on standard error and exports the
copy as it is. `--no-sync` reaches no server at all, and `export --server SERVER` picks one server, by
its name or address, when several graphs share a name. The organization's [policy](policy.md) applies
as in the app.

## Commands

- **`serve [GRAPH]`** runs the graph service for a graph the app does not have open, prints its
  address and stops on Ctrl+C. Python scripts start it by themselves. See [SDKs](sdk.md).
- **`mcp [GRAPH]`** speaks the Model Context Protocol on standard input and output, or over HTTP with
  `--http`. The graph must be open in the app or served by `kastalia serve`. See [MCP](mcp.md).
- **`export GRAPH OUTPUT`** writes the whole graph, or the pages `--page` names with the pages filed
  under them, as the app's Export dialog does. It writes one PDF when OUTPUT ends in `.pdf` and
  Markdown otherwise; `--format pdf`, `pdf-a` or `markdown` says so. Several pages as Markdown make
  OUTPUT a folder. Files already there are replaced. A graph the app has open is exported by the
  app. See [Graphs on a Server](#graphs-on-a-server) for one that syncs.
- **`import SOURCE GRAPH`** reads a Logseq DB graph, a folder of Markdown files (a Logseq file graph
  or an Obsidian vault) or one Markdown file. It works out which; `--from logseq`, `markdown` or
  `outline` says so. An outline folder, with text in Kastalia's own markup, always needs
  `--from outline`. Close the graph in the app first.
- **`graphs`** prints one graph a line, its name and its database, and marks the default one.

Results go to standard output, and logs and errors to standard error. The exit code is 0 on success,
1 when a command fails and 2 when its arguments are wrong.

## Where It Is

| Install | Program |
| --- | --- |
| Windows | `bin\kastalia.exe` in the install folder or the portable archive |
| macOS | `Kastalia.app/Contents/MacOS/kastalia`; a link to it works |
| Linux packages | `/usr/bin/kastalia` |
| AppImage | The AppImage itself, such as `./kastalia-0.1.10-linux-x86_64.AppImage mcp notes` |

On Windows the app's own `kastalia.exe` has no console, so `bin\kastalia.exe` is the command line and
starts the app when it opens a graph. The setup puts `bin` on your `PATH` and the MSI on the machine's, and
uninstalling takes it off again. For a portable copy, or an install that updated itself from a version
without it, run `bin\kastalia.exe path add` once; `path remove` undoes it.

`kastalia-serve` and `kastalia-mcp`, the programs from before these commands, still pass their
arguments on to `kastalia serve` and `kastalia mcp`, so agents set up earlier keep working. They will
go away in a later release.

The sync server is a program of its own, `kastalia-server`, shipped as a Docker image. See
[Server](server.md#commands).

## In the Code

`kastalia-cli` owns the command line. The app calls `kastalia_cli::dispatch` before it opens a
window, and either gets the graph to open or exits with the command's code. The crate's own
`kastalia-cli` binary is the same command line without the app; Windows installs it as
`bin\kastalia.exe`, and tests and the Python SDK's tests run it.
