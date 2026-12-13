# MCP Server

`syllogos-mcp` gives AI agents a graph through the [Model Context Protocol](https://modelcontextprotocol.io).
It is a client of the [graph service](sdk.md), like the SDKs, so it reaches the graph the app has
open, or one `syllogos-serve` serves, and never opens SQLite itself.

```
 agent (Claude, an IDE, ...) ──MCP──▶ syllogos-mcp ──gRPC──▶ graph service ──▶ workspace
            stdio or streamable HTTP      principal agent:mcp     app or syllogos-serve
```

## Running It

```sh
syllogos-mcp --graph ~/.local/share/syllogos/graphs/default            # stdio
syllogos-mcp --graph <folder> --http 127.0.0.1:8765                     # streamable HTTP at /mcp
syllogos-mcp --url http://127.0.0.1:50211 --token <token> --read-only   # a service elsewhere
```

A client configuration for stdio is the command and its arguments, for example in a
`.mcp.json` or the agent's settings:

```json
{ "mcpServers": { "notes": { "command": "syllogos-mcp", "args": ["--graph", "/path/to/graph"] } } }
```

`--graph` finds the service from `graph.db.endpoint` (see [SDKs](sdk.md#discovery-and-authentication)).
`--principal` names the agent (`agent:mcp` by default, such as `agent:claude`), `--read-only`
offers only the reading tools, and `--http-token` makes the HTTP transport require
`Authorization: Bearer <token>`. HTTP listens on loopback, checks the `Host` header against
loopback names (DNS rebinding) and refuses any browser `Origin`, so web pages cannot call it.

## Principals, Scopes and Review

Every agent edit goes through the graph service under the server's principal, so it is one
`Edit` in the workspace: it shows in the app at once, enters the change log under that actor, and
`undo` takes back only that agent's edits, never the person's. The same holds for SDK scripts and,
later, [plugins](plugins.md): all three are principals issuing the same typed operations.

A scope is what a principal may do on one graph:

| Scope | Allows |
| --- | --- |
| `read` | Every reading tool and resource |
| `write` | `read`, plus creating, editing, moving and deleting blocks and pages, properties, favorites, undo and redo of its own edits |

v0 sets the scope per server (`--read-only` gives `read`) and serves one graph per process, so a
scope is per graph by construction. The graph service will enforce scopes itself once grants live
in the graph's settings (see [plugins](plugins.md#grants)), so a client cannot widen its own.

## Tools

| Tool | Scope | Does |
| --- | --- | --- |
| `search` | read | Pages by title, then blocks by text |
| `list_pages` | read | Page titles and ids, optionally filtered by a title prefix |
| `get_page` | read | A page's properties and block tree, by title or id |
| `get_block` | read | One block with its page, parent and position |
| `list_journals` | read | The most recent journal days |
| `get_journal` | read | A day's journal tree, today unless a date is given |
| `get_backlinks` | read | Blocks that link to a page, grouped by page, and optionally unlinked mentions |
| `list_tags` | read | Tags with their use counts |
| `get_tagged` | read | Blocks carrying a tag |
| `create_page` | write | A page with a nested outline, as one undoable edit |
| `append_blocks` | write | A nested outline at the end of a page, or of today's journal |
| `insert_block` | write | One block under a parent at a position |
| `update_block` | write | A block's text and its collapsed state |
| `move_block` | write | A block under a new parent at a position |
| `delete_block` | write | A block and its children |
| `set_property` | write | Set or remove a typed property on a page or block |
| `undo` / `redo` | write | The agent's own last edit |

Positions are `first`, `last`, an index, or `before`/`after` a sibling id. Property values are
JSON: strings, numbers, booleans, `{"date": "2026-12-24"}` and `{"node": "<id>"}`. Results are
structured JSON (block trees keep their ids, so an agent can edit what it read); errors from the
service come back as tool errors with its message, such as a refused cycle.

Write tools carry MCP annotations (`destructiveHint` on delete, `idempotentHint` on property and
content updates) so clients can ask the person before running them.

## Resources

Each page is a resource, `syllogos://page/{id}`, listed with its title, and readable as a Markdown
outline with its properties. `syllogos://journal/today` is today's journal. Resources are read-only
views; edits go through tools.

## Performance

`benches/mcp` measures a tool call end to end through an in-memory MCP transport and the loopback
gRPC service: about 0.7 ms for `search`, 1.1 ms for `insert_block` with its SQLite write and 2.7 ms
for `get_page` on a 400-block page (in a small cloud container), against 0.3 to 0.9 ms for the same
gRPC calls alone; the rest is JSON. Tool handlers make one service call each, except that a page
named by title is looked up first, and `get_journal` and `append_blocks` first find the day.

## Next Steps

- Grants in graph settings enforced by the service, and an app prompt when a new agent first writes.
- A "Changes by Agent" review view, with reverting all of one actor's edits since a point.
- Several graphs per server, one tool argument choosing among the granted graphs.
- Remote graphs through `syllogos-server` with OAuth for streamable HTTP.
- Prompts (daily review, summarize page) once the tools settle.
