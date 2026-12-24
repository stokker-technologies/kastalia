# Command Line

`kastalia` is one program: it opens the app, and its commands work with graphs without it.

```sh
kastalia                                   # open the app
kastalia notes                             # open the app on a graph
kastalia serve notes                       # serve a graph to scripts and SDKs
kastalia mcp notes                         # serve a graph to an AI agent
kastalia export notes notes.pdf            # export a graph as PDF or Markdown
kastalia export notes site --format website # export the public pages as a website
kastalia export team out.pdf --delete-copy # export a graph from a server, keeping no copy
kastalia auth login                        # log a machine without the app in to a server
kastalia share reports --machine nightly   # make a token for a CI job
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
logged in to. They use the login the app keeps in the system keychain, so on a machine where the
app is logged in, the same person's commands and scheduled tasks need no setup.

A machine without the app's window logs in with [`kastalia auth login`](#logging-in).

The graph is downloaded still encrypted and opened on this device, with this device's own keys; no
key is ever sent to a server. The copy goes to the Graph Library and into the app's list, as Sync Here
does it. `export --delete-copy` keeps none, for a build machine: it downloads into a temporary folder
and deletes it whether or not the export worked.

A graph that already has a copy here syncs instead: `serve` keeps syncing while it runs, and `export`
catches up first. When a server cannot be reached, `export` says so on standard error and exports the
copy as it is. `--no-sync` reaches no server at all, and `export --server SERVER` picks one server, by
its name or address, when several graphs share a name. The organization's [policy](policy.md) applies
as in the app.

## Logging In

`kastalia auth` works like `gh auth` and `glab auth`. It shares its logins with the app, so it is only
needed on a machine without the app's window.

- **`auth login --hostname SERVER`** prints a one-time code. Type it in the app on a device that is logged
  in, under Settings > Server > Add a Device; that device hands over the account's key, sealed for the
  new one. The machine is then one of your devices and is listed and signed out there like the others.
  `--name` says what it is called there. Without `--hostname` it asks for the server. A login this
  machine had there before ends, so restart the app if it is open.
- **`auth login --phrase`** asks for the account's Recovery Phrase instead, when no other device is at
  hand.
- **`auth login --new`** makes an account: it asks for a setup code or an invite and for your name, and
  prints the Recovery Phrase once. Write it down.
- **On a server with a login service**, `auth login` opens the browser first. Someone new gets an account and
  the Recovery Phrase, printed once; everyone else goes on with the one-time code. `--no-browser` prints the
  address instead: open it on any machine, then paste the address the browser ends up at.
- **`auth status`** checks every login with its server, says where it is kept and what the plan there allows.
  It exits with 1 when one needs attention.
- **`auth logout`** signs this device out, on the server too when it can be reached, and forgets the
  account's keys. Graphs already here stay. With several logins, `--hostname` and `--user` choose one.

Where nobody types, the answers are read from standard input, one a line.

Logins and keys go to the system keychain. A machine without one, as most Linux servers, keeps them in
`secrets.toml` in the settings folder, which `login` says before it shows the code. `--insecure-storage`
chooses that file even where there is a keychain. Logging in again without it moves the login back and
deletes the file once it is empty. Whoever can read the file can open every graph of the account, so
treat it like an SSH key. Only a finished `auth login` makes it: until then the app on such a machine
keeps secrets for the session only.

## Machines and CI

A script or CI job has nobody logged in, so it gets a **token** for one graph:

```sh
kastalia share "Test Reports" --machine "Nightly Tests" --role editor --days 90
```

Only the graph's owner can make one. The token goes to standard output once and is kept nowhere: store
it as a secret, and pass it to the job as `KASTALIA_TOKEN`. `serve` and `export` then open the graph the
token is for, and the Python SDK's `kastalia.connect()` does the same.

- **It is an entry on the graph's member list.** The Share dialog lists the machine with its role, when
  it last ran and when it ends. `kastalia unshare "Test Reports" "Nightly Tests"` or Remove ends it at
  once, and the graph gets a new key.
- **Every run logs in by itself.** The login ends with the run, or a day after its last call. The copy it
  works on is in a temporary folder and deleted at the end; the app's own graphs and logins on that
  machine are not touched.
- **`serve` sends everything before it ends**, and fails when a change did not reach the server.
- **It ends by itself**, after 90 days or `--days`, at most 365.

Whoever has the token can read the whole graph, so give CI a graph of its own. `--no-sync`, `--create` or a
path that exists leave the token unused.

Without `--machine`, `kastalia share GRAPH` prints a share link for one person, valid for 7 days.

## Commands

- **`serve [GRAPH]`** runs the graph service for a graph the app does not have open, prints its
  address and stops on Ctrl+C. Python scripts start it by themselves. See [SDKs](sdk.md).
- **`mcp [GRAPH]`** speaks the Model Context Protocol on standard input and output, or over HTTP with
  `--http`. The graph must be open in the app or served by `kastalia serve`. See [MCP](mcp.md).
- **`export GRAPH OUTPUT`** writes the whole graph, or the pages `--page` names with the pages filed
  under them, as the app's Export dialog does. It writes one PDF when OUTPUT ends in `.pdf` and
  Markdown otherwise; `--format pdf`, `pdf-a`, `markdown` or `website` says so. Several pages as
  Markdown make OUTPUT a folder. Files already there are replaced. A graph the app has open is exported
  by the app. See [Graphs on a Server](#graphs-on-a-server) for one that syncs.

  `--format website` makes OUTPUT a folder of HTML files for any web host, called `--title` or else
  after the graph. It holds only [public pages](usage.md#websites), and exporting to it again deletes
  the files of the last website that are no longer part of it.
- **`auth login`**, **`auth logout`** and **`auth status`** log this device in to servers and out of
  them. See [Logging In](#logging-in).
- **`share GRAPH`** and **`unshare GRAPH NAME`** decide who may open a graph on a server. See
  [Machines and CI](#machines-and-ci).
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
