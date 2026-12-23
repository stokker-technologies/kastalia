# SDKs

Scripts, agents and other tools read and edit graphs through the **graph service**, a gRPC API
(`kastalia.graph.v1.GraphService`, in `proto/kastalia/graph/v1/graph.proto`). The SDKs are thin
clients of it, as in dokime: the Rust crate `kastalia` in `sdk/rust` and the Python package
`kastalia` in `sdk/python`. Neither links the engine, opens SQLite or holds graph state. Any other
language can generate a client from the proto files.

```
 Python SDK ─┐                       ┌─ desktop app (GUI thread owns the Workspace)
 Rust SDK  ──┼─ gRPC, loopback ──▶ GraphServer ──▶ host queue ──┤
 grpcurl   ──┘   bearer token                    └─ kastalia serve (a thread owns the Workspace)
```

## Engine and Service

`kastalia-engine` owns the service. Its `Graph` is the call-level API over a `Workspace`: reads by
page, title, tree, tag, reference and search, and edits that each commit one `Edit` through the
workspace, so they enter the undo history and reach SQLite like the app's own. A `Graph` either
owns a workspace (headless), borrows the app's (`Graph::borrowed`), or wraps a read-only store.

`Server::start` binds a loopback port and serves `GraphServer`. The server never touches the graph
itself: each call becomes a job on a `Host` queue, and whoever owns the workspace runs the jobs.

- **The app** hosts the service for the graph it has open (`kastalia-gui`'s `service` module). Its
  GUI loop runs each job on its own workspace, then redraws, so an SDK edit shows at once. Switching
  graphs stops the old service and starts a new one. `KASTALIA_NO_SERVICE=1` turns it off.
- **`kastalia serve <graph>`** hosts it without the app, on a thread that owns the workspace. Flags:
  `--create`, `--read-only`, `--address`, `--token`, `--no-endpoint-file`. It prints the URL and
  stops on Ctrl+C. With a machine's token in `KASTALIA_TOKEN` it serves a temporary copy of that
  token's graph; see [Machines and CI](cli.md#machines-and-ci).

Only one process writes a graph: opening it for writing takes `graph.db.lock` (an OS file lock,
released when the process ends), and a second writer gets `Locked`. So while the app has a graph
open, a script reaches it through the app's service rather than a second `kastalia serve`.
`--read-only` opens the database read-only beside a writer and refreshes when SQLite's
`data_version` moves; it refuses databases that need a migration.

## Discovery and Authentication

A server writes `graph.db.endpoint` beside the database: TOML with `url`, `token` and `pid`,
readable only by the owner on Unix, and removed when the server stops. `connect(graph)` in either
SDK reads it, so a client needs only the graph folder (or its `graph.db`). Every call carries
`authorization: Bearer <token>`; the token is 256 random bits, fresh per start unless `--token`
or `KASTALIA_SERVE_TOKEN` gives one, and compared in constant time. The server listens on `127.0.0.1` only by default, and
connections use TCP no-delay.

The service is plain HTTP/2 without TLS, because it is local. Reaching a graph on another machine
belongs to `kastalia-server` (see [sync](sync.md) and [server deployment](server-deployment.md)),
which will serve the same API with TLS and OIDC, so the SDKs gain remote graphs by `url` and a token
without changing shape.

## Principals and Undo

Each call runs for a **principal** from the `x-kastalia-principal` header, `agent:sdk` by default,
such as `agent:notes` or `script:backup`. The principal is the actor in the change log and owns its
own undo history: `Undo` and `Redo` take back only that principal's edits, never the person's or
another agent's. The person's principal, `local`, is refused, so a client cannot undo what the
person did. Harmos keeps per-principal history; see [architecture](architecture.md#edits-and-history).

## Calls

| Group | Calls |
| --- | --- |
| Graph | `GetGraph` (id, path, principal, read-only, last change) |
| Pages | `ListPages`, `GetPage` (by title, id or identifier), `QueryPages`, `GetTree`, `ListJournals`, `ListFavorites` |
| Blocks | `GetBlock`, `ListChildren`, `QueryBlocks` |
| Queries | `RunQuery` (a query in Kastalia's [query language](queries.md); columns, rows with each cell as text, `more`) |
| Search and links | `Search` (pages first, then blocks), `ListTags`, `ListTagged`, `ListBacklinks`, `ListUnlinkedReferences`, `ListReferences` |
| Tasks | `ListTasks` (optionally by status), `SetTaskStatus` (starts or stops the caller's time log entry; see [tasks](tasks.md)) |
| Files | `ReadFile` (bytes by hash) |
| Export | `ExportPages` (server stream of a summary, then each file's path and bytes; see [export](architecture.md#export)) |
| Changes | `ListChanges(after)`, `WatchChanges(after)` (server stream of change batches) |
| Edits | `CreatePage` (with a nested outline, one edit), `EnsurePage`, `RenamePage` (rewrites references), `DeletePage`, `EnsureJournal`, `AppendOutline`, `InsertOutline` (a nested outline under a page or block, at a position), `InsertBlock`, `SetContent`, `MoveBlock`, `DeleteBlock`, `SetCollapsed`, `SetProperty` (unset value removes), `SetFavorite`, `SetDescription`, `SetTags`, `AttachFile`, `DetachFile` |
| History | `Undo`, `Redo` |

Every `PageInfo`, `Block` and `BlockInfo` carries a `Metadata` message in the shape Harmos and
dokime use: `identifier`, `label` and `description` (pages only), `tags`, `attributes` and
`created_at_ms`/`updated_at_ms`; see [architecture](architecture.md#metadata). `QueryPages` and
`QueryBlocks` take a `NodeQuery`: tags the node must all carry, attribute conditions (a key, and
optionally a value), created and updated bounds, a `QuerySort` (label, created, updated or an
attribute), `descending` and `limit`. The Rust SDK sends `NodeQuery` as is; the Python SDK takes
keyword arguments (`graph.pages(tags="book", properties={"rating": None}, sort="rating")`).

Text written through `CreatePage`, `AppendOutline`, `InsertOutline`, `InsertBlock` and `SetContent`
follows the app's typing rule for tasks: a leading marker such as `TODO `, or one of the graph's own
statuses in capitals such as `WAITING `, becomes the block's status in the same edit and leaves the
text. An outline block whose properties give a `status` keeps its text as it is.

`RunQuery` takes the same text a query block holds, with an optional `today` for relative dates and
a row `limit` (1000 when 0); a query that does not read fails with `INVALID_ARGUMENT`, naming each
problem's line and column. The Rust SDK's `Client::query(text)` and the Python SDK's
`graph.query(text)` run it (`graph.query("table title, rating from #book sort rating desc")`).

Positions are `first`, `last`, an index, or `before`/`after` a sibling. Property values reuse the
storage format's `kastalia.model.v1.PropertyValue` (text, number, checkbox, date, node, clock). Errors map
to gRPC codes: `NOT_FOUND` for missing graphs, pages, blocks or files; `FAILED_PRECONDITION` for
edits the graph refuses (a cycle, a deleted parent), pages that do not export and a server that keeps
graphs encrypted; `PERMISSION_DENIED` for writes to a read-only
graph and the `local` principal; `INVALID_ARGUMENT`; `UNAVAILABLE` when the graph is locked;
`UNAUTHENTICATED` without the token.

The service streams changes rather than pushing over a bidirectional stream, so it also works
behind gRPC-Web proxies, as [collaboration](collaboration.md) requires of the server.

## Rust SDK

```rust
let mut graph = kastalia::Client::builder().principal("agent:notes").connect_to_graph("graphs/default").await?;
let page = graph.create_page("Reading List", &[Outline::new("Books").child("The Odyssey".into())]).await?;
graph.set_property(&page, "due", Value::date(2026, 12, 24)).await?;
```

Async on tokio and tonic; results are the generated messages, re-exported as `kastalia::proto`.
`examples/tour.rs` and `examples/watch.rs` show a full session; `benches/client` measures loopback
round trips (about 0.2 ms for `GetGraph`, 0.6 ms for a 400-block tree, 0.9 ms for an insert with
its SQLite write in a small cloud container), and `kastalia-engine`'s bench the same calls without the
network.

## Python SDK

```python
with kastalia.connect(principal="agent:notes") as graph:
    page = graph.create_page("Reading List", Outline("Books", "TODO The Odyssey"))
    page.properties["due"] = datetime.date(2026, 12, 24)
    for change in graph.watch():
        print(change.actor, change.action, graph.get(change))
```

`connect` takes a graph's name in the app (read from `graphs.toml`), its folder, or nothing for the
one graph the app has open, and calls `GetGraph` so a missing server fails there. When nothing serves
the graph it runs `kastalia serve` with `KASTALIA_SERVE_STDIN` set, so the server ends with the script
however the script ends, and `Graph.close` ends it sooner. That also reaches graphs that are only on a
[server](cli.md#graphs-on-a-server). The server belongs to the script that started it: a second script
may use it, and loses it when the first one ends. The API is
objects rather than the service's messages, which stay internal:

- `Graph` finds and creates: `page`, `journal`, `get`, `pages`, `blocks`, `tasks`, `search`, `query`,
  `export`, `create_page`, `changes`, `watch`, `undo`.
- `Page` and `Block` read as attributes and edit by assignment and methods, one call and one undo
  step each: `block.status = "doing"`, `page.properties["due"] = date`, `page.append(...)`,
  `block.move(...)`. `properties` is a mutable mapping of Python values.
- `Outline(text, *children)` is a block to write; a plain string is one without children.

A page or block keeps the last message read about it. Its own edits and this client's undo and redo
drop that message, so the next look reads again; children lists are dropped after any edit by the
client. `refresh()` picks up other writers' edits. A page reads its whole outline in one `GetTree`.

Pure Python on `grpcio` and `protobuf`, synchronous, Python 3.11 or later, with the generated
stubs and type hints checked in (`tools/generate.py`, checked by `mise run sdk:python:check`). Its
tests serve a fresh graph. Typed errors (`NotFoundError`, `RefusedError`, `DeniedError` and so on)
wrap the gRPC codes.

### Wheels

`mise run package` also builds a wheel for the platform with the command line inside
(`sdk/python/hatch_build.py`), so `kastalia` lands beside `python` and a CI job needs no app. Every release
carries them. An install from the repository is Python code alone and looks for the command on the `PATH` and
in the installed app.

PyPI gets the same wheels once the repository variable `PYPI_PUBLISH` is `true`. Before that, add a pending
trusted publisher on pypi.org for the project `kastalia`: owner `stokker-technologies`, repository `kastalia`,
workflow `release.yml`, environment `pypi`.

## Departures From Dokime

- The service is hosted by the app's own GUI loop, not a separate daemon, because the workspace is
  single-owner; `kastalia serve` is the daemon for headless use.
- Discovery is a per-graph endpoint file rather than a fixed port, so several graphs can be served
  at once.

## Naming

The crate and package are both `kastalia` and neither is on its registry yet. The product name is not
final, so the names live only in `sdk/rust/Cargo.toml`, `sdk/python/pyproject.toml` and the
`kastalia` Python module folder; renaming touches those and the docs. The proto package
(`kastalia.graph.v1`) is part of the wire format and should be renamed before the first release.

## Next Steps

- Plugins calling the service through Harmos operations ([design](plugins.md)); the MCP server is
  [`kastalia mcp`](mcp.md).
- `kastalia-server` serving the API remotely with TLS, OIDC tokens and graph roles.
- A full-text index for `Search`, which scans every block today (about 30 ms over 20,000 blocks).
- A settings toggle for the app's service.
