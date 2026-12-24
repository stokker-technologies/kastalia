# Sync

A graph can sync through several servers. Each device edits one local graph and keeps working
offline. Servers store and relay operations. Each server numbers its own receipts so a client
can resume a download. **Receipt order has no part in deciding the graph.**

This is the design for the next sync format. The current implementation still follows one host.
See [Storage Migration](#storage-migration) for the cutover, which needs no backwards compatibility.

## Decision

Replicas with the same graph baseline, merge rules and set of valid operations produce the same
graph, including hidden content, regardless of delivery order, duplicates or route. Compare
logical state, including query results and field versions. Local row numbers, caches, receipt
logs, undo stacks and presence can differ.

For example, a phone syncs with A, a laptop with B and a desktop with both. The desktop pulls
the phone's edit from A and pushes it unchanged to B. It carries the laptop's edit back the
same way. A can record the two edits in the opposite order from B. Both edits survive if they
touch different fields. On the same title, the greater field version wins everywhere.

All participants eventually get the union if every operation has a permitted path to each
participant, the links keep retrying, and the history, dependencies and keys remain available.
**If B refuses an author that A accepts, B and devices reached only through B can diverge from
A indefinitely.** Equal accepted sets still converge. Even a shared move can have a different
effect in different sets. A bridge keeps accepted work and reports the refusal on B. It neither
retracts work from A nor resubmits it under its own name.

## Current Implementation

- [Storage](storage.md#changes) writes schema **6**. `changes.seq` is local. A hosting store
  numbers unnumbered rows in local order at `start_hosting` and numbers new ones on commit.
  A replica has one `server_seq` per row and one `sync_state.cursor`. `replay_order` puts
  snapshot rows at zero, positive receipts next and unsent rows last. In `store.rs`,
  `log_remote` already saves the maximum of the local and received clocks.
- `Workspace::apply_remote` handles echoes and duplicates. Its fast path protects pending field
  writes, including local writes acknowledged beyond the incoming position. The runtime
  treats `place`, `delete` and `undelete` as moves. It replays the entire log and commits
  the difference as a `Rebase` if a local move is pending or if a pending create meets an
  incoming move. Remote edits run as
  `sync` outside personal undo. `Op::apply` can skip a missing parent or cycle and a create can
  replace a tombstone. These rules depend on the order of application.
- `kastalia-engine::sync` contains both the service and the replica loop. `Host` dispatches
  jobs to the graph owner. `kastalia-transport` carries calls. [The server](server.md) already
  exists and hosts a workspace over the same `graph.db`, including when the desktop runs a
  server through an iroh tunnel. `kastalia-registry` lists signed-in accounts in `[[server]]`
  and each graph's links in `[[graph.remote]]`. A graph still syncs only with the first link.
- `GetSnapshot` returns plain operations and a head. `snapshot_envelopes` invents a device
  from the graph and head, sets HLC and sequence to zero and numbers the snapshot operations.
  The replica advances to the head and follows `Subscribe`. This loses the original versions.
  File operations, tag members and presence exist. Loro text is planned.

## Operation Identity and Clocks

Keep the graph UUID across links. Within it, `(device, counter)` identifies one immutable
operation. Allocate a strictly increasing positive counter for each operation, including each
part of an edit. Group history by `(device, batch)`. A batch starts at its first counter.
Transport may split a batch. A batch number conveys no ordering across devices.

Use a hybrid logical clock (HLC) packed into a nonnegative SQLite integer with Unix milliseconds
above 16 logical bits. Persist the high-water mark with the log. Use checked arithmetic.

- On receiving a new valid operation, including a losing write, observe
  `last = max(last, received)`. Keep its original stamp. A duplicate needs no tick.
- On issuing each operation use `last = max(now_ms << 16, last + 1)` and stamp it with `last`.
  This also handles wall clock rollback and carries a full logical counter into the next
  millisecond. Stop issuing and report a clock error on overflow. Reserve the stamp and counter
  before signing. Serialize issuance with receive and recover both high-water marks on restart.
- Compare versions lexicographically by **(HLC, device UUID bytes)**, larger first for a winner.
  A device must never reuse a stamp. Use counter as the final deterministic tie-break for
  distinct operations from a misbehaving or legacy writer and report the violation. Receipt
  times, `at`, account names and local `seq` never break ties.
- Start with a five-minute allowance ahead of the receiver's UTC clock. Check the physical part
  before observation. Durably quarantine farther-future envelopes separately, warn with device
  and offset, and retry at the threshold and after clock correction. A server defers admission
  without an ack. A pulling client may pass the receipt only once it has durably queued the
  exact bytes for retry. Do not advance the clock, project, relay or clamp that stamp. Apply the
  same check to restored clocks and baselines. Accept old timestamps without a lower cutoff.
  Skew affects when a write is ready. Making a local time check a permanent conflict decision
  would split replicas. An extreme future value can remain blocked for years.

## Field Versions

Keep an indexed ledger keyed by entity, field and, for properties, key and member. Store the
winning version and operation id even for an absent value. A greater version replaces the winner
even if the value is equal. A lesser one stays in history and can still travel to another server.
Taking a maximum is associative, commutative and idempotent. Only the structural and text rules
below need more than this comparison.

| Operation | Unit and rule |
| --- | --- |
| `create` | Create once per node id. The least version among creates supplies kind, journal day, initial name or content and initial placement. Identical retries do nothing. Flag conflicting births and recompute from that canonical birth if an earlier one arrives. |
| `title`, `fold`, `text` | One last-writer-wins (LWW) register per field per node. Use the create's defaults at its version. Text uses this rule until the Loro transition. |
| `value` | One register per `(node, key, member)`. Split `key/member` at the first slash as storage does. The empty member denotes a scalar. An absent value is a versioned removal. The page `parent` property follows the tree rule. |
| `place` | One parent and fractional order key together. Keep the structural history, including skipped moves. |
| `delete`, `undelete` | One boolean register per node, initially live. Only an explicit undelete clears a delete. Repeating a create never clears it. |
| `file` | One whole register per file id, containing owner, hash, size, name and MIME type or a detach tombstone. The earliest put fixes the owner. Ignore conflicting owners deterministically. Move a file by detaching and attaching with a new id. |

A set such as `tags` is the collection of live members. Two distinct additions survive. An add
and remove of the same member resolve by version. There is no whole-set overwrite. An operation
can precede its create, including a detach before the first put. Keep it indexed by dependency,
then reconsider all affected writes once the identity is known. Validate types against the
canonical birth. Never discard a write because the current projection lacks a live row.

[Plugin preferences](plugins.md#graph-settings) use one `value` register per
package, schema and field on the graph's hidden project page. Two offline
first writes derive the same page id. The canonical birth and independent
member winners converge even if a value arrives first. Reset competes like any
removal. Schema 7 peers without plugins can store and relay the ordinary page
and text operations. No sync negotiation or migration is required. Only the
receiving installation's manifest interprets the values. Credentials and
authority remain local.

### Deletes and Visibility

Keep the full outline, including hidden edges, for move validation. Hide a block if it or any
outline ancestor is tombstoned. Deleting a page hides its outline. Other pages filed under it
remain pages, shown at the namespace root while their parent is hidden. Derive `deleted_with`
from the nearest explicitly deleted outline ancestor including self. Preserve independent nested
deletes. Recompute visibility after moves and restores.

A delete hides even a later text edit. The edit and attached file rows survive and reappear on
undelete. An insert or move into a deleted subtree stays at its requested position, hidden and
listed for recovery in Deleted Items. Moving a live descendant out makes it visible again.
This avoids inventing a new parent from whichever ancestors happened to be live at delivery.
References to hidden pages remain in the text and resolve again when the target returns.

Keep distinct page ids on equal normalized sibling names. Use the lowest id for ambiguous
lookup, disambiguate the others by id in the UI and offer an explicit merge. Keep derived
journal ids for new days. For legacy duplicate days choose the lowest live id for lookup and
preserve both outlines until merged. Rebuild paths, page membership, references, tags from
text and search indexes from the projection. For shared metadata derive creation time from the
birth stamp and update time from the greatest contributing stamp, with the same maximum over
a page's blocks. Keep local write and receipt times separate.

## Tree Moves

Use the undo, do and redo algorithm of [Kleppmann et al.](https://martin.kleppmann.com/papers/move-op.pdf)
for the structural history only. The reference result is obtained by sorting the canonical
initial placements and all moves by increasing version. Run it separately for the outline and
for page namespace links. `ArrangePages` lowers a parent change to `value(parent)`, including
clearing it to make a root. A scalar winner alone could leave a namespace cycle.

1. Start with the known node identities as roots. A block without a usable placement waits
   outside the visible outline. Keep unresolved edges for missing identities. When one arrives,
   replay from the earliest affected edge. Enforce page, journal and block parent constraints.
2. For each valid placement record the old edge and order key. Skip a self-parent or a parent
   below the child, retaining a no-op entry. Otherwise replace the edge. Sort siblings by
   `(order_key, node_id)`. A rebalance emits ordinary placements.
3. For a late move undo the newer suffix in reverse, apply the move, then redo the suffix in
   order, checking cycles again and replacing the saved edges. Include previously skipped
   moves. This is internal computation with no undo entries or new network operations.

Suppose X and Y are siblings. Version 10 puts X under Y and 12 puts Y under X. A replica
receiving 12 first must take it back when 10 arrives. Both finish with X under Y. If 11 then
moves X back to the page, replay makes 12 valid again. Keeping just the last successful edge
would lose that move.

With parent walks of height h, replaying k newer moves costs O((k + 1) × h) for cycle checks
plus index and projection work. Coalesce a batch at its earliest affected position. Keep an
initial window of 4,096 structural entries with inverses in memory. Persist ordered history
and periodic checkpoints. Invalidate checkpoints at and after an insertion. Outside the window,
rebuild from a valid checkpoint strictly before the change, or from the common baseline. Run in
bounded background chunks, catch up intervening edits and publish through the workspace only
against the matching revision. A crash must leave the rebuild resumable. The window bounds
memory for inverses. Worst-case work still spans the entire structural log.

[Loro's movable tree](https://www.loro.dev/blog/movable-tree) also implements ordered move
replay. Adopting it would require mapping existing node ids, fractional keys, page properties
and undo to another tree history. Deterministically cutting a cycle at read time would converge
with a fixed edge priority, but can strand a node at the root instead of preserving its previous
parent. Every reader and index would need the same repaired tree. Keep one domain projection.

## Block Text

Until Loro ships, retain losing replacements with author and version. Show a diff and restore a
chosen value through a new text edit. For concurrent typing use one Loro text document per
block. Introduce a graph format transition with a single agreed seed snapshot per block from
the winning text at a fixed cut. Ship the same seed bytes and document identity to all replicas.
Independent insertion of the seed on each device would duplicate text.

Add an operation carrying a Loro update and seed id. Buffer missing dependencies, import updates
idempotently and derive block content and inline references from merged text. Preserve document
state and dependencies in checkpoints. New blocks start with one seed from their creation.
Gate writers at cutover. Keep late legacy replacements for explicit import as fresh edits and
never mix whole-string overwrites into an active document. Undo targets local text changes and
restore generates a new delta against the current text.

## Typst Projects

The [carrier](storage.md#typst-projects) uses existing file operations and encrypted blob
transfer. The earliest put fixes the owner. The greatest version for that file id wins,
including a detach or a later put at the same path. Different paths have separate registers.
Reconciliation commits one patch as `typst`, outside personal outline history.

Compare each local file and each winning attachment with this device's last common hash.
Identical bytes advance the base. Local changes alone publish a put or detach. Remote changes
alone install files exclusively or send deletions to the system trash. First move the actual
destination aside and compare its bytes with the scan. Restore an intervening save or preserve
it as a conflict copy. The displaced file stays in a hidden holding directory until a later
pass, including across restarts. Recheck its bytes for writes through an open editor handle
and save changes as a conflict copy before moving the held file to the system trash.
Record intended restores in private state before installing them. If a replacement was
interrupted after the move, recover the held bytes before interpreting a missing destination
as a deletion. A subsequent remote detach leaves those bytes in a conflict copy. A retry recognizes a
completed restore by its exact content hash even if the workspace rejected the previous
commit. A different hash still represents a local edit.
A concurrent local edit is saved in a dated conflict copy before applying the graph version.
Retries back off and reuse identical copies. A merge hook
may supply combined bytes for a path such as `bibliography.yml` when the ancestor is available.
Once two writers have both published, ordinary file version ordering decides the winner.
A file operation records its observed predecessor in the existing edit name as
`typst/<device>/<counter>`, or `typst` for a first write. Follow that chain from the winner
to distinguish a subsequent edit from an independent winner. Report a displaced publication
as `superseded` when the chain cannot establish ancestry, including older or truncated logs.

While a replica withholds operations for unavailable blobs, record the highest withheld
receipt per link in local sync state. Defer local publications until the cursor catches up.
Check stored size before reading a project blob and bound the read by the declared size.
Matching disk bytes repair missing and corrupt blobs. Other missing blobs postpone their
paths, with a reason for each pending path. An unreadable folder aborts the scan. A missing
folder resets the base before opening or restoring it. Opening reserves the names of
incoming files before writing starters. While operations are withheld, starters wait.
When offline additions exceed the combined limits, reconcile deletions and shrinking
edits first. Keep over-budget files in place and report them separately. An omitted file
in a bounded snapshot never counts as a detach.
Readers retain and report local edits. A replica needs a confirmed writable link to publish.
Only the graph's own [project](typst.md) participates.

## Workspace and Undo

Start with `Hlc`, version comparison, field keys and the pure merge planner in
`kastalia-domain`. Pass in the wall time. Dokime's `host/sync/ledger.rs` compares clock and
host per field and its sync clock observes a maximum before issuing. It publishes its own
winning fields. Kastalia must relay other writers' operations and retain losing moves. Once
both products agree on clock units, overflow, tie tests and the generic maximum operation,
extract those primitives into Harmos. Keep graph rules in Kastalia. No Harmos release is a
prerequisite.

`kastalia-runtime` serializes local and remote work through the workspace and composes Harmos
history with `kastalia-storage`. Storage owns SQLite, ledger lookups and persistence. The engine
owns links, authentication and transfer. The GUI presents status and conflicts.

- Prepare local operations, versions and signatures once per commit. Validate local intent.
  Apply the same merge rules locally and on receipt. Every graph change goes through a
  workspace `Edit`. Commit the resolved difference for `apply_remote` under `sync` outside
  personal undo. Log original envelopes once, including losers, with no new local operations
  for the projection. A duplicate may still prove a receipt on another link.
- Remove the pending-local override and the server-order `Rebase` replay. An unacknowledged
  write can lose immediately. Keep structural replay and a way to apply its computed difference
  atomically, since a sequence of ordinary `place` calls can hit transient cycles.
- Persist accepted envelopes, clock, ledger, projection, receipts and pull progress together
  in SQLite. For deferred work persist the inbox and rebuild position before advancing.
  Harmos commits in memory first today. On storage failure block further publication and
  acknowledgements, retry the exact prepared work or reload durable state and resume. Never
  send from unsaved memory.
- Personal undo and redo issue fresh forward compensations for the affected fields. Check
  that the targeted operation still owns each field or effective edge before issuing. Skip
  changed fields and show conflicts. A user can explicitly restore over them. Replicas apply
  the emitted writes without repeating that local guard. Redo of creation uses `undelete`.
  An unseen concurrent write still competes normally.

## Servers and Relays

Each link binds a graph id to a stable server identity, its receipt log generation and a local
account. Pin the server identity on enrollment. A URL can change. Scope progress to the link,
including the account so permissions cannot leak between sessions. A restore that loses
receipts starts a new generation and requires reconciliation.

1. A server stores each accepted original once and assigns the next receipt number in that
   graph's log in the same transaction. Retrying the same id and bytes returns the same receipt.
   A server that materializes plaintext uses the same workspace merge as a client.
2. Each link independently pulls pages after its durable contiguous cursor and subscribes from
   there. Store the source receipt even for duplicates. Fill gaps with `Pull`. Neither the
   advertised head nor a push ack can advance past a gap. For example, an ack for 42 leaves a
   cursor of 40 alone until 41 is accounted for.
3. For each destination select eligible operations missing an ack there, regardless of author,
   origin or winner. Upload dependencies and push in bounded batches. An ack on A says nothing
   about B. A returning duplicate stops at the id check. Back off transient failures per link
   and park refusals with their reasons until policy changes. Keep other operations flowing.
4. An owner explicitly authorizes sharing the graph and its history with another destination.
   Require permission to export from the source and write to the destination. Signing in to
   two accounts alone grants no bridge. Unlinking one leaves other links and unsent work
   intact. Direct server mirroring can later use the same protocol.

### Snapshots and Retention

Initially keep the full log and bootstrap by paged transfer of originals. A later verified
snapshot binds the graph, merge format, baseline, exact operation membership and source receipt
cut. Include field winners and tombstones, structural history or retrievable segments, unresolved
dependencies, clock maximum and text state. A new client also needs the originals to relay to
an empty server. Fetch missing segments before claiming full coverage. Merge local operations
by id when catching up. A source snapshot grants no receipts on other links.

Do not prune a tombstone, old move or losing write on the strength of a cursor or elapsed time.
An offline device can still bring an older operation. Require a recoverable archive or an
explicit common baseline transition that fences old writers before destructive compaction.
Pin data needed for restore, outstanding links, named versions and audit holds.

## Identity and Permissions

Today the server authenticates a device token and checks a local account role. The push service
rewrites most actor strings to `peer:<name>` and preserves `agent:` labels. Neither proves
authorship after relay. Separate the original signer from the authenticated uploader.

- Give each writer a device signing key held outside the graph in protected installation
  storage. Bind its public key and device UUID to a graph enrollment approved by the owner.
  Rotate to a fresh device id on key replacement, copy or rollback that could reuse counters.
  Keep historical public keys. Use separate identities for agents and transport.
- Use [Ed25519](https://www.rfc-editor.org/info/rfc8032/) over a versioned, domain-separated
  byte string. Define fixed-width integers and length-prefixed byte fields in a fixed order.
  Cover graph and baseline, device, counter, HLC, key id, actor, `at`, cause, edit, batch,
  payload type and exact payload bytes, including any encryption metadata and blob references.
  Exclude route, receipt, uploader and server time. Store and forward the signed bytes verbatim.
  Never rely on protobuf reserialization. Verify at every hop and before projection.
- Each server independently checks the uploader's graph role and relay grant and the original
  key's write authorization. A viewer cannot push. Map a known key to a local account only by
  explicit binding. Show an authorized but unmapped author by key fingerprint. Hold unknown
  keys for enrollment without accepting, observing or forwarding their writes. Reject bad
  signatures and revoked writers for new admissions. Keep existing receipts and distinguish
  late offline refusals from data loss. A signed display name grants no authority.
- Conflicting signed bytes for one operation id are an integrity fault. Quarantine the evidence,
  stop sync for the affected graph and reconcile against a trusted baseline. Never silently
  choose the first arrival. Convergence assumes unique immutable ids and valid keys.

## Protocol

Extend [`kastalia.sync.v1`](../proto/kastalia/sync/v1/sync.proto) additively. Keep existing
fields, tags, RPCs and meanings for legacy sessions. Reserve no existing zero value for new
semantics. Use new fields or parallel methods where legacy messages cannot express the result.

| Surface | Addition |
| --- | --- |
| `Hello` | Negotiate graph id, baseline, merge format, signed envelopes, server identity, receipt generation and capabilities. |
| Enrollment and push | Add key enrollment and a signed envelope carrying original bytes and signature. Return a per-id receipt, duplicate receipt, deferral or refusal with reason. |
| `Pull` and `Subscribe` | Return originals with separate source receipts, generation, head and optional audit proofs. Support resuming after the contiguous cursor. |
| Snapshot and blobs | Add a paged manifest and history segment fetch, plus blob existence checks. Keep `GetBlob` and `PutBlob` for small objects. |
| Model | Add new `Op` alternatives for text updates and version markers with fresh tags in [`op.proto`](../proto/kastalia/model/v1/op.proto). |

An upgraded graph refuses legacy sync calls that cannot prove compatibility. An upgraded client
must also refuse an old server for that graph. A missing capability or unknown required op
pauses that link with an upgrade message. Never drop a variant or downgrade signatures.
Use unary requests and server streaming only for gRPC-Web. `Pull` is paged unary, `Subscribe`
streams operations and ephemeral presence, and `Push` and `Present` are unary. Batch typing
updates over 50 to 100 ms and use Loro cursors for live selections. Presence expires per link
and never enters history. See [collaboration.md](collaboration.md).

When implementing, regenerate checked-in bindings and run `mise run check`, which includes
`generate --check` and the `breaking` task running `buf breaking` against `main` by default.
Test the capability gates separately. Wire compatibility alone cannot enforce the merge rules.

## History and Audit

Display graph history in version order. A late operation can appear earlier in that view.
A named version records the exact set seen by its author, including local pending edits, using
a signed manifest of per-device counter ranges with holes and a checkpoint digest. Pin the
baseline and merge format too. Exclude the marker itself. A maximum HLC or server head alone
cannot identify that set. Fetch missing operations before opening it, or report an incomplete
version. Restore computes a scoped diff and commits a fresh workspace edit.

For [optional audit](versioning.md#tamper-evidence), chain each server's receipts in local
receipt order. Hash an unambiguous encoding of the previous hash, server, generation, graph,
receipt number, receipt time, uploader and signed envelope digest. Keep a separate administration
chain. Sign heads periodically and at version creation. Verify continuity against a pinned head
per server, including receipts for known operations. Archive or witness heads independently to
detect conflicting views. Different servers normally have different heads. A receipt proves
what that server recorded, never the completeness of global history.

## Blobs and Files

Files of any size move in parts of 8 MiB, so neither side holds more than a few parts in memory and no
proxy has to pass a large message. `BeginBlob` answers whether the host has the file and how much of it
arrived before; `PutBlobPart` sends the next part, and only one that starts where the host's copy ends
counts. `GetBlob` reads a part from `offset`, up to `limit`. Both ends stream: the sender seals while it
reads, the receiver opens and hashes while it writes, and a file joins the store only once it is whole
and right. The host keeps an unfinished file in its files folder as `.upload-*` for an hour, or until it
restarts. A host that lacks `BeginBlob` answers `Unimplemented`, and one that ignores `offset` leaves
`size` at 0; the client then moves the file in one message, up to 256 MB. Joining a graph waits for
files up to 64 MB and leaves larger ones to the live session.

Store bytes by hash outside SQLite. Today the replica fetches referenced blobs during join and
before applying streamed attachments. For each destination check for the hash, fetch missing
bytes from an authorized source, verify them and upload before pushing the put. Require the
destination to confirm availability before accepting the reference. A missing blob blocks that
put on that link. Never turn it into a detach. Use filesystem storage or later presigned S3
transfers. Allow lazy downloads for viewing, offline pins and eviction of replaceable cache
entries. Keep the last local copy needed for relay. Garbage collection must account for
retained operations, restores, snapshots and outstanding transfers.
Files already freed before a graph gains its first link do not reach that server.

## End-to-End Encryption

Every graph that syncs with a server is end-to-end encrypted, with no opt-out. Servers store
and relay sealed envelopes and blobs, check roles and signatures, and never hold a graph key.
The local `graph.db` stays plaintext and relies on disk encryption, and keeps the graph keys it
holds. `kastalia-crypto` holds the primitives and pins their formats with test vectors; the
replica's side is `kastalia-engine::sync::sealed`, the server's `kastalia-server` relay. A graph
shared from this device is served from the app's own plaintext copy over the encrypted tunnel, so
its peers sync without sealing.

- **Account key.** Random, made on the first device, for one server. It opens graph keys sealed to it
  (X-Wing: X25519 with ML-KEM-768) and signs enrollments and member lists (Ed25519 with ML-DSA-65;
  both signatures must hold). Devices keep it in the OS keychain. The server stores one copy, locked
  with the [Recovery Phrase](onboarding.md#keys). A device also has a key of its own, which signs
  operations with Ed25519 and receives a new account key.
- **Member list.** One per graph and server, signed by the owner: a version that only goes up, the
  fingerprints of every member's account key and phrase key, their roles, the open links and the
  fingerprint of the graph key. Apps take roles, keys and links from it and never from the server's
  word, and each remembers the newest version it saw (a pin, sealed to its account), so a server can
  neither add a member nor replay an old list. When a member's keys changed without their phrase, the
  owner compares a number with them first.
- **Graph key.** Random, numbered by epoch, one per graph and server, sealed to every member and open
  link. Removing someone, a member's new account key and the end of a member's access make a new one, in the
  same call as the new list. That call also ends the links the person joined with and closes their open
  streams. The server refuses it whole when a copy is missing. Prior access cannot be taken back.
- **Envelopes.** [XChaCha20-Poly1305](https://doc.libsodium.org/doc/secret-key_cryptography/aead/chacha20-poly1305/xchacha20-poly1305_construction)
  with random nonces, a subkey per kind (operations, snapshots, presence, metadata), and graph,
  id, device, clock, kind and epoch bound as associated data. The device signs the clear header
  and the sealed bytes. A device relaying another link's operation seals and signs it again.
- **Blobs.** A key per file derived from the graph key and the plaintext hash, sealed in 64 KiB
  chunks so any chunk opens alone. One file seals to the same bytes within a graph, so it
  deduplicates there and leaks nothing across graphs. A server stores it under a locator, a keyed
  hash of the plaintext hash under the graph key, which members compute and servers cannot link to
  the file; file operations carry the plaintext hash inside their sealed payload.
- **Share links.** `kastalia://connect/<server>#<secret>` carries a random secret after `#` that the
  app never sends, with the fingerprint of the owner's key. The secret is a key pair: graph keys are
  sealed to it, so a newcomer reads the graph while the owner is offline, and it signs the account that
  joined, so the server cannot put another in its place. The owner's app moves newcomers to the member
  list when it next connects.

Connections agree their keys with X25519 and ML-KEM-768 together, over HTTPS and through iroh
tunnels, so traffic recorded today stays closed to a later quantum computer. A proxy in front of a
server has to support the pair too; with one that does not, the connection falls back to X25519.

Servers still see graph ids, which accounts are on which graph, roles, sizes, counts and timing, and
presence (which node a member is on). Names of graphs, accounts and devices are sealed. Server-side search, agents and
plaintext web views need a member device instead.

## Agents and MCP

Local agents use the workspace under their own principal. A headless replica can sync with
its own scoped credentials, signing identity and, if authorized, wrapped graph key. Preserve
`agent:<name>` for display and group review and revert by verified author. A server-side agent
on a plaintext graph follows the same edit and signing rules. A relay never impersonates it.

## Storage Migration

Kastalia has one user today, so the cutover needs **no backwards compatibility**. Old clients
and old servers stop syncing with upgraded graphs, and nothing keeps a legacy sync path alive.
The app and the server ship the new format in the same release.

Use **schema 7**. Version 5 removed peer tables and version 6 changed page names. Both are
already pinned in `crates/kastalia-storage/storage.lock` and have immutable fixtures.

1. **Back up first.** Take the existing `VACUUM INTO` backup beside each `graph.db` before the
   migration runs, on desktops and servers alike, and fail closed if the backup fails. Bump
   `schema::VERSION`, `user_version` and `meta.schema_version` together and append the new
   fingerprint to `storage.lock`. `GraphLayout` keeps implementing the Harmos `StorageLayout`;
   no Harmos change is needed.
2. **Rebuild sync state from the log.** Keep `changes.seq`, original ids, clocks, payloads and
   provenance. Add the field ledger and structural history, then fill them by replaying
   `changes` in version order through the new merge rules. The replayed graph becomes the
   graph. Where it differs from the old server-order result, the new result wins; the backup
   holds the old one.
3. **Move receipts to links.** Add `sync_links(link, server, account, graph, cursor, role)` and
   `sync_acks(link, device, counter, server_seq)`, unique by link and operation. Copy positive
   `server_seq` values into acks for the one existing link from `sync_state.remote_server`, or
   into the host's own receipt table on a hosting graph. Drop `changes.server_seq` and the old
   `sync_state` remote keys. Rows without a sequence stay pending on every link.
4. **Rejoin other devices.** Migrate one copy of each shared graph (the server's, or the
   desktop that hosts it), then let other devices rejoin from it. A device must sync its
   pending edits before it upgrades, or those edits stay only in its backup.
5. **Registry.** `graphs.toml` already stores a list of links per graph. Sync with every entry
   instead of only the first.
6. **Test.** Migrate the v4, v5 and v6 fixtures, add `v7.db` with its `SHA256SUMS` entry, and
   check reopen, the next local edit and pending rows after migration.

## Convergence Tests

Extend `crates/kastalia-runtime/tests/integration/sync.rs` beyond its single-host shuffles.
Use a seeded property harness with N workspaces, M independent servers, a controllable clock
and a queue of messages. Generate valid local edits through the workspace. Partition the links,
change routes, reorder, duplicate and drop messages and acks, restart processes and bootstrap
from different receipt cuts. Include a topology with only one bridge and a loop with two.
Heal partitions, retry fairly and drain to quiescence. Record the seed and shrink failures.

- Compare each replica with a simple reference fold of its accepted set from scratch. Compare
  canonical nodes, hidden edges, sibling order, metadata, property and file tombstones, ledger,
  text and derived indexes. Assert acyclicity, unique placement, no echo growth, no cursor
  gaps and no remote entry in personal undo. Check the result again after reopen.
- Exercise tied clocks, rollback, overflow, future quarantine and release, duplicate creates,
  missing parents, reversed file and member writes, nested deletes, undo after remote edits,
  opposing moves, page cycles and a move older than 4,096 entries. Compare checkpoint replay
  with full replay. Test missing blobs, mismatched signatures and old protocol clients.
- With common permissions assert union delivery and identical projections. With differing
  ACLs compare equal sets only, assert refusal and attribution, then grant access and verify
  catch-up. Inject disk failure before receipt commit and a crash after commit before ack.
  Measure replay work, memory, backlog drain and edit latency on large histories.

## Phased Plan

The first three phases ship together in the next release. Each lands as its own pull request.

1. **Merge rules.** `Hlc`, field versions, the ledger, deletes as registers and Kleppmann move
   replay in `kastalia-domain`, with the seeded convergence harness (N replicas, M servers).
2. **Storage and workspace.** Schema 7 with backup, ledger and acks; `apply_remote` uses the
   merge rules; the pending-local override and the `Rebase` replay go away; servers store and
   number receipts but no longer decide order.
3. **Several servers per graph.** Every link in `graphs.toml` syncs with its own cursor and
   acks, devices relay operations between links, blobs follow, and the GUI shows per-link
   status and refusals.
4. **Signed operations.** Device keys, enrollment and verification at every hop. Until then a
   server trusts the authenticated uploader, which is fine while every link belongs to one
   person.
5. **Encrypted relay.** Servers keep only sealed, signed operations and files; devices register
   account keys, enroll device keys and share graph keys (see End-to-End Encryption), rotate
   keys on member removal and carry keys in share links. Recovery and the onboarding screens
   follow.
6. **Later.** Named versions on version manifests, receipt-chain audit, Loro text with a seed
   transition.

## Risks

- Five minutes of clock skew and 4,096 inverse entries are starting budgets. Measure real
  clock errors and replay latency. Bounded skew still lets a fast writer dominate briefly.
- Retaining original operations increases disk use. An automatic pruning horizon is unsafe
  until archive retrieval and old-writer fencing have been demonstrated.
- Replaying old history under the new rules can change the result of past conflicts. The
  pre-migration backup keeps the old graph.
- A new link can expose the whole history. Review enrollment, revocation, export permissions,
  key recovery and the exact signed encoding before rollout. A server can withhold operations
  even when every received signature verifies.
