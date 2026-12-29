# Sync

These are the working notes. [Sync and Encryption](sync-and-encryption.md) is the public explanation.

A graph can sync through several servers. Each device edits one local graph and keeps working
offline. Servers store and relay operations. Each server numbers its own receipts so a client
can resume a download. **Receipt order has no part in deciding the graph.**

| Part | Where |
| --- | --- |
| Merge rules, clocks and move replay | `kastalia-domain::merge` |
| Ledger, receipts, links and deferred operations | `kastalia-storage` ([storage](storage.md)) |
| Applying remote operations | `Workspace::apply_remote` in `kastalia-runtime` |
| Following a server, sealing and moving files | `kastalia-engine::sync` |
| The relay for sealed graphs | `kastalia-server` ([server](server.md)) |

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

## Operation Identity and Clocks

Within a graph, `(device, counter)` identifies one immutable operation. Counters only go up.
An edit's operations share a batch, which starts at its first counter.

Every operation carries a hybrid logical clock (HLC): Unix milliseconds above 16 logical bits.
Receiving an operation moves the local clock up to it, even when the write loses. Versions compare
by **(HLC, device UUID)**, the larger one winning, with the counter as the last tie-break. Receipt
times, `at`, account names and local `seq` never break ties.

An operation more than five minutes ahead of the local clock is kept in `deferred` and applied
once its time comes. Old timestamps have no limit.

## Field Versions

Keep an indexed ledger keyed by entity, field and, for properties, key and member. Store the
winning version and operation id even for an absent value. A greater version replaces the winner
even if the value is equal. A lesser one stays in history and can still travel to another server.
Taking a maximum is associative, commutative and idempotent. Only the structural and text rules
below need more than this comparison.

| Operation | Unit and rule |
| --- | --- |
| `create` | Create once per node id. The least version among creates supplies kind, journal day, initial name or content and initial placement. Identical retries do nothing. Flag conflicting births and recompute from that canonical birth if an earlier one arrives. |
| `title`, `fold`, `text` | One last-writer-wins (LWW) register per field per node. Use the create's defaults at its version. Two people typing in one block keep the later text. |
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
removal. Only the receiving installation's manifest interprets the values.
Credentials and authority remain local.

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

The newest 4,096 structural entries stay in memory with their inverses. An older move rebuilds
from the stored history.

## Typst Projects

The [carrier](storage.md#typst-projects) uses existing file operations and encrypted blob
transfer. The earliest put fixes the owner. The greatest version for that file id wins,
including a detach or a later put at the same path. Different paths have separate registers.
Reconciliation commits one patch as `typst`, outside personal outline history.

Compare each local file and each winning attachment with the base, this device's last common
hash. Identical bytes advance the base. A change on one side goes to the other: a put or detach
for the graph, a replaced or removed file for the folder. When both sides changed, the newest
version takes the path, by the file's save time and the attachment's clock. The other version
stays beside it as a dated conflict copy, which syncs like any file. An edit always beats a
deletion. No file is merged, `bibliography.yml` included.

Two devices can also both publish before they hear of each other. The later write then wins as
for any register. A file operation records the version it replaced in its edit name as
`typst/<device>/<counter>`, or `typst` for a first write. Follow that chain from the winner. If
it does not lead to this device's own last write, the winner was made without seeing it, so the
rule above applies here too.

Read a file again right before replacing it, and leave one saved meanwhile to the next pass. The
blob store keeps every replaced version for as long as it keeps unused blobs. Removed files go
to the system trash. Save the base after installing files, before the edit is committed, so an
abandoned pass never mistakes an installed file for a local edit.

While a replica withholds operations for unavailable blobs, record the highest withheld
receipt per link in local sync state. Defer local publications until the cursor catches up.
Check stored size before reading a project blob and bound the read by the declared size.
Matching disk bytes repair missing and corrupt blobs. Other missing blobs postpone their
paths, with a reason for each pending path. An unreadable folder aborts the scan. A missing
folder resets the base, so its files are restored rather than detached. Opening reserves the
names of incoming files before writing starters. While operations are withheld, starters wait.
Keep files over the combined limits in place and report them. An omitted file in a bounded
snapshot never counts as a detach.
Readers retain and report local edits. A replica needs a confirmed writable link to publish.
Only the graph's own [project](typst.md) participates.

## Servers and Links

Each link joins a graph to one account on one server and has its own cursor, receipts and refusals.
A graph syncs with all its links at once.

1. A server stores each accepted operation once and gives it the next receipt number in that
   graph's log. Sending the same operation again returns the same receipt.
2. A device pulls pages after its cursor and then follows the live stream. It advances the cursor
   only over receipts it has stored.
3. A device sends every operation the server has no receipt for, whoever wrote it, so a device on
   two servers carries edits between them. An ack from A says nothing about B. A refused operation
   is parked with its reason and does not hold up the others.
4. A server that lost receipts starts a new generation, and devices send it what it misses.

The full log is kept. Pruning a tombstone, an old move or a losing write is unsafe, because an
offline device can still bring an older operation.

Presence (who is on which page and block) travels on the live stream and never enters history.

## Following a Server

The desktop app runs the same server, on loopback and under one local account, and lists it first in
Settings > Server as **This Device**. It cannot be removed. The app calls it as it calls any other
server, with a token that lasts until the app quits (`Server::sign_in_app`), so people, devices,
invites, admins and sync are one implementation. Two things differ:

- Its graphs are the ones shared from the device. It keeps their sealed changes and files in `shared`
  in the data folder, and relays only the graph the app has open (`Server::open_graph`).
- It is reached from outside only while a graph is shared, through the tunnel. Share links name the
  tunnel's address.

Each graph has one owner account on this server and is end-to-end encrypted: it lives at
`graphs/<id>/relay.db`, a log of sealed, signed operations the server cannot open, with sealed
files in `graphs/<id>/sealed/` under locators only members can compute. Owners and editors can
push. Viewers receive changes without uploading. The server numbers each accepted operation once,
checks its device signature and refuses anything unsealed; it cannot check the operations
themselves, so members' devices do. See [End-to-End Encryption](#end-to-end-encryption).

Who may open a graph is a list its owner signs. The server enforces it, and cannot change it: every
member's app checks the signature and refuses an older list than one it has seen.

A folder from before end-to-end encryption still holds a plaintext `graph.db`. The server no
longer opens it: the graph starts an empty log under a new generation, and members' devices upload
their copies again, sealed. Delete the old `graph.db` once they have.

The sync service returns the authenticated account and the log's generation in
`kastalia-account` and `kastalia-generation` response metadata on Hello, and
`kastalia-encryption: sealed` for an encrypted graph. A copied or restored `relay.db` takes a new
generation. The replica checks
them before using its cursor. If the database identity changes or the receipt log
moves backwards on the same graph and account, or gave the number of the last operation
the replica received to another one, the replica clears that link's
receipts and refusals, reads from zero and offers any missing originals. Other
links keep their progress. Conflicting operation identities still stop the affected
link. Peer and agent names are display labels only.

A healthy stream checks the role and receipt head every 30 seconds. Due work retries
locally every five seconds. File transfers run separately from log traffic, in parts of
8 MiB, each of which gets 30 seconds plus one second per 64 KiB. An upload that was cut off goes on
where it stopped. A proxy in front of the server must let request bodies of 9 MB through. Unfinished
files count towards the owner's storage.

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

A file goes up before the operation that attaches it. A missing file holds back that operation on
that link and never turns into a detach. Files already freed before a graph gains its first link do
not reach that server.

## End-to-End Encryption

Every graph that syncs is end-to-end encrypted, with no opt-out, also one shared from this device,
whose app runs a server like any other. Servers store
and relay sealed envelopes and blobs, check roles and signatures, and never hold a graph key.
The local `graph.db` stays plaintext and relies on disk encryption, and keeps the graph keys it
holds. `kastalia-crypto` holds the primitives and pins their formats with test vectors; the
replica's side is `kastalia-engine::sync::sealed`, the server's `kastalia-server` relay.

Adding a device proves a shared code with CPace over ristretto255. Part of the code finds the new device
through the server. The other part is a secret the server never sees.

- **Account key.** Random, made on the first device, for one server. It opens graph keys sealed to it
  (X-Wing: X25519 with ML-KEM-768) and signs enrollments and member lists (Ed25519 with ML-DSA-65;
  both signatures must hold). Devices keep it in the OS keychain. The server stores one copy, locked
  with the [Recovery Phrase](sync-and-encryption.md#keys). A device also has a key of its own, which signs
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
