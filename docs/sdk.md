# Graph Service

Scripts, agents and other tools read and edit graphs through the graph service, a gRPC API
(`kastalia.graph.v1.GraphService`, in [`graph.proto`](../proto/kastalia/graph/v1/graph.proto)). The
[Rust](rust.md) and [Python](python.md) SDKs are thin clients of it, and any other language can generate a
client from the proto files. [How Kastalia Works](how-kastalia-works.md#one-program-writes-a-graph) explains who serves it.

## Serving a Graph

- **The app** serves the graph it has open. Switching graphs stops the old service and starts a new one.
  `KASTALIA_NO_SERVICE=1` turns it off.
- **`kastalia serve <graph>`** hosts it without the app, in a process of its own. Flags:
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
belongs to `kastalia-server` (see [Sync and Encryption](sync-and-encryption.md)).

## Principals and Undo

Each call runs for a **principal** from the `x-kastalia-principal` header, `agent:sdk` by default,
such as `agent:notes` or `script:backup`. The principal is the actor in the change log and owns its
own undo history: `Undo` and `Redo` take back only that principal's edits, never the person's or
another agent's. The person's principal, `local`, is refused, so a client cannot undo what the
person did.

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
| Export | `ExportPages` (server stream of a summary, then each file's path and bytes) |
| Changes | `ListChanges(after)`, `WatchChanges(after)` (server stream of change batches) |
| Edits | `CreatePage` (with a nested outline, one edit), `EnsurePage`, `RenamePage` (rewrites references), `DeletePage`, `EnsureJournal`, `AppendOutline`, `InsertOutline` (a nested outline under a page or block, at a position), `InsertBlock`, `SetContent`, `MoveBlock`, `DeleteBlock`, `SetCollapsed`, `SetProperty` (unset value removes), `SetFavorite`, `SetDescription`, `SetTags`, `AttachFile`, `DetachFile` |
| History | `Undo`, `Redo` |

Every `PageInfo`, `Block` and `BlockInfo` carries a `Metadata` message: `identifier`, `label` and `description` (pages only), `tags`, `attributes` and
`created_at_ms`/`updated_at_ms`; see [Metadata](#metadata). `QueryPages` and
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
behind gRPC-Web proxies.

## Metadata

Pages and blocks describe themselves in one shape, so All Pages, queries, the SDKs and MCP sort and filter the
same fields:

| Field | Page | Block |
| --- | --- | --- |
| identity | the UUID | the UUID |
| `identifier` | readable, from the title: `projects/kastalia-v2`, a journal's `2026-12-16` | none |
| `label` | the title | none: the text is the label |
| `description` | the `description` property | none |
| `tags` | the `tags` property's members | the `tags` property's members, then the `#tags` in its text |
| `attributes` | other visible properties | other visible properties |
| `created_at` / `updated_at` | the node row's times; `updated_at` counts the page's blocks | the node row's times |
