# History, Versions and Audit

Status: design. Nothing here is implemented. This document decides how people see and restore
earlier states of a graph, how they name versions, and how an organization gets a tamper-evident
audit trail it can hand to an auditor. It builds on the operation log of
[storage.md](storage.md#changes) and [sync.md](sync.md), the server of
[server-deployment.md](server-deployment.md), and the engine of
[embedded-engine.md](embedded-engine.md). It applies to any deployment.

## Decision

- **The operation log is the history.** Every committed edit already lands in `changes` as
  field-level operations with actor, device, time and clock. History, diffs, restore and named
  versions are views over that log plus periodic checkpoints. There is no second store and no
  git.
- **Restoring is editing.** Restoring a block, a page or the whole graph to an earlier point
  commits the forward operations that put the changed fields back, as one `Edit`. It enters the
  undo history, syncs, and is attributed like any other edit, so a restore can itself be undone.
- **A named version is a marker in the log**, not a copy: a name, a message, an author and the
  position in the sequence it stands for. Comparing and rolling back materialize states from the
  nearest checkpoint on demand.
- **History is compacted by default.** Full detail for 30 days, then merged into sessions, then
  only checkpoints and named versions after a year, so a graph stays small. Sync and undo keep
  everything they need. Named versions are always kept.
- **Compliance is an optional feature, off by default** (decided 2026-12-13), for organizations
  that need it. When an instance turns it on, the server keeps a hash chain over every sequenced
  operation and every audit event, signs its head periodically, and replicas verify it as they
  pull, so history cannot be rewritten without every replica noticing. It also adds retention
  policies, legal holds and an export an auditor can verify offline.
- **A basic access log is always on**, kept 90 days: sign-ins, shares, role changes, links,
  ownership transfers and every read under the `org-reader` role, because members are promised
  that such reads are visible. Erasure is always available, because privacy law does not depend
  on a feature flag.
- **Out of scope:** branches, merge requests and git mirrors. Audit compliance is the goal
  (decided 2026-12-13). Branches are sketched at the end as a future option.

## History

### What a Person Sees

- **Block history.** From a block's menu: every change to its text, properties, position and
  attachments, newest first, each with who (person, device or agent), when, and a diff. "Restore
  This Version" puts the block back as it was at that entry.
- **Page history.** A timeline of the page and everything under it, grouped into sessions (one
  actor's changes with no gap over five minutes), with a structural diff: blocks added, removed,
  moved and edited, and property changes. A slider or the timeline picks a point in time, the
  page renders as it was then (read-only), and "Restore Page to This Point" brings it back.
- **Graph history.** The same timeline for the whole graph, filterable by actor, page and kind of
  change. This is also where an owner reviews and reverts what an agent did (collaboration.md,
  "Conflict UX").
- **Deleted items.** A list of deleted pages and blocks with who deleted them and when, each with
  "Restore". This uses the existing tombstones and `undelete`.

### How It Works

- A node's history is the rows of `changes` for that node, in sequence order. A new index on
  `changes(node, seq)` makes that a range read. Rows from one commit share a `batch`, so the UI
  shows one entry per commit.
- Operations carry only new values. The value before an operation is the value of the previous
  operation on the same field of the same node, which the same index finds. A field's first
  operation is its `create`.
- A **text diff** is computed when shown, word by word with a permissive diff crate such as
  `similar` (MIT or Apache-2.0). A **structural diff** of a page compares the trees at two points
  by node id: created, deleted, moved (parent or order key changed), edited.
- **The state at a point in time** is the nearest checkpoint before it plus the operations after
  the checkpoint, replayed with the same deterministic rules sync uses. A checkpoint is a
  compressed snapshot of the graph tagged with the position it stands for. Checkpoints are written
  every 10,000 operations and at every named version, on a background task.
- From Phase 2 a block's text is a Loro document, which keeps its own history. Text at a point in
  time can come from Loro directly, which is faster than replaying text operations, as long as
  that part of its history has not been trimmed.
- **Restore** compares the current state with the target state for the chosen scope and builds an
  `Edit::Patch` of the operations that differ, the same kind of patch undo already uses. Nodes
  deleted since the target point come back through `undelete`. Nodes created since are deleted.
  The patch goes through the workspace like every other edit.
- Positions: a local graph uses its local `seq`. A remote graph uses `server_seq` for everything
  that is sequenced, which is the same on every replica, and shows pending local changes after
  it.

## Named Versions

A named version marks a state of the whole graph or of one page:

| Field | Meaning |
| --- | --- |
| `id` | UUIDv7 |
| `scope` | The graph, or a page id |
| `name`, `message` | Set by the author, such as "Q4 Review Sent to Client" |
| `author`, `created` | Who and when |
| `position` | The sequence position it stands for |
| `checkpoint` | The checkpoint written for it, so opening it never replays from far back |

- Creating one is an operation (`version`) in the log, so it syncs, appears in history and in the
  audit trail, and on a remote graph its position is fixed by the server's order. Local changes
  still in the outbox are sequenced before it, so the version includes everything its author
  saw.
- **Open** shows the graph or page as it was, read-only.
- **Compare** diffs two versions, or a version and now, with the structural and text diffs above.
- **Roll back** restores the scope to the version, as one restore edit. Nothing after the version
  is lost: the rolled-back changes stay in the log and can be restored in turn.
- Named versions are never thinned by retention. Deleting one is an owner action, audited, and
  blocked under a legal hold.
- Who can create them: editors. Who can delete them: the graph's owner.

## Audit Log

Everything in this section except the basic access log needs the compliance feature:

```toml
[compliance]
enabled = true          # KASTALIA_COMPLIANCE_ENABLED=true
```

It is an instance setting (embedded-engine.md, "Settings"), so a server sets it in its config file
or environment. It can be turned on at any time: the chain starts at the sequence number where it
was enabled, and earlier history is covered by one signed checkpoint of the state at that point.
Turning it off needs an operator, is itself recorded, and ends the chain without deleting it.

### What Is Recorded

Two streams, both on the server:

1. **Content changes:** every sequenced operation, with its actor, device, client clock,
   server-received time and sequence number. This is the operation log itself.
2. **Access and administration events,** in `control.db`: sign-ins and device registrations,
   shares, role changes, links created, used and revoked, ownership transfers, policy changes,
   reads by `org-reader` with their stated reason, restores and rollbacks, version creation and
   deletion, exports, retention runs, erasures and legal holds.

A local graph that never syncs has the first stream on its own device. It is history, not audit:
its owner controls the file and can rewrite it. Compliance needs a server.

### Tamper Evidence

- **Hash chain.** When the server sequences an operation, it stores
  `chain = SHA-256(previous chain || seq || op_id || actor || device || received_at || SHA-256(payload))`.
  Audit events get their own chain in `control.db` the same way. Changing, removing or reordering
  any entry breaks every chain value after it.
- **Signed heads.** Every hour, and whenever a named version is created, the server signs the
  current chain head of each changed graph and of the audit stream with its ed25519 key, and
  stores the signature. A deployment can also write the signed heads to a bucket with object lock
  (WORM), or have them timestamped by an RFC 3161 timestamp authority, so even the server's
  operator cannot replace them later.
- **Replicas verify.** The sync client recomputes the chain for every operation it pulls and
  checks the signed heads it receives. A server that rewrote history would be caught by the next
  device that syncs, which shows "This graph's history on the server changed" and refuses to
  apply the rewritten tail.
- **Payload hashes** make the chain work for E2EE graphs too: the server chains the ciphertext's
  hash, and clients check it against the ciphertext they decrypt.

### Export

`kastalia-server audit export --graph <id> | --organization <id> --from <date> --to <date>`
writes JSON Lines (one entry per operation or event, with its chain value), the signed heads that
cover the range, and the server's public key. `kastalia-server audit verify <export>` checks an
export offline, with no access to the server, so an auditor can verify what they were given. Without the
compliance feature, owners can still export a graph's retained history, but without chain values
or signatures. An
export is itself an audit event. Owners can export their own graphs from the app. Organization
exports need the `org-admin` role, and include content only for graphs the caller can read.

## Retention

Without the compliance feature, compaction runs with fixed defaults that an instance can change in
its settings. With it, retention is set per organization, with a per-graph override that can only
be stricter:

| Setting | Default | With compliance | Meaning |
| --- | --- | --- | --- |
| Fine-grained history | 30 days | Organization policy | After this period, consecutive changes by one actor to one field within a session are merged into the session's final value |
| Content history | 1 year | Organization policy, up to forever | After this period, operations older than the oldest kept checkpoint lose their payloads; checkpoints thin to one a month; named versions stay |
| Access log | 90 days | Organization policy, for example 10 years | How long access and administration events are kept |
| Legal hold | Not available | Off until set | While on, nothing in scope is thinned, purged or erased, and versions cannot be deleted |

Compaction never removes what sync needs: the server keeps every operation after the oldest
checkpoint that a registered device still needs (sync.md, "Server storage"), and a device's
local undo history is per session and unaffected.

- **Thinning keeps the chain**, when compliance is on. When payloads are dropped or merged, the chain entries stay, with
  the payload hash, so the chain still verifies. The export marks those entries as compacted.
- **Replicas thin on their own schedule.** A device may keep, for example, 90 days of
  fine-grained history locally and fetch older history from the server when someone scrolls back.
  Checkpoints and named versions are always fetchable.
- Retention runs are audit events, with counts of what they removed.

## Interactions

- **Soft deletes.** A delete is a tombstone operation. The deleted content stays in the log and
  in checkpoints until retention thins it, which is what lets "Deleted Items" restore it.
- **Erasure.** A right-to-erasure request needs content gone, not tombstoned. An erasure, run by
  the owner or an `org-admin`, replaces the payloads of every operation, checkpoint entry and
  version state that holds the named node's content with a redaction marker, and removes its
  blobs. The chain stays valid because it covers payload hashes, and the erasure itself is an
  audit event naming who, what and why. Replicas apply the erasure when they sync. A legal hold
  blocks erasure until it is lifted.
- **Blob collection.** A blob stays while any live row, retained operation, checkpoint or named
  version references it, or while a legal hold covers its graph. Collection is an audit event.
- **E2EE.** The server sees envelopes and payload hashes only, so for an encrypted graph the
  server's audit says who changed the graph when and by how much, but not what. History, diffs,
  restore and versions all run on clients, which hold the keys. Server-side thinning can only drop
  whole payloads, never merge them, because it cannot read them. An organization that needs
  content in audit exports chooses the escrowed E2EE setting (server-deployment.md) or no E2EE.

## Local and Server

| Capability | Runs on |
| --- | --- |
| Block, page and graph history, diffs, point-in-time view | The device, from its replica, offline included |
| Restore and roll back | The device, as an edit that syncs |
| Checkpoints | The device for its own use, and the server for bootstrapping and old history |
| Named versions | Created anywhere as an operation; checkpoints for them on both |
| Hash chain and signed heads (compliance) | The server; verified by every replica |
| Access and administration audit | The server |
| Compaction, retention policies and legal hold (compliance), erasure | Set and enforced on the server, applied by replicas |
| Compliance export and verification | The server's CLI and the app (for one's own graphs) |

## Speed and Size

**Edit path.** Nothing here runs on the edit path except maintaining the new `changes(node, seq)`
index, which is one more B-tree insert per operation in a transaction that already happens.
Checkpoints, chain verification and history queries run on background tasks or on demand. The
desktop edit benchmarks gate the index: no more than 3% on edit latency.

**New benchmarks**, with gates:

| Benchmark | Target |
| --- | --- |
| Block history with 1,000 entries | Under 10 ms |
| Page history and structural diff, 10,000 operations | Under 50 ms |
| Materialize a graph of 100,000 blocks at a named version | Under 1 s |
| Build and apply a page restore of 1,000 changed fields | Under 50 ms |
| Pull with chain verification | Within 10% of pull without it |

**Storage.** A typical operation is 150 to 400 bytes with its row, and committed edits, not
keystrokes, produce operations, so a heavy writer adds a few hundred kilobytes a day. Phase 2's
Loro text updates are more frequent but small, and session thinning merges them. Checkpoints are
compressed snapshots, roughly the size of the graph file divided by five, written every 10,000
operations, with old ones thinned to one per day and then one per month. The chain adds 32 bytes
per operation on the server. A graph with a year of heavy use stays in the tens to low hundreds
of megabytes before thinning. With the default compaction, a graph's history settles at roughly
its own size plus monthly checkpoints, whatever its age. The compliance feature is the only thing
that keeps the log growing with time, which is why it is opt-in.

## Phasing

- **Now, with no sync:** the `changes(node, seq)` index, block and page history, diffs, restore,
  deleted items, local checkpoints and named versions. All local, so they help single users
  immediately.
- **Phase 1:** checkpoints on the server for bootstrapping and old history, history fetched on
  demand by replicas, and default compaction on the server and on devices.
- **Phase 3:** the basic access log and erasure; then the compliance feature: the hash chain,
  signed heads, replica verification, retention policies, legal hold, export and verify.
- **Phase 4:** the E2EE interactions above.

## Future Option: Branches

Branches and merge requests are not planned. If they are ever wanted, the log supports them
without a new model: a branch is a new graph created from a named version's checkpoint that
remembers its origin, edits on it are ordinary operations, and a merge request is the branch's
operations since the fork, replayed onto the original as one reviewed patch with the conflict
rules of sync.md. Nothing in this design blocks that.

## Open Questions

1. **Compaction defaults.** Recommendation: full detail for 30 days, sessions for a year, then
   monthly checkpoints and named versions.
2. **External anchoring.** Should signed heads go to a WORM bucket by default when the deployment
   has a bucket? Recommendation: yes where object lock is available, otherwise only the server's
   signatures.
