# MCP Server

`kastalia-mcp` gives AI agents a graph through the [Model Context Protocol](https://modelcontextprotocol.io).
It is a client of the [graph service](sdk.md), like the SDKs, so it reaches the graph the app has
open, or one `kastalia-serve` serves, and never opens SQLite itself.

```
 agent (Claude, an IDE, ...) ──MCP──▶ kastalia-mcp ──gRPC──▶ graph service ──▶ workspace
            stdio or streamable HTTP      principal agent:mcp     app or kastalia-serve
```

## Running It

The installers ship `kastalia-mcp` and `kastalia-serve` beside the app: in the app bundle on macOS,
the install folder on Windows, and `/usr/bin` in the Linux packages; the portable archives carry
them at the top level.

```sh
kastalia-mcp --graph ~/.local/share/kastalia/graphs/default            # stdio
kastalia-mcp --graph <folder> --http 127.0.0.1:8765                     # streamable HTTP at /mcp
kastalia-mcp --url http://127.0.0.1:50211 --token <token> --read-only   # a service elsewhere
```

A client configuration for stdio is the command and its arguments, for example in a
`.mcp.json` or the agent's settings:

```json
{ "mcpServers": { "notes": { "command": "kastalia-mcp", "args": ["--graph", "/path/to/graph"] } } }
```

### Pairing From the App

View > Panels > Agent Edits shows how to pair an agent with the open graph, with a Copy button on
each snippet: a `claude mcp add` command for Claude Code and an `mcpServers` block for Claude
Desktop, Cursor and most other agents. Both name the graph's folder and the `kastalia-mcp` installed
beside the app, so the agent needs nothing on its `PATH`. The steps stay in the panel until an
agent edits, then fold behind Pair Another Agent.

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

### Asking the Person

The first time an agent writes to a graph open in the app, the app holds the call and asks
"Allow Agent Edits?", naming the agent. Allow runs the held calls and remembers the agent for that
graph (`agents` in the app's `settings.toml`); Don't Allow, or closing the dialog, answers the held
calls with `PERMISSION_DENIED` and refuses the agent's later writes until the app restarts. Reads
never ask. Stop Allowing in the Agent Edits panel forgets an approval. The engine marks each call as a read
or a write (`Access`), and the graph's owner decides (`Job::run` or `Job::decline`), so
`kastalia-serve`, which the person starts on purpose, runs every call.

### Presence and Agent Edits

Agents show in the open graph like collaborators (see [collaboration](collaboration.md#presence)):
each principal gets a name, badge and colour from its id (`agent:claude-code` is "Claude Code",
"CC"). Agents write whole edits rather than keystrokes, so instead of faking typing, the agent's
cursor, a caret and a name tag in its colour, slides onto the block it last changed and stays for
45 seconds, and every block it changes flashes in its colour for 2.4 seconds. View > Panels > Agent Edits
(or the Agent Edits tab of the right sidebar) lists recent changes per agent: a change opens its page, Undo Last
takes back that agent's latest edit, and Stop Allowing revokes its approval. The app learns all
this from the change log after each agent call it runs, so the person's own edits pay nothing.

### Scopes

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
| `list_pages` | read | Pages with their metadata, filtered by title prefix, tags, properties and created or updated times, sorted by title, a time or a property |
| `get_page` | read | A page's metadata and block tree, by title, id or identifier |
| `get_block` | read | One block with its page, parent and position |
| `list_journals` | read | The most recent journal days |
| `get_journal` | read | A day's journal tree, today unless a date is given |
| `get_backlinks` | read | Blocks that link to a page, grouped by page, and optionally unlinked mentions |
| `list_tags` | read | Tags, from block text and page or block tags, with how many pages and blocks carry each |
| `get_tagged` | read | Pages and blocks carrying a tag |
| `list_tasks` | read | Tasks with status, priority, dates and logged time; open ones unless statuses are given |
| `create_page` | write | A page with a nested outline, as one undoable edit |
| `append_blocks` | write | A nested outline at the end of a page, or of today's journal |
| `insert_block` | write | One block under a parent at a position |
| `update_block` | write | A block's text and its collapsed state |
| `move_block` | write | A block under a new parent at a position |
| `delete_block` | write | A block and its children |
| `set_property` | write | Set or remove a typed property on a page or block |
| `set_description` | write | Set or remove a page's description |
| `set_tags` | write | Replace a page's or block's own tags; a block's inline `#tags` stay in its text |
| `set_task_status` | write | Move a block to a task status; Doing starts the agent's clock, leaving it stops it |
| `undo` / `redo` | write | The agent's own last edit |

Pages and blocks carry their [metadata](architecture.md#metadata) flattened into the view:
`identifier` (pages), `description` (pages), `tags`, `properties` (the other attributes),
`created_at` and `updated_at` as RFC 3339 UTC. `list_pages` takes `tags`, `properties` (key to
value, or to `null` to require the key), `created_after`/`created_before`/`updated_after`/
`updated_before` (`YYYY-MM-DD` or RFC 3339), `sort` (`title`, `created_at`, `updated_at` or a
property key) and `descending`.

Tool names are snake_case, the MCP convention (decided 2026-12-13); slash commands stay kebab-case.
Positions are `first`, `last`, an index, or `before`/`after` a sibling id. Property values are
JSON: strings, numbers, booleans, `{"date": "2026-12-24"}`, `{"node": "<id>"}` and, for time log
entries, `{"clock": {"start": <ms>, "end": <ms or null>, "principal": "..."}}`. Results are
structured JSON (block trees keep their ids, so an agent can edit what it read); errors from the
service come back as tool errors with its message, such as a refused cycle.

Write tools carry MCP annotations (`destructiveHint` on delete, `idempotentHint` on property and
content updates) so clients can ask the person before running them.

## Resources

Each page is a resource, `kastalia://page/{id}`, listed with its title, and readable as a Markdown
outline with its properties. `kastalia://journal/today` is today's journal. Resources are read-only
views; edits go through tools.

## Performance

`benches/mcp` measures a tool call end to end through an in-memory MCP transport and the loopback
gRPC service: about 0.7 ms for `search`, 1.1 ms for `insert_block` with its SQLite write and 2.7 ms
for `get_page` on a 400-block page (in a small cloud container), against 0.3 to 0.9 ms for the same
gRPC calls alone; the rest is JSON. Tool handlers make one service call each, except that a page
named by title is looked up first, and `get_journal` and `append_blocks` first find the day.

## Next Steps

- Grants in graph settings enforced by the service, so approvals travel with the graph.
- Reverting all of one agent's edits since a point, and diffs in Agent Edits.
- Several graphs per server, one tool argument choosing among the granted graphs.
- Remote graphs through `kastalia-server` with OAuth for streamable HTTP.
- Prompts (daily review, summarize page) once the tools settle.
