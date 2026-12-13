# Remote Graphs and Collaboration

Status: design. Nothing here is implemented. [sync.md](sync.md) decides the sync model and
[server-deployment.md](server-deployment.md) how the server runs. This document decides what a
remote graph is on a person's machine, how people edit one together in real time, how they share
it by link, and what Syllogos takes from the Dokime sync engine.

## Decision

- **A remote graph is a local graph that also syncs.** It lives in the Graph Library as the same
  self-contained folder as any other graph, with a full replica of the graph in `graph.db`. Every
  read and every edit goes to that replica, so a dropped connection changes nothing except that
  changes wait in the outbox until it comes back.
- **Collaboration is the same log delivered sooner.** A live stream carries operations, Loro text
  updates for concurrent typing in one block, and presence. A local edit never waits on the
  network.
- **Links are capabilities issued by the server.** A link names a graph, a role (viewer or
  editor), an expiry and whether sign-in is required, and can be revoked. For an
  encrypted graph, the key travels in the URL fragment, which never reaches the server.
- **Dokime and Syllogos share primitives, not engines.** Dokime syncs through a plain shared store
  with no server, which suits its sealed, append-only records. Syllogos needs a sequencer for
  live editing and access control. The hybrid logical clock, the field-version merge rule, the
  store transport contract and the resident sync service pattern should move into harmos so that
  both products use one implementation.

## Remote Graphs in the Library

### Layout

A remote graph's folder is the same as a local graph's:

```
<Graph Library>/<graph name>/
  graph.db      the full replica: nodes, properties, files, the change log and sync_state
  files/        blob cache: pinned blobs, and recently viewed ones up to the cache limit
```

The differences are in rows, not in files:

- `sync_state` holds the server URL, the graph id on the server, `last_seq` (the highest sequence
  number applied) and the outbox cursor. A local graph has no row there.
- The change log is the outbox. A change whose `server_seq` is `NULL` has not been acknowledged
  yet. Nothing else marks pending work, so a crash or a forced quit loses nothing.
- The registry entry's `remote` names the server and account. Its `auth` should become `oidc` or
  `token`, because the server never takes a password (server-deployment.md, "Authentication").
  The refresh token stays in the OS keychain as it does today.
- The device id lives in per-installation app state, never in `graph.db` (sync.md, Phase 0, item
  1), so copying a graph folder to another machine cannot make two devices share an identity.
  A copied remote graph notices that its device id is not registered and joins as a new device.

Blob bytes are fetched on demand. A graph, a page or a block can be pinned for offline use, which
prefetches its blobs and exempts them from eviction. Everything else is fetched when a block that
shows it is rendered, and evicted least recently used beyond a per-graph cache size (default 1
GiB). Text, properties and structure are always complete: only attachment bytes can be missing
offline, and the block shows a placeholder that says so.

### Lifecycle

| Action | What happens |
| --- | --- |
| Join a remote graph (from the server's list, or from a link) | Pick a library folder, download the newest snapshot, pull the tail from its sequence number, register the device. The graph opens as soon as the snapshot is applied, while the tail streams in |
| Publish a local graph | Create the graph on the server, upload a snapshot as sequence 0, fill `sync_state`. The graph id stays the same, so links and references inside it keep working |
| Leave or lose access | The replica stays, read-only, with a banner: "You no longer have access to this graph. Keep a local copy?" Keeping it detaches it: `sync_state` is cleared and unsynced changes stay in the copy |
| Server gone or graph deleted on the server | Same as losing access, with a message that says which |
| Detach on purpose | Same as keeping a local copy. The graph id is regenerated, so the copy can never be mistaken for the remote graph if it is published again |

### Offline and Reconnection

Offline is not a mode. The client keeps working against the replica, and the sync engine moves
through states that the window shows in one place, next to the graph name:

| State | Shown as |
| --- | --- |
| Live | Nothing, or collaborators' avatars |
| Catching up | "Syncing" with a count of changes to send and receive |
| Offline | "Offline: 12 changes waiting", with the time of the last sync |
| Needs attention | "Sign in again", "Update Syllogos to sync" or "Access removed", each with its action |

On reconnect the engine pushes the outbox in order, then pulls from `last_seq`, then resumes the
live stream. The rules in sync.md ("Pending local operations") keep this deterministic: a remote
write to a field that a pending local operation also writes is skipped, because the local one will
be sequenced later and win. A device that was away longer than the server's retained log
bootstraps from a snapshot and replays its own outbox on top.

Large outboxes are pushed in batches and the server acknowledges each batch, so a connection that
drops halfway resumes where it stopped. Pushes are idempotent by `op_id`, so a batch that was
applied but not acknowledged is simply acknowledged again.

### Conflict UX

Most concurrent edits merge without anyone noticing: different blocks, different properties,
different tags on one block, and (from Phase 2) different characters in one block. The cases that
lose or move something are shown, never silent:

| Case | What the user sees |
| --- | --- |
| Phase 1 only: two people replaced the same block's text | The losing version is kept. The block shows a small marker, "Also edited by Ana at 14:02", with a diff and "Restore Mine" |
| Someone deleted a block you edited offline | The delete wins, and the edit is kept with it. "Undelete" in the page's history brings the block back with your edit |
| Someone deleted the parent of a block you added or moved offline | The block is reattached at the end of the nearest live ancestor, flagged "Moved Here Because Its Parent Was Deleted" |
| A move that would make a cycle | It is skipped, and the mover sees "This Move Conflicted With Another and Was Undone" |
| Two pages created offline with the same title | Both are kept, and the page list offers "Merge Pages" |

A per-page history panel lists recent changes by actor (person, device or agent) and lets anyone
with edit rights revert one change or everything one actor did in a period, as forward
operations. This doubles as the review surface for agent edits.

## Real-Time Collaboration

### Transport

`Sync.Subscribe(graph, since_seq)` is one server stream per open remote graph. It carries
sequenced operations, acknowledgements and other people's presence. Pushes and presence updates
go up as unary calls on the same HTTP/2 connection, so the protocol also works over gRPC-Web,
for deployments behind edges that break native gRPC
([server-deployment.md](server-deployment.md#deployment-shape)).
A unary push on an open connection costs about the same as a message on a bidirectional stream. Graphs that are in the library but not open keep no stream, and sync by
pulling every few minutes and whenever they are opened.

### Text in One Block

From Phase 2 a block's text is a Loro text document:

- `graph.db` keeps the Loro document's state per block (`text_state BLOB`) next to the plain
  `content` column. `content` stays the source for rendering, search, references and agents,
  and is rewritten from the Loro state after every merge.
- The `text` operation gains a variant that carries a Loro update instead of the whole text.
  Updates from one block's edits are batched every 50 ms while typing, which keeps the operation
  count and the log small.
- The Loro peer id comes from the device id, so two devices never collide.
- Local undo inside a block uses Loro's undo manager, which inverts only this device's changes
  and leaves concurrent remote typing in place. Undo of structural edits stays the forward
  operations of sync.md.
- Old graphs migrate lazily: a block gets a Loro state the first time it is edited after the
  upgrade, seeded from its current text.

### Presence

Presence is short-lived and never logged:

- Who has the graph open, and on which page: avatars in the page header and in the sidebar's page
  list.
- Who is editing which block, with their caret and selection drawn in their colour and labelled
  with their name. Positions are Loro cursors, so they stay anchored while the text changes.
- Presence is sent at most 10 times a second, and dropped by the server after 30 seconds without
  a heartbeat.
- For an encrypted graph, presence payloads are encrypted with the graph key like operations. The
  server sees only that a device is connected.
- Agents (MCP servers, SDK scripts, later plugins) appear the same way, in their own colour and
  name. They send whole edits rather than keystrokes, so their cursor is the block they last
  changed and each change flashes; the app derives this from the change log, so agents send no
  presence messages (see [MCP](mcp.md#presence-and-agent-activity)).

### Latency Targets

Speed is the product, so these are gates in `server:bench` and the client benchmarks, not hopes:

| Path | Target |
| --- | --- |
| Local keystroke to repaint, online or offline | Under one frame (16 ms), never touching the network |
| Push to sequenced and fanned out, inside the server | p99 under 5 ms per batch |
| Keystroke on one device to repaint on another, same region | p50 under 150 ms, p95 under 300 ms, including the 50 ms batch |
| Presence update to another device | p95 under 200 ms |
| Reconnect and catch up on 1,000 operations | Under 1 s to live |
| Join a graph of 100,000 blocks from a snapshot | Usable in under 3 s on a 100 Mbit/s link |

## Link Sharing

### Links

A share link is a capability the server issues and stores (only its hash):

```
https://<server>/s/<link id>              plaintext graph
https://<server>/s/<link id>#k=<secret>   encrypted graph
```

| Field | Values |
| --- | --- |
| Scope | The whole graph. Page-scoped links come later, as read-only views, because a page cannot be a sync unit without partial replicas |
| Role | `viewer` or `editor`, never `owner`. A `commenter` role can be added if comments become a feature; they are out of scope for now |
| Sign-in | Always required (decided 2026-12-13). There are no anonymous links |
| Audience | Anyone who can sign in to the deployment, or only members of the graph's home organization, within its policy |
| Expiry | None, or a date, within the organization's maximum |
| Uses | Unlimited, or a maximum number of people |

Opening a link that requires sign-in creates a grant for that person (recorded with the link it
came from), and from then on they are an ordinary member with a replica in their library.
Revoking a link stops new joins, and the owner chooses whether the grants it created are revoked
too. Syllogos is app-only: there is no browser rendering of graphs (decided 2026-12-13).

The desktop app registers a `syllogos://` scheme. The `https` link lands on a static page served
by `syllogos-server` that opens the app, or links to the download. It never shows graph content.
Deep links to a page or block
(`syllogos://<server>/<graph id>/<node id>`) open the node for anyone who already has access, and
offer "Request Access" otherwise.

### Role Enforcement

The server enforces roles on the operation envelope, which works for encrypted graphs too: a
viewer's token cannot push at all, and an editor's can. Finer roles, such as a commenter who may
only touch their own comment nodes, would need the server to read payloads, which it cannot do for
an encrypted graph. If one is ever added, every client checks it while applying operations,
deterministically, as clients already do for move cycles, so a forbidden operation is skipped on
every replica.

### Policy

Links follow the permission model of
[server-deployment.md](server-deployment.md#permission-model):

- Only the owner creates links, or editors when the owner turns on "Editors Can Share".
- The graph's home organization caps them: links on or off, a maximum expiry, and whether people
  outside the organization can join. An operator can set a ceiling for the whole deployment.
- A graph with no home organization is limited only by the deployment's ceiling.
- Creating, using and revoking links are audit events, and the graph's sharing panel lists every
  live link with its role, uses and expiry.

### Encrypted Graphs

The server cannot hand out a key it does not have, so an encrypted graph's link carries the key
material in the URL fragment, which browsers and the app never send to the server:

1. Creating the link generates a random 256-bit secret. The creator's client derives a wrapping
   key from it (HKDF), wraps the graph key with it, and uploads only the wrapped key, stored with
   the link.
2. Opening the link sends the link id to the server, which returns the wrapped key once the role,
   sign-in and expiry checks pass. The client unwraps it with the secret from the fragment.
3. The new device then registers its own X25519 key and gets the graph key wrapped for it, like
   any device, so it no longer depends on the link.

Anyone holding the full URL can read the graph while the link is live, so the sharing dialog says
so. Revoking the link deletes the wrapped key and rotates the graph key (sync.md, "End-to-End
Encryption"), so a saved copy of the URL stops working for anything written afterwards. Content
the holder already downloaded cannot be taken back, as with any sharing.

## The Dokime Sync Engine

Dokime's sync, as built on its `dev` branch (PRs 853, 857, 858 and 860), works like this:

- A plugin offers a **shared store** through a small transport contract (`Write` at an offset with
  `finish`, `Read`, `List`, `Rename`, `Delete`). The Microsoft Fabric plugin implements it on
  OneLake. There is no Dokime server.
- Each host writes only under its own folder. **Sealed executions** are immutable archives,
  streamed under a partial name and renamed into place, and other hosts import them.
- **Mutable shared records** (cycles, cases, labels, notes, archived flags, sealing) go through a
  **field ledger**: each change is stamped with a hybrid logical clock and kept per field, each
  host publishes the newest versions it wrote as one ledger file, and every host keeps the
  highest clock per field, with the host id breaking ties.
- A resident `dokime.sync` service runs rounds on a timer, remembers file lengths and times so it
  skips unchanged ledgers, reports status in the backend overview, and has a Settings > Sync page.

### How the Two Compare

| Concern | Dokime | Syllogos |
| --- | --- | --- |
| Ordering | Hybrid logical clocks, no coordinator | Server sequence numbers; clocks only for display |
| Unit of change | A field's newest value (state-based) | A field operation in a log (operation-based) |
| Data shape | Mostly immutable archives plus a few mutable fields | A tree under constant concurrent editing |
| Latency | Rounds every few seconds or more | Live, tens of milliseconds |
| Access control | Whatever the store enforces | Per-graph roles, links, organization policy |
| Infrastructure | Any store a plugin can reach | `syllogos-server` |

The field ledger is the right tool for Dokime and the wrong one for Syllogos's tree. Without a
sequencer, concurrent moves need clock-ordered undo and replay to stay free of cycles, text needs
a CRDT regardless, and per-graph roles and links need something that can refuse a write. Those
are exactly what sync.md rejected the coordinator-free option for. So Syllogos keeps the server
order for its graph log, and aligns with Dokime below that line.

### What Moves Into Harmos

Harmos already gives both products a controllable clock, managed state with undo history, and
resident services with status and restart. Five pieces should join it, so that Dokime, Syllogos
and later apps share one implementation:

| Piece | Where it is today | In harmos |
| --- | --- | --- |
| 1. Hybrid logical clock | Dokime's ledger, and Syllogos's `hlc` on each operation, written separately | One `Hlc` type and generator in harmos, driven by harmos's clock source, so simulations and tests stay deterministic and both products encode timestamps the same way |
| 2. Field-version merge | Dokime's `sync/ledger.rs` (highest clock wins, host id breaks ties) | A small generic module: keyed field versions, merge, and a compact protobuf encoding. Dokime's ledger becomes its first user. Syllogos uses it for state with no tree and no access control: settings that follow a person across devices, and the graph registry |
| 3. Store transport | Dokime's `dokime.plugin.v1.Sync` service (`Write`, `Read`, `List`, `Rename`, `Delete`) and its Fabric plugin | The contract moves to harmos's protocol and plugin layer, with filesystem and S3 backends built in. Syllogos's blob store and backups use it, so any store a harmos plugin offers (Dokime's OneLake plugin, for example) serves Syllogos too, with no second implementation |
| 4. Touched keys and remote principals for managed state | Harmos already serves committed history by position and keeps undo per principal, which Syllogos's `Workspace` uses. But Syllogos still diffs a SQLite mirror to find what an edit touched, and has no convention for changes that came from elsewhere | Each committed transaction reports the keys it touched, so Syllogos can drop the mirror diff, and a documented remote-principal convention marks transactions applied from sync as observable but never undoable locally. With these, harmos is a complete sync-ready state layer |
| 5. Sync status | Dokime's `SyncStatus` in its backend overview | A shared status message (state, pending changes, last sync, the error that needs attention) for resident sync services, so both apps show sync the same way and tests assert on one shape |

What stays in Syllogos: the server sequencer, its operation semantics and validation, Loro text,
links, roles and E2EE keys. Those are specific to a live, shared tree. Pieces 1, 3 and 4 are the
ones Syllogos needs for Phase 1, so they come first. Piece 4 is the largest and should be designed
together with the harmos maintainers' view of managed state.

One more option comes from Dokime and is worth keeping open: a **serverless mode** for a graph
that one person syncs between their own devices through a store (a folder in a cloud drive, S3 or
OneLake). Single-writer-at-a-time use is safe with a store-based log, but concurrent offline
edits on two devices would need the coordinator-free rules above. Recommendation: do not build it
now. The personal deployment with the static token covers that person with one small container,
and keeps one sync path to test.

## Phasing

These slot into the phases of sync.md:

- **Phase 1:** remote graphs in the library, join and publish, the outbox, offline states, the
  conflict markers, pinned and evicted blobs, and harmos pieces 1, 3 and 4.
- **Phase 2:** `Subscribe`, Loro text per block, presence, live cursors and the latency gates.
- **Phase 3:** links, link policy, deep links and the landing page.
- **Phase 4:** links for encrypted graphs, with the key in the fragment.

## Open Questions

Decided on 2026-12-13: no comments for now, so links are viewer or editor; sign-in is always
required; Syllogos is app-only with no browser rendering. Still open:

1. **Harmos pieces:** agree on the five pieces above, starting with the clock, the store
   transport and the change feed.
