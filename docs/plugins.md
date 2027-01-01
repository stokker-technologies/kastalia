# Plugins

**Status: in development.** You can write a plugin in Rust, build it and install it in Developer Mode.
It can add commands, settings and badges, read and edit the graph as agents do, and post JSON to
addresses you approve. There are no signed plugins, no catalog and no plugin in the app's downloads yet, and the
interface may still change.

## Anki Bridge

Build the [Anki Bridge](../plugins/anki/README.md) with `mise run plugin:anki`.
Install `plugins/anki-bridge.kastalia-plugin` from Cargo's target directory
(default `target/`) in Developer Mode. Open Anki with AnkiConnect and use
**Send to Anki** on a block, selection or page.
The guest reads the notes its [Typst library](../plugins/anki/anki.typ) leaves in blocks and keeps
per-device links in its own properties. The app itself knows nothing about Anki. Both local and synced IDs require a matching model
and a match on the saved fields or first field. Multi-card positions also
require the source first field to match. Searches exclude subdecks and each
Anki note can be claimed only once per send. Media uploads preserve existing
files. AnkiConnect responses can be up to 4 MiB.

The bridge bases receipt writes on the evaluation revision. On a stale
write it reads the block's notes again and checks that they and the local link
are the same before retrying the write. An edited block gets a **Changed** badge. A
block without notes loses its sync badge. A stale badge update for a
deleted block does not interrupt the rest of the command.

Run `cargo nextest run -p kastalia-plugin-anki` for native tests without
Anki or a Wasm target.

### Test the packaged Anki Bridge

Open Anki with AnkiConnect API 6 or later and no API key. From the repository
root, run the ignored test in PowerShell with the `wasm32-unknown-unknown`
target installed. Skip the build step if you already have the package.

```powershell
mise run plugin:anki
$env:KASTALIA_ANKI_PLUGIN = (Resolve-Path target/plugins/anki-bridge.kastalia-plugin).Path
$env:KASTALIA_ANKI_LIVE = "1"
mise exec -- cargo test --locked -p kastalia-plugins --features runtime --lib real_anki_bridge -- --ignored --nocapture
```

The test installs the package in Developer Mode, approves its digest and
checks that the guest is running. It invokes `send` on a temporary page
with two plain-text blocks. A test evaluator returns no values for those
blocks. The host permits just one read-only `version` request to
`http://127.0.0.1:8765/` and blocks all other requests, including sync.
The live run must print “Sent 0 cards to Anki: 0 new, 0 updated, 0 unchanged.”

Unset `KASTALIA_ANKI_LIVE` to allow the bridge's AnkiConnect unavailable
warning as well. The test still attempts the same request. With
`KASTALIA_ANKI_PLUGIN` unset it prints a skip message and returns.

## Try the Rust guest

Run `cargo test --locked -p kastalia-plugin --all-targets` to check the command
registration, host and guest fingerprints and the [probe](../sdk/plugin-rust/examples/anki_probe.rs).
The test uses a mock. It needs neither Anki nor a network connection.

A guest exports `harmos_register`, calls `kastalia_plugin::register` with its guest id,
version and command handler, and registers a `Dependency::<Request>::new()` for
each host operation it needs. Call `ctx.operation(request).await` for a typed reply.
A helper that accepts `&impl Host<HttpPostJsonRequest>` also works with a test double.
The SDK depends on Harmos and Kastalia's protocol crate. It includes no desktop engine.

With the `wasm32-unknown-unknown` target available, build the core module from the repository root.

```sh
cargo build --locked -p kastalia-plugin --example anki_probe --release --target wasm32-unknown-unknown
```

Pass the bytes of `target/wasm32-unknown-unknown/release/examples/anki_probe.wasm`
to `harmos_packaging::componentize` from the pinned Harmos `tools/packaging` crate
with its `guest` feature enabled. This host-side step validates the component,
inspects registration and stamps the Harmos metadata. Write the returned bytes
as `anki_probe.wasm` beside the [sample manifest](../sdk/plugin-rust/examples/plugin.toml).
The raw Cargo artifact alone lacks the component wrapper and registration section.

## Manifest

Parse `plugin.toml` with `kastalia_plugins::Manifest::parse`. Check the full set
with `Manifest::validate_set` before activation. The explicit mapping keeps each
package and Harmos guest id unique even when replacing punctuation would cause a
collision. A package id has two or more dot-separated lowercase kebab-case segments.
The guest id matches `[a-z][a-z0-9_]*`. Versions use SemVer. API major 1 takes a
single portable lowercase `.wasm` filename. Unknown fields are errors.

```toml
id = "org.example.anki"
guest = "org_example_anki"
name = "Anki Bridge"
version = "1.0.0"
api = 1
module = "anki.wasm"

[permissions]
graph = "read"
attachments = "read"
properties = "own"
typst = "read"

[[permissions.network]]
scheme = "http"
host = "127.0.0.1"
port = 8765
loopback = true
methods = ["POST"]
json = { field = "action", values = [
  "version", "deckNames", "modelNames", "modelFieldNames",
  "findNotes", "notesInfo", "canAddNotesWithErrorDetail", "addNotes",
  "updateNoteFields", "addTags", "storeMediaFile", "sync",
] }

[[contributes.commands]]
id = "send"
title = "Send to Anki"
slash = "send-to-anki"
surfaces = ["slash", "palette", "page"]

[[contributes.badges]]
id = "sync"

[contributes.typst]
title = "Anki Cards"
file = "anki.typ"

[contributes.settings]
schema = 1
fields = [
  { id = "deck", title = "Default Deck", type = "text", default = "Default" },
  { id = "sync", title = "Sync After Sending", type = "flag", default = false },
  { id = "limit", title = "Batch Size", type = "integer", default = 10 },
]
```

Permissions default to none. Graph access is `read` or `write`. Attachment reads,
Typst values and writing a plugin's own values have separate permissions.
Commands need at least one distinct surface and a unique slash name exactly when
they use `slash`. A Typst library is one file of up to 256 KiB in the package, and needs a title. Settings have a positive schema version, unique field ids and
typed defaults. The installer must compare the inspected guest identity, version,
dependencies and settings declarations with the approved manifest.

## Contracts

The [guest service](../proto/kastalia/plugin/v1/plugin.proto) takes
`InvokeCommand` with a command id, surface, focused block, ordered selection,
page and revision. The [host service](../proto/kastalia/host/v1/host.proto)
uses plugin messages and the graph service's own, so a plugin reads and edits the graph with the calls
agents and the SDKs use, run by the same code. It lacks the calls that name files on disk, carry attached
files, read the change log or export. Harmos routes operations by the `plugin.v1` and
`host.v1` package segments. These are unary operations inside the component
boundary. No listener is required.

| Host operation | Result or effect |
| --- | --- |
| Every read of the [graph service](sdk.md), such as `GetPage`, `GetTree`, `RunQuery`, `ListTasks` and `ListBacklinks` | Read with graph read or write permission |
| Every edit of the graph service, such as `CreatePage`, `InsertOutline`, `SetProperty`, `DeleteBlock` and `Undo` | Change the graph with graph write permission |
| `HttpPostJson` | POST JSON to an approved endpoint and return HTTP status and bounded body |
| `ReadAttachment` | Resolve the block and file id together, then return name, media type, bytes and SHA-256 |
| `QueryTypst` | Typeset blocks and return the JSON of each `#metadata(…)` with the requested label, or the block's Typst error |
| `GetOwnProperties` | Return the local device key, revision and this package's entries across devices |
| `SetOwnProperties` | Set or delete local entries atomically at an expected revision |
| `GetSettings` | Return the effective typed settings and schema version |
| `SetBadge` | Set a declared block badge to new, sent, changed, waiting or error, or clear it |
| `ShowMessage` | Show bounded plain text with a severity |

Run `mise run generate` after changing schemas and `mise run generate --check`
to verify the checked-in bindings and descriptors. The protocol crate provides
reflected messages under `plugin-host` and typed Harmos operations under `plugin-sdk`.
The generator writes the host descriptor set to `v1.bin` and the types reachable
from each guest message to `sdk.bin`. This keeps guest registration within the
packaging fuel budget as the catalog grows. Regenerate both files together.

## Grants

**Grants, enablement and source trust stay on this device. Settings sync.**
Key approvals by local graph registration, graph id, package and publisher key.
A copied graph cannot inherit approval from its id. Ask again when permissions
widen, the publisher changes or executable trust changes. Agent approval grants
no plugin access. Disallow guest-to-guest calls in v1.

Each network entry names an exact scheme, host, port and method. V1 serves POST
at `/` only. An entry may add `json = { field = "op", values = ["read"] }` to limit what a body may ask for.
The host must parse the body before sending and reject missing, duplicate, non-string
or unlisted values of the restricted top-level field. Match strings exactly.
Request only the subset needed: the review lists the values, and an approved call can still change
what the other program holds. Leave out calls that wrap others, such as AnkiConnect's `multi`.

Build the URL from the grant. Disable proxies, redirects, cookies, arbitrary
headers and transparent decompression. Prevent DNS resolution from bypassing
loopback restrictions. Bound reads while streaming. Initial budgets are 12 MiB
per request, 4 MiB per response, one second to connect and ten seconds overall.

## Typst libraries

A plugin can bring Typst functions for blocks. `[contributes.typst]` names a file in the package and a title.
While the plugin runs, the slash menu offers **Set Up** with that title, which writes the file to the graph's
[Typst folder](typst.md) unless one is there and imports it in `lib.typ`, then one command for each public function
of the graph's copy. That copy belongs to the graph: it syncs, people edit it, and it stays when the plugin goes.

A function hands data to its plugin with labelled metadata, such as `#metadata((front: body))<card>`, which draws
nothing. The plugin reads it with `QueryTypst` and the label. A function that also calls `spoken` from
`/kastalia.typ` gives Fill Missing Audio the words to speak.

## Graph settings

Use the current installed manifest from `Manager::list` for the Settings form.
On the workspace thread, `Manifest::list_settings(&workspace)` returns one
`Preference` per declaration in order, including its title, type and default
via `field`, its effective `value`, whether an override exists and a diagnostic
for invalid data. Call `set_setting(&mut workspace, id, value)` to save an
explicit choice or `reset_setting(&mut workspace, id)` to follow the default
again. Both are personal edits. Undo and redo use the same version guards as
other choices. A guest cannot write preferences through the host API.

Each schema declares 1–32 fields. Identifiers are at most 128 ASCII bytes.
Text accepts up to 4,094 UTF-8 bytes without NUL or carriage returns. Flags
are booleans and integers are signed 64-bit values. The same checks apply to
defaults, user input and synced data. Keep the schema number for compatible
changes. Incrementing it starts a fresh set of fields and preserves the old
ones for peers and rollback. Absent fields use their defaults. Invalid values
produce a diagnostic without their contents and fall back without a repair edit.

The guest registers matching Harmos `SettingsDeclarations` including names,
titles and typed defaults in manifest order. See the [guest fixture](../crates/kastalia-plugins/examples/guest_fixture.rs).
Kastalia validates the declarations at install and projects effective values
into the guest's private Harmos entry on activation and before each command.
Each `GetSettings` in a command sees the same snapshot. A guest without a
schema receives version zero and an empty list. The entry lives in memory, so
the graph stays authoritative.

Settings are untrusted guest data. They never supply grants, network routing,
component bytes or initialization configuration. Never declare a credential
as a field. For an optional key such as AnkiConnect's, use the host-only
`Manager::set_secret`, `has_secret` and `clear_secret` with the installed
package id. The registry keychain holds one credential per local registration,
graph and plugin installation. Check the returned `Saved` to warn when only
session storage is available. Uninstall attempts deletion and reports cleanup
failures. A fresh install gets a new key. No guest operation exposes the secret.

## Desktop

The app opens one `Manager` for each graph saved on this device, keyed by the
graph database's canonical path, and closes it before the next graph's opens.
In-memory graphs and tests open none.

**Settings › Plugins** holds a per-device Developer Mode switch, off by default.
Unsigned plugins install and run only while it is on. Install accepts a plugin
folder or a `.kastalia-plugin` file. Each plugin row has an on/off switch and a
menu with Review Permissions, Reload, Revoke Permissions and Uninstall.

Turning on a plugin whose release this device has not approved opens
**Allow “Name”?**. It lists every permission, the exact network destination and
the allowed action values, then approves exactly the release digest shown.
Plugins allowed to edit the graph are listed with the agents that are, under
Allowed to Edit in the Agent Edits panel.
Uninstall removes the plugin, its grant and its credential from this device.
Data the plugin stored in the graph stays. A reinstall gets a new device key.

Commands of running plugins appear in the slash menu (`Plugins` group), the
command palette (`Plugins › Name`) and the page menu, each only on its declared
surfaces. Built-in slash names and aliases win collisions. A command receives
the focused block, the selection, the page and the revision read before focus
moves. It does not run if the edited text could not be saved.

A plugin installed by a version of the app whose manifests differ is set aside, with a note above the list to install it again.

Each plugin's settings follow its installed list in Settings. Flags use a
switch, text and integers use a field that saves on Enter or blur, and a reset
restores the manifest default. A copy that cannot edit the project shows them
read-only. Badges show as labelled pills at the end of a block's first line.
Their hover text names the plugin. A new activation replaces them. Messages
appear as notifications and are not shown while the app is locked.

## Runtime and lifecycle

The optional host runs on a dedicated two-worker Tokio executor per open graph.
Each active guest has an isolated Harmos operation catalog so the fixed
`InvokeCommand` name always selects one plugin. No server or WASI is linked
into the component. Harmos admits only declared and approved host calls.
The handler checks the live caller scope against the host-owned activation,
including guest identity and generation. Notices carry that identity and
bounded plain text. Recheck `is_current` before presenting queued notices.

The host limits components to 16 MiB, one memory to 64 MiB, each dispatch to
100 million fuel units and one active command per plugin. Commands have a
30-second deadline, a 1 MiB encoded limit and up to 100 selected blocks.
The host accepts up to 100 blocks per batch and attachments up to 8 MiB.
The 8 MiB attachment and 12 MiB HTTP request limits leave space for framing
within the 16 MiB Harmos guest child call envelope.
A read that would return more than 1 MiB is refused rather than cut short, so
ask for less at a time.
The host resolves the file id on the specified block, reads with a hard byte limit
on a worker, checks length and SHA-256, and rechecks the file row before
returning the bytes. A guest cannot request bytes by content hash.

### Local development API

1. Call `runtime::Manager::open` with the app data directory, stable local
   registration, `workspace.plugin_settings()`, the open graph’s `Host` clone
   and explicit developer mode. Retain the notice receiver.
   Only one manager may own that registration and graph at a time.
   Call `take_diagnostics` after opening to see which enabled packages failed
   startup. They remain installed and inactive. Repair and reload them or
   uninstall them without interrupting other guests.
2. Warn that the developer package is unsigned. Call `install_local` with a
   folder or a flat `.kastalia-plugin` ZIP. The loader reads the root
   `plugin.toml` (up to 256 KiB) and its named component. ZIP entries must be
   regular files with portable ASCII names. The expansion limit is 200 times
   the compressed size per entry. Additional files never reach the cache.
   The host runs isolated registration and compares it to the stamp, manifest,
   command and dependency fingerprints, permissions and settings declarations.
3. Use `list` and `pending_approval` to show the proposed manifest. Pass the
   reviewed SHA-256 digest to `approve`, then `enable` a new installation.
   The digest covers the length-prefixed manifest and exact component bytes.
   Any change, including widened permissions, needs approval. Local grants
   have no publisher key. They cannot authorize a signed package.
4. Use `invoke` with a declared command and surface. `reload` restarts the
   approved snapshot. Call `install_local` again to read changed source.
   A pending update leaves the current version running. Approval starts the
   replacement in isolation before atomically publishing the registry and
   retiring the old activation. For a disabled plugin, approval starts and
   stops the update in isolation before promotion. The previous snapshot
   remains cached. Drain `take_diagnostics` after changes for shutdown and
   cleanup errors. These do not undo a committed change.
5. `disable` retains approval. `revoke` also clears it. `uninstall` removes the
   local record, device key and package directory. `close` stops guests on
   graph switch while preserving enablement for the next open.
   All three deactivation operations cancel and drain live work before
   saving. On `Error::Persistence`, the guest stays inactive in this session.
   Retry the change before reopening the graph because the saved registry
   can still authorize the previous activation.

The local registry lives at `plugins/<graph-scope>/registry.json` beneath app
data. The scope hashes the local registration and graph id together. Each
release has a digest-named directory under `packages/<id>/`. On startup Kastalia
rechecks the snapshot and reconstructs the Harmos entry from the saved bytes.
If an installed manifest fails validation, `list` marks that release as
incompatible and `take_diagnostics` reports its digest and the reason.
An incompatible current release stays disabled and can be uninstalled.
An incompatible pending or previous release leaves the current one running.

### Runtime verification

Run `cargo test --locked -p kastalia-plugins --features runtime` for the headless
tests. The executable test needs the Wasm target and the same componentization
step as the probe. Build the fixture with the runtime feature off.

```sh
cargo build --locked -p kastalia-plugins --example guest_fixture --target wasm32-unknown-unknown --release
```

Componentize `target/wasm32-unknown-unknown/release/examples/guest_fixture.wasm`
as above. Set `KASTALIA_TEST_COMPONENT` to the resulting file and run
`cargo test --locked -p kastalia-plugins --features runtime real_guest_lifecycle -- --ignored`.

### Calling the open graph

Use `Manager::invoke(package, InvokeCommandRequest { ... }).await` with the
command id, surface, current block, selected blocks, page and revision. The
manager returns `InvokeCommandResponse` or a typed error. Await from a task
without borrowing the workspace. One command holds the package slot through
settings projection and settlement.
Dropping the future, closing the queue or revoking the activation cancels pending
work. A blocking read or evaluation already in progress keeps the host busy
until the worker exits. A request already processed by a remote service cannot
be recalled.

The GUI creates a queue for every workspace, even with `KASTALIA_NO_SERVICE`.
It cancels that queue synchronously before replacing the workspace.
Only the listener and agent attachment are optional. Each command first
captures preferences on that queue. Its subsequent calls use the approved
manifest and the package mapped to the authenticated Harmos guest and
generation. Jobs check the workspace instance, graph id, generation, grant,
deadline and cancellation again before execution. Agent approval cannot
authorize a plugin and gRPC rejects principals beginning with `plugin:`.

Harmos requires the `host.v1` executor segment. Register dependencies such as
`Dependency::<kastalia_plugin::graph::GetBlockRequest>::new()` to call
`kastalia.host.v1.GraphService/GetBlock`. These operations reuse the graph
service messages and implementations. General graph access does not include
raw log, path, file or private property operations.

The desktop uses `Manager::open_with_evaluator` to pass a `TypstEvaluator`.
It receives a batch of immutable block snapshots off the GUI thread, calls
`EvaluationContext::check` between stages and bounds worker waits by `deadline`.
Each batch uses one snapshot of the open graph's Typst project and evaluates
the same snippets the outline draws. Whole-block layouts, embeds and
fences bypass inline evaluation. While a reload is pending, incomplete or
failed, every block reports a sync error until a complete project is ready.
The worker and host each budget 4 MiB for values, and cached results count
on every use. An overflow produces a block error.

`QueryTypst` returns one entry per requested block, in request order, with its
values in document order. A missing block or a Typst error fills `error` and
leaves `values` empty. Each value is the JSON Typst's own `query` command writes,
so content keeps its structure: `{"func":"strong","body":…}`. The response includes
the graph snapshot's revision for a guarded bookkeeping edit.

Each notice carries a graph id, package and activation generation. After
`is_current`, key badge updates by graph, package and block. Apply the
declared badge state or clear it. Read the current value with `Manager::badge`. Discard that activation’s badges on stop.
Messages and tooltips are plain text with control characters refused and
limits of 4,096 and 512 UTF-8 bytes respectively. Render them as text.

**Uninstall keeps stored block values.**

## Properties and history

The engine implements `Graph::get_own_properties` and
`Graph::set_own_properties` with the v1 messages. The host supplies the activated
package id and its local device key separately from the request. Both methods
require a graph bound to `plugin:<package-id>`. The guest bridge calls them
after checking the activation and permissions.

Each block can hold one text value per package, device and card. The domain
builds `plugin/<package-id>.<device-key>.<card-key>` and splits the last two
components from the right so dotted package ids match exactly. Package ids use
the manifest's dotted kebab-case grammar. Device keys are 32 lowercase hex
digits from 16 random bytes assigned locally per plugin and graph, independent
of hardware ids. Card keys match `[A-Za-z0-9_-]{1,128}`. A read includes the
local key, workspace revision and all valid entries for that package across
devices. Reads visit each requested block once, in first-requested order.
The host rejects the entire read if the estimated response exceeds 1 MiB,
including space for block ids and protobuf framing. A write requires the
local device key on each change.

Each value holds up to 4,096 UTF-8 bytes, with LF line endings and no NUL or CR.
Anki can keep a note id and the hash of the fields last sent together in one
value. An empty string is a value. An absent value removes the member with a
tombstone. A nonempty write batch must name distinct members on live blocks.
The workspace rejects stale revisions and validates the entire batch before
committing its `SetValue` operations in one edit.

The base key `plugin` and all its members are reserved. Generic setters, outline
creation, imports and paste reject writes to them. Ordinary views, queries,
suggestions, SDK and MCP snapshots, Markdown and document exports omit them.
Duplication and template expansion strip them. Moves, full backups and sync
preserve them. Another graph writer can fabricate metadata, so readers ignore
malformed entries and plugins must treat even well-formed values as untrusted.

Bookkeeping writes retain attribution in the durable change log and leave undo
and redo intact. They do not create presence, flashes or Agent Edits entries.
Plugin content edits appear in Agent Edits with Undo Last available while the
plugin has an undo step. The person has a protected 1,024 steps across undo and redo.
All other principals share another 1,024 steps for their ordinary edits.

### Planned review

For durable review, group accepted originals by actor and device batch. Reconstruct
predecessors in merge order, including removals and structural moves. Preview
compensations for one batch or the actor's consecutive winning writes since a
cursor. Recheck exact versions at commit, skip conflicts and unsafe structural
changes, and explain missing blobs. Revert with a new undoable personal edit.
A graph revert cannot reverse effects sent to Anki.

## Sources and rollout

Start with no sources. Enroll source keys locally and pin publisher keys at
approval. Verify an expiring, sequenced signed index and publisher-signed release
metadata covering the package digest, size, identity, API and version. A marketplace
countersigns releases. Require trusted rotation and reject replay and silent
downgrades. Retain a verified version for explicit rollback.

Verify before unpacking. Cap archives at 32 MiB compressed, 64 MiB expanded and
256 entries. Reject traversal, absolute paths, links, collisions and excessive
compression. Stage and activate atomically. Unsigned development installs require
developer mode, a warning, separate trust, a digest snapshot and explicit reload.

None of this is built yet, and neither are review and guarded revert of a plugin's edits, events after
a change, retries in the background and choices a plugin asks you to make.
