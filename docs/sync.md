# Sync

Status: design. Phase 0 shipped as storage schema version 3 (see
[storage.md](storage.md#sync-readiness)). Sequencing, remote apply and replicas are implemented for
hosting a graph from the desktop ([embedded-engine.md](embedded-engine.md#implemented-so-far));
`kastalia-server` and Loro text are not. This document decides how a Kastalia graph syncs between
devices, people and agents, and what storage must change now so that sync is not blocked later.

## Decision

Kastalia syncs an **operation log ordered by a server**. Each client keeps SQLite as its source
of truth and records every committed `Edit` as a field-level operation. The server gives each
operation a sequence number per graph and stores the log. Every replica applies operations in
that order with the same deterministic rules, so all replicas converge.

Block text is the one place where a CRDT pays for itself. Phase 2 stores each block's text as a
small Loro text document, so concurrent typing in the same block merges instead of overwriting.
Everything else (tree position, properties, flags, deletes) is last-writer-wins per field, in
server order.

This is a hybrid, and the server is a sequencer, not an authority. It never needs to read an
operation to order it, which keeps end-to-end encryption possible.

## Options Considered

| Option | Verdict |
| --- | --- |
| Change log, per-field LWW, hybrid logical clocks, no server order | Works peer-to-peer, but every replica must keep per-field clocks and tree moves need Kleppmann-style undo and replay to stay cycle-free. All that cost buys a peer-to-peer mode we do not need. |
| One CRDT document per graph (Loro or Automerge) | It converges with no extra work, and Loro has a movable tree. But SQLite turns into a projection of the document, the harmos edit history is duplicated, every query needs a derived index, and one ever-growing document per graph makes catch-up for agents and partial loading harder. |
| **Server-ordered log, LWW per field, Loro text per block** | **Chosen.** It keeps SQLite and `Edit` as the model, makes tree conflicts trivial (first in order wins, cycles are skipped), and uses a CRDT only where people actually type at the same time. |

We pick Loro over Automerge for block text: it is MIT, fast, has compact updates and shallow
snapshots, and lotype (MIT) already uses it for an outliner. Flowie's MIT `treeloom` and
`midrank` crates are worth evaluating for tree helpers and order keys. Its GPL app code stays
read-only.

## Operations

Sync works on operations, not on whole-node snapshots. Each committed `Edit` turns into one or
more operations that touch single fields:

| `op` | Field | Rule |
| --- | --- | --- |
| `create` | node exists, with its kind and page fields (the journal day is set only here) | Idempotent by id, replaces a tombstone |
| `place` | parent and order key | LWW, cycle check |
| `text` | block content | LWW in phase 1. Phase 2 adds a Loro update variant |
| `title`, `fold` | one field | LWW |
| `value` | one `(node, key, member)` | LWW, `None` is a tombstone |
| `delete` / `undelete` | tombstone | See deletes |
| file put and delete (with the `files` table) | file row | LWW, blob fetched lazily |

These are the `kastalia.model.v1.Op` variants in `proto/kastalia/model/v1/op.proto`, logged in
the `changes` table. Sync adds variants. It never changes existing ones.

Every operation carries an envelope: `graph`, `op_id = (device, counter)` (globally unique, so a
retried push is idempotent), `hlc` (for display, audit and offline ordering hints, never for
conflict resolution once sequenced), `actor` (a user, or `agent:<name>`), and the protobuf
payload. Derived tables, such as `refs`, never sync. Each replica recomputes them.

Schema version 3 already fixed the two parts of the original edit model that could not sync:

- **Positional indices.** Siblings are ordered by a base-62 fractional `order_key`, with ties
  broken by node id, instead of an integer position.
- **Undo as a snapshot.** Undo now logs forward operations for only the fields it reverts, so it
  never overwrites a concurrent remote change. Local undo history stays per device and per
  session, through Harmos.

## Conflict Semantics

Replicas apply operations in server sequence order. "Later" below means a higher sequence
number.

**Text inside a block.** Phase 1: the later `text` wins, and the log keeps the losing version
so the UI can show that a block was overwritten and offer to restore it. Phase 2: the block holds
a Loro text document and operations carry Loro updates, so concurrent inserts and deletes merge
character by character. Inline syntax (links, tags) is parsed from the merged text, so references
stay consistent.

**Moves and reparenting.** A later `place` on the same node wins. Before a replica applies a
`place`, it checks whether the new parent is the node itself or one of its descendants. If so,
the operation is skipped on every replica, because every replica sees the same order. So if A is
moved under B and B under A at the same time, the first move wins and the second is a no-op.
Concurrent inserts at the same spot can get equal order keys, and the node id breaks the tie. If
keys grow too long, a client rebalances them with ordinary `place` operations.

**Properties.** LWW per `(node, key)`. Two different keys on the same node never conflict.
Multi-valued properties (tags, node references) are stored as one value per member key
(`tags/<id>`), so concurrent adds of different tags both survive. Removing a tag is a tombstone
on that member.

**Deletes.** A delete is a tombstone, never a row removal, so a later operation on a deleted node
still has something to resolve against. A deleted subtree keeps its shape: only its root leaves
its parent, and every node in it records the root in `deleted_with`, so an `undelete` brings back
exactly what that one delete took. A `create` over a tombstone with the same id replaces the
tombstone. Redo relies on this locally, and remotely it means that the latest create in sequence
order wins.
- Delete against a concurrent edit of the same node: the delete wins, but the edit stays in the
  log and an `Undelete` brings it back with the edit applied.
- Delete against a concurrent insert or move into the deleted subtree: no content is lost. The
  new node is reattached at the end of its nearest live ancestor and flagged for review.
- Pages: deleting a page tombstones it and its blocks. References to it stay as text and show
  as unresolved.

**Pending local operations.** A client applies its own operations at once and queues them. When
remote operations arrive, it skips a remote field write that a pending local operation also
writes, because the local one will be sequenced later and win anyway. It re-checks pending
`place` operations for cycles. When the server acknowledges an operation, the client records its
sequence number. Text merges in Loro need no special handling.

## `kastalia-server`

A single binary that syncs many graphs for many users and devices.
[server-deployment.md](server-deployment.md) covers how it ships as a container image, its volume
layout, tenancy and admin roles, authentication, backups and upgrades.
[embedded-engine.md](embedded-engine.md) covers the engine it shares with the desktop app, and
hosting a graph from a desktop for peers.
[versioning.md](versioning.md) covers history, named versions, restore and the audit log.

**Crates.**
- `kastalia-protocol` (it already exists and holds the `model.v1` messages): add
  `proto/kastalia/sync/v1/` for the gRPC services, generated through the harmos protobuf/tonic
  stack so they match the org's other services.
- `kastalia-sync`: the client engine (outbox, pull, rebase, blob fetcher). Used by
  `kastalia-runtime`, `kastalia-mcp` and tests.
- `kastalia-server`: the service and its storage. It never depends on `kastalia-gui`.

**Protocol (tonic gRPC).**
- `Auth`: device login and token refresh.
- `Graphs`: list, create, share and archive a graph, and register a device for a graph.
- `Sync.Push(ops) -> acks`: idempotent by `op_id`, and returns the assigned sequence numbers.
- `Sync.Pull(graph, since_seq) -> stream ops`: catch-up in pages.
- `Sync.Subscribe(graph, since_seq) -> stream`: a server stream for real time. It carries new
  operations, acknowledgements and other devices' presence. Pushes and presence updates go up as
  unary calls, so the protocol works over gRPC-Web through proxies that break native gRPC
  ([server-deployment.md](server-deployment.md#deployment-shape)).
- `Snapshots.Get / Put`: bootstrap a new device without replaying the whole log.
- `Blobs.Has / UploadUrl / DownloadUrl`: presigned URLs for S3, or proxied bytes for the
  filesystem backend.

**Auth.** Users sign in with OIDC (the org identity provider when one exists), using the device
authorization flow for desktop and headless clients. Each device gets its own refresh token, so
one lost laptop can be revoked alone. Access tokens are scoped to a graph with a role: `owner`,
`editor` or `viewer`. Agents get their own scoped tokens, which can be read-only. A self-hosted
single-user mode accepts a static token.

**Multi-device and multi-graph.** The graph is the unit of sync, with its own log, sequence space
and keys. A device registers once per graph and keeps a cursor (`last_seq`). Several users on one
graph is the same mechanism as several devices, with per-graph roles and per-operation actors for
attribution.

**Offline-first catch-up.** A client works fully offline and queues its outbox in SQLite. On
reconnect it pushes the outbox, then pulls from `last_seq`. A device that has been away longer
than the retained log window bootstraps from the newest snapshot and then pulls the tail.

**Server storage.** One SQLite file per graph (an append-only `ops` table of `seq`, `op_id`
unique, `device`, `actor`, `hlc`, `received_at` and `payload`, plus `snapshots`), and one control
database for users, devices, graphs, roles and tokens. Per-graph files keep graphs isolated,
make backup and deletion trivial, and match the client's storage. If hosting ever needs it, the
storage sits behind a trait so that Postgres can replace it. Compaction keeps the log after the
oldest live snapshot that devices still need, and drops older history only when the graph's
retention policy allows it.

## Blobs and Files

The `files` table that is being built (content-addressed rows that point to blobs on the local
filesystem or in S3-compatible storage) syncs as follows:

- File rows are metadata (`hash`, name, MIME type, size, the node that owns it) and sync as
  ordinary operations. Blob bytes never go into the log.
- Both the client and the server use the same `BlobStore` trait as the local store, with
  filesystem and S3 backends. When the server is backed by S3, clients upload and download
  directly through presigned URLs, and the server only signs them.
- The client uploads a blob before it pushes the operation that references it (`Blobs.Has`
  skips the upload if the server already has it). The server rejects a file put whose blob it
  does not have.
- Blobs are fetched lazily when a block that shows them is rendered. A user can pin a page or a
  graph for offline use, which prefetches its blobs. A local LRU cache evicts unpinned blobs.
- The server garbage-collects a blob once no live file row in any snapshot or retained log
  references it.

## End-to-End Encryption (Optional, Per Graph)

- Each graph has a symmetric key (XChaCha20-Poly1305), wrapped for each device's X25519 public
  key. A new device is approved by an existing one, which wraps the key for it.
- Operation payloads and snapshots are encrypted. The envelope (`graph`, `op_id`, `device`,
  `hlc`) stays in plaintext, so the server can still order, deduplicate and route operations.
- Blobs are encrypted with a key derived from their plaintext hash, so identical files still
  deduplicate. The cost is that someone who has the same file can confirm that the graph holds
  it. The server stores blobs under the ciphertext hash.
- Revoking a device rotates the graph key. New operations use the new key. Old ones stay
  readable to the devices that remain.
- The cost of E2EE: no server-side search, no server-side agents and no web viewer for that
  graph. That is why it is opt-in, and why validation already runs on the clients.

## Real-Time Collaboration

[collaboration.md](collaboration.md) details remote graphs as offline replicas, live editing,
presence, latency targets and link sharing.

Real time is the same log delivered sooner. `Subscribe` streams operations as they are
sequenced, and Loro text updates are small enough to send on each keystroke batch (every
50–100 ms). Presence (who is viewing which page, the cursor in a block, the selection) goes over
the same stream as short-lived messages that are never logged. Remote cursors in a block use
Loro cursors, so they stay anchored while the text changes.

## Agents and `kastalia-mcp`

- An agent is just another actor. `kastalia-mcp` commits `Edit`s through the workspace like the
  GUI does, so agent changes go into the local log, sync, show attribution (`agent:<name>`) and
  can be reviewed or reverted per actor.
- When the agent runs next to the desktop app, it uses the local workspace and needs no server.
- When the agent runs headless, `kastalia-mcp --replica` keeps its own local replica and syncs
  it through the server with an agent token. This works for E2EE graphs too, because the replica
  holds a wrapped key like any other device.
- Later, for graphs without E2EE, the server can host an MCP endpoint that applies operations
  as a server-side device, so cloud agents do not need a replica.

## Phased Plan

**Phase 0: storage. Done in schema version 3**, except for the items marked as open. These were
cheap to do early and would have been costly to retrofit:
1. Store `graph_id` (UUIDv7) in `meta`. Every node, file and operation id is globally unique,
   never a local integer. *Open:* `device_id` is in `meta` too for now, so a copied database file
   carries the same device id. Before Phase 1, move the device id to per-installation app state
   and keep only the graph id in the file.
2. Order siblings by an `order_key TEXT` instead of integer `position`, and have edits carry
   order keys instead of `index: u32`.
3. Make deletes soft: `deleted_at` and `deleted_with` on nodes, and `NULL` tombstones on
   properties. Queries filter tombstones out. *Open:* file tombstones come with the `files`
   table.
4. Shape the change log for sync: `op_id (device, counter) UNIQUE`, `hlc`, `actor`, a
   field-level protobuf `payload`, and a nullable `server_seq`. Log field-level operations, not
   node snapshots, and have undo write forward compensating operations.
5. Add a `sync_state` table (server URL, `last_seq`, outbox cursor), empty until sync exists.
6. Store multi-valued properties as one row per member, so set adds merge. *Open:* only the
   storage shape exists, and no property in the app is multi-valued yet.
7. Keep `refs` and other indices derived and never logged.
8. Keep blob bytes out of SQLite and the log. File rows hold only the hash and metadata.
9. Derive a journal page's id from the graph id and the date (UUIDv5), so two offline devices
   that each open today's journal create the same node instead of two. Journal pages created
   before version 3 keep their UUIDv7, so the first sync of an old graph from two devices can
   meet two pages for the same day. Phase 1 resolves this by `journal_day`: it keeps the page
   with the lower id and moves the other page's blocks under it as ordinary operations.

**Phase 1: single user, several devices.** The sync services in `kastalia-protocol`,
`kastalia-sync`, the device id moved out of the graph file, and a
`kastalia-server` MVP: Push and Pull, snapshots, LWW text, blob presigning and the static-token
self-host mode. A test harness that replays shuffled concurrent histories to check that replicas
converge.

**Phase 2: real time and text merge.** `Subscribe`, Loro text per block, presence and remote
cursors.

**Phase 3: sharing and agents.** OIDC login, per-graph roles, agent tokens, the
`kastalia-mcp --replica` mode, and per-actor review and revert.

**Phase 4: E2EE.** Device keys, wrapped graph keys, encrypted payloads, snapshots and blobs, and
key rotation.

## Open Questions

- Whether harmos's gRPC layer should host `kastalia-server` services directly or only supply the
  protobuf codegen. This depends on the harmos version pinned at that point.
- How long to retain the log on the server by default (full history, or a window such as 90 days
  plus snapshots).
- How to resolve two different pages created offline with the same title. Recommendation: keep
  both and offer a merge, because page titles are not ids.
