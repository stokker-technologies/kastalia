# Plugins

Status: design. Nothing here is built yet; the [MCP server](mcp.md) and the [SDKs](sdk.md) are
the first callers of the same operations.

## Goals

- Plugins, MCP agents and SDK scripts are all **principals** issuing the same typed operations:
  the graph service's calls, which commit `Edit`s through the workspace. No caller has a private
  path to the store.
- Every change is attributed, reviewable and undoable **per actor**.
- Plugins run sandboxed with declared **permissions** that the person grants **per graph**.
- Plugins install from **configurable sources**, so a marketplace is one source among others and
  self-hosters can run their own. Nothing is tied to one vendor.

## Runtime

Plugins are WebAssembly modules run by the engine through Harmos's `plugin-guest` runtime
(Wasmtime). Harmos already gives what plugins need: grants, fuel and memory limits at the
Wasmtime boundary, operation visibility (private, protected, public), persisted plugin entries and
settings in its plugin manager, and plugin history kept with its definitions.

The engine registers the graph service's calls as Harmos **operations**, each with the protobuf
request and response from `kastalia.graph.v1`. A plugin calls them as host operations; the engine
runs them for the principal `plugin:<id>` and checks its grant first. Because the messages are the
gRPC service's, a plugin's logic can move between WASM, an SDK script and an MCP tool unchanged.

Native (gRPC) plugins in other languages use Harmos's managed or remote placement and the same
operations; WASM is the default because it needs no install step and runs on every platform.

## Manifest

```toml
# plugin.toml
id = "org.example.word-count"
name = "Word Count"
version = "0.2.0"
api = "1"                          # graph operation major version
module = "word_count.wasm"

[permissions]
graph = "read"                     # read | write
files = "read"                     # none | read | write
network = []                       # host names; empty means none

[[contributes.commands]]
id = "word-count.page"
title = "Count Words on Page"      # Title Case, shown in menus and the slash palette
slash = "word-count"               # kebab-case identifier

[[contributes.renderers]]
fence = "chart"                    # renders ```chart blocks to an image or text
```

Contribution points start small: commands (menu, slash palette, keybinding), code-fence
renderers that return SVG, PNG or text (GPUI cannot host web views, so no HTML UI), property
types with validation, and change observers (run after a commit, outside undo, for indexes or
exports). Plugins add settings through Harmos's typed plugin settings, shown in Settings.

## Grants

A grant is `{ principal, graph, scope }`, stored in the graph's settings (`graph.db`) so it
travels with the graph and syncs with it. Scopes are the MCP server's (`read`, `write`) plus
`files` and `network` for plugins. Installing or enabling a plugin for a graph shows its
permissions and asks once; widening them on update asks again. MCP agents and SDK principals get
the same grants, so the person sees every actor that may change a graph in one list, and the
graph service refuses a call outside its caller's grant.

## History and Review

The change log already records each operation's actor, and Harmos keeps undo history per
principal. On top of that:

- **Undo per actor**: a plugin's command, an agent's tool call and a script's edit each undo only
  for that actor; the person's own undo never takes back an agent's work, and the reverse.
- **Changes by actor**: a view listing what each principal changed, grouped by edit, with the
  diff and a revert. Reverting is a new forward edit, so it is itself undoable and syncs.
- **Revert all since**: undo everything one actor did since a point, for a runaway agent.

These are views over the change log, so they work for plugins, MCP and SDKs alike, and later for
collaborators on a server (see [versioning](versioning.md)).

## Sources

A source is a URL serving an index (`index.json`) of plugins: id, versions, download URL,
SHA-256, an Ed25519 signature over the package by the publisher key listed in the index, and for
a marketplace its countersignature over the publisher's. The
app's settings hold a list of sources; the default list is empty until a hosted marketplace
exists, and it can be replaced by an organisation's own. A local folder or a `.kastalia-plugin`
file installs directly, for development. Packages are zip files with the manifest, the module
and assets. Updates check sources on start, never install silently, and keep the previous version
for rollback.

## Decisions

- Plugins run in the desktop app first; server-side plugins may follow with the same grants.
- Packages are signed by their publisher, and a marketplace countersigns what it lists, so the app
  checks both for marketplace installs and the publisher's signature alone for other sources.
- A plugin shows in the graph like an agent (see [MCP](mcp.md#presence-and-agent-activity)): its
  edits flash in its colour and appear in Agent Activity, where they can be undone.

## Events for Integrations

Integrations such as time tracking build on the same operations everyone else sees. Task time log
entries are `value` operations on `logbook/<entry>` keys carrying a `Clock` (start, end, principal),
so a plugin can mirror them to an outside service and write entries back under its own principal;
[tasks](tasks.md#integrations) has the details.

## Open Questions

- Whether change observers may write (as their own principal) or only read.
