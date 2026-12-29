# MCP Server

The tools, resources and options of Kastalia's [Model Context Protocol](https://modelcontextprotocol.io) server.
[Connecting an Agent](agents.md) shows how to pair one. The server is a client of the
[graph service](sdk.md), like the SDKs, and never opens SQLite itself.

## Endpoints

While the app runs, its server listens on `http://127.0.0.1:47630` (another free port when that one
is taken) and answers streamable HTTP at `/mcp`, with a bearer token for each agent. The token names the
agent's principal, so `agent:claude-code` edits as Claude Code wherever it connects from. The endpoint refuses
requests without a paired agent's token, requests that name a host other than a loopback one (DNS rebinding)
and requests with a browser `Origin`. With no graph open, tools answer that none is.

`kastalia mcp`, for agents that only start commands, is a command of the `kastalia` program; [Command Line](cli.md#where-it-is) says where
each installer puts it.

```sh
kastalia mcp                                                            # the default graph, on stdio
kastalia mcp --open                                                     # whichever graph the app has open
kastalia mcp notes --http 127.0.0.1:8766                                # streamable HTTP at /mcp
kastalia mcp --url http://127.0.0.1:50211 --token <token> --read-only   # a service elsewhere
```

A graph is named as [everywhere on the command line](cli.md#naming-a-graph), and its service found from `graph.db.endpoint` (see [Graph Service](sdk.md#discovery-and-authentication)).
`--open` looks for the served graph at each call instead, so it starts before the app does and follows you when you
switch graphs; while none is open, tools answer that.
`--principal` names the agent (`agent:mcp` by default, such as `agent:claude`), `--read-only`
offers only the reading tools, and `--http-token` makes the HTTP transport require
`Authorization: Bearer <token>`. HTTP listens on loopback, checks the `Host` header against
loopback names (DNS rebinding) and refuses any browser `Origin`, so web pages cannot call it.

## Principals and Scopes

Every agent edit goes through the graph service under the server's principal, so it is one
`Edit` in the workspace: it shows in the app at once, enters the change log under that actor, and
`undo` takes back only that agent's edits, never the person's. The same holds for SDK scripts and,
later, [plugins](plugins.md).

A scope is what a principal may do on one graph:

| Scope | Allows |
| --- | --- |
| `read` | Every reading tool and resource |
| `write` | `read`, plus creating, editing, moving and deleting blocks and pages, properties, favorites, undo and redo of its own edits |

`--read-only` gives `kastalia mcp` the `read` scope. On the app's endpoint the scope belongs to the agent's
token, and the approval for each graph decides its writes. [Plugin grants](plugins.md#grants) are device-local
and independent of agent approval.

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
| `get_block_references` | read | Blocks that quote or embed a block by its id, grouped by page |
| `list_tags` | read | Tags, from block text and page or block tags, with how many pages and blocks carry each |
| `get_tagged` | read | Pages and blocks carrying a tag |
| `list_tasks` | read | Tasks with status, priority, dates and logged time; open ones unless statuses are given |
| `query` | read | Pages and blocks a query in Kastalia's query language selects (the one query blocks hold, see [queries](queries.md)), with a table's column values |
| `export_pages` | read | Pages as a PDF, PDF/A, Markdown or a website of the public pages, in a new temporary folder on the server's computer, and its path. Agents never name a path themselves, so one paired with the app cannot overwrite the person's files |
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

Pages and blocks carry their [metadata](sdk.md#metadata) flattened into the view:
`identifier` (pages), `description` (pages), `tags`, `properties` (the other attributes),
`created_at` and `updated_at` as RFC 3339 UTC. `list_pages` takes `tags`, `properties` (key to
value, or to `null` to require the key), `created_after`/`created_before`/`updated_after`/
`updated_before` (`YYYY-MM-DD` or RFC 3339), `sort` (`title`, `created_at`, `updated_at` or a
property key) and `descending`.

Tool names are snake_case, as is usual for MCP, and each has a title for people.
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
