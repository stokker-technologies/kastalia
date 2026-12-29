# Connecting an Agent

AI agents work in your open graph through the [Model Context Protocol](https://modelcontextprotocol.io).
They ask before their first edit, and each agent's edits can be undone on their own. The app serves MCP
itself, so there is nothing extra to start.

## Pair It With the App

View > Panels > Agent Edits shows how to pair an agent, with a Copy button on each snippet. Token
for Claude Code (`agent:claude-code`) or Token for Another Agent (`agent:assistant`) makes a token
and shows, once, a `claude mcp add --transport http` command and an `mcpServers` block with
`"type": "http"`, the URL and an `Authorization` header, for Cursor and other agents that take a
URL. Paired Agents lists the agents with tokens, each with Unpair. For Claude Desktop and other
agents that only start commands, the panel also shows an `mcpServers` block that starts
`kastalia mcp`, by the program's full path, for the open graph's folder, so the agent needs nothing on
its `PATH`. The steps stay in the panel until an agent edits, then fold behind Pair Another Agent.

Agents reach the graph the app has open and follow it when you switch graphs. Pairing the same agent again
replaces its token, and Unpair stops it at once.

## Allow Its Edits

The first time an agent writes to a graph open in the app, the app holds the call and asks
"Allow Agent Edits?", naming the agent. Allow runs the held calls and remembers the agent for that
graph (`agents` in the app's `settings.toml`); Don't Allow, or closing the dialog, answers the held
calls with `PERMISSION_DENIED` and refuses the agent's later writes until the app restarts. Reads
never ask. Stop Allowing in the Agent Edits panel forgets an approval.

## Follow What It Does

Agents show in the open graph like collaborators:
each agent gets a name, badge and colour from its id (`agent:claude-code` is "Claude Code",
"CC"). Agents write whole edits rather than keystrokes, so instead of faking typing, the agent's
cursor, a caret and a name tag in its colour, slides onto the block it last changed and stays for
45 seconds, and every block it changes flashes in its colour for 2.4 seconds. View > Panels > Agent Edits
(or the Agent Edits tab of the right sidebar) lists recent changes per agent: a change opens its page, Undo Last
takes back that agent's latest edit, and Stop Allowing revokes its approval.

## Without the App

An agent that only starts commands runs `kastalia mcp`, on the graph `kastalia serve` serves or the app has
open:

```json
{ "mcpServers": { "notes": { "command": "kastalia", "args": ["mcp", "notes"] } } }
```

`--read-only` offers only the reading tools. A graph served by `kastalia serve`, which you start on purpose,
takes every call without asking. [MCP Server](mcp.md) lists the options and tools.
