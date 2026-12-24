# MCP Server

`kastalia mcp` gives AI agents a graph through the [Model Context Protocol](https://modelcontextprotocol.io).
It is a client of the [graph service](sdk.md), like the SDKs, so it reaches the graph the app has
open, or one `kastalia serve` serves, and never opens SQLite itself.

The app serves MCP itself: the server it embeds answers streamable HTTP at `/mcp` on the same
loopback listener as the graph service, so there is one server and nothing extra to start. The
`kastalia mcp` command stays for agents that only start commands, and for graphs `kastalia serve`
serves.

```
 agent ──MCP over HTTP, agent token──▶ app's server /mcp ──▶ graph service ──▶ open workspace
 agent ──MCP over stdio──▶ kastalia mcp ──gRPC, endpoint file──▶ graph service ──▶ workspace
```

## The App's Endpoint

While the app runs, its server listens on `http://127.0.0.1:47630` (another free port when that one
is taken) and answers MCP at `/mcp`. Each agent is paired with a bearer token of its own, made in
View > Panels > Agent Edits > Pair an Agent and kept hashed in the server's `control.db`. The token
names the agent's principal, so `agent:claude-code` edits as Claude Code wherever it connects
from, and each agent has its own MCP sessions: one agent's session id is nothing to another.
Pairing the same agent again replaces its token, and Unpair stops it at once.

Agents reach the graph the app has open and follow it when the person switches graphs; with no
graph open, tools answer that none is. Their calls queue on the app like any SDK call, so the
first write still asks the person (see [Asking the Person](#asking-the-person)). The endpoint
refuses requests without a paired agent's token, requests that name a host other than a loopback
one (DNS rebinding) and requests with a browser `Origin`. The token matters even on loopback: Share
From This Device opens a tunnel to the same server, and calls through it arrive from loopback too.

`kastalia_mcp::AgentRoutes` is the route itself, behind a `Gate` that admits tokens and names the
graph; `kastalia-server` mounts it with `Server::pair_agent`, `unpair_agent`, `paired_agents`,
`offer_to_agents` and `mcp_url`.

## Running It

`kastalia mcp` is a command of the `kastalia` program; [Command Line](cli.md#where-it-is) says where
each installer puts it.

```sh
kastalia mcp                                                            # the default graph, on stdio
kastalia mcp notes --http 127.0.0.1:8766                                # streamable HTTP at /mcp
kastalia mcp --url http://127.0.0.1:50211 --token <token> --read-only   # a service elsewhere
```

A client configuration for stdio is the command and its arguments, for example in a
`.mcp.json` or the agent's settings:

```json
{ "mcpServers": { "notes": { "command": "kastalia", "args": ["mcp", "notes"] } } }
```

### Pairing From the App

View > Panels > Agent Edits shows how to pair an agent, with a Copy button on each snippet. Token
for Claude Code (`agent:claude-code`) or Token for Another Agent (`agent:assistant`) makes a token
and shows, once, a `claude mcp add --transport http` command and an `mcpServers` block with
`"type": "http"`, the URL and an `Authorization` header, for Cursor and other agents that take a
URL. Paired Agents lists the agents with tokens, each with Unpair. For Claude Desktop and other
agents that only start commands, the panel also shows an `mcpServers` block that starts
`kastalia mcp`, by the program's full path, for the open graph's folder, so the agent needs nothing on
its `PATH`. The steps stay in the panel until an agent edits, then fold behind Pair Another Agent.

A graph is named as [everywhere on the command line](cli.md#naming-a-graph), and its service found from `graph.db.endpoint` (see [SDKs](sdk.md#discovery-and-authentication)).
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
`kastalia serve`, which the person starts on purpose, runs every call.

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

`kastalia mcp` sets the scope per process (`--read-only` gives `read`) and serves one graph, so a
scope is per graph by construction. On the app's endpoint the scope belongs to the agent's token
(`Server::pair_agent(principal, read_only)`), and the per-graph approval decides its writes. [Plugin grants](plugins.md#grants) are device-local and independent of agent approval.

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
- Remote graphs through `kastalia-server` with OAuth for streamable HTTP; deployments mount the
  same route today but pair no agents, so it refuses every request.
- A name field for agent tokens beyond Claude Code and Another Agent, and read-only tokens from the
  panel.
- Prompts (daily review, summarize page) once the tools settle.
