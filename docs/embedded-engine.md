# Embedded Engine and Hosting From the Desktop

Status: hosting from the desktop is implemented in a first version (see
[Implemented So Far](#implemented-so-far)); the rest is design. [sync.md](sync.md) decides the sync model,
[server-deployment.md](server-deployment.md) the standalone server, and
[collaboration.md](collaboration.md) remote graphs, live editing and links. This document decides
how the desktop app and the server share one engine, and how a person shares a graph straight
from their own computer, the way a game host lets friends join a session, without running a
server.

## Decision

- **One engine, two shells.** A new `kastalia-engine` crate holds everything that is not a window
  or a listener: the library of graphs, each graph's workspace, the op log, the sync client, the
  sequencer, authentication of peers, and the permission model. The desktop app is a thin GPUI
  layer over it, and `kastalia-server` is a thin headless binary over it.
- **The edit path stays in-process.** The GUI calls the engine as a Rust library on the same
  thread it does today. There is no socket, no serialization and no task hop between a keystroke
  and the repaint. Sync, sequencing for peers and fan-out run on background tasks that observe
  committed changes, so they can never slow typing down, and benchmarks gate that.
- **Any desktop can host.** "Share From This PC" makes the app the sequencer for that graph and
  exposes the same sync API that `kastalia-server` serves, to peers only. Others join with an
  invite and get a remote graph in their library, with a full local replica.
- **Peers connect by key, not by address.** The transport is iroh (QUIC, MIT or Apache-2.0,
  1.0 since June 2026): it dials a host by its public key, connects directly on a LAN or through
  NAT hole punching, and falls back to a relay. The relay only forwards encrypted traffic.
- **Invites are a second way to sign in**, next to OIDC and local accounts, and map to the same
  per-graph roles: Owner, Editor, Viewer.
- **A hosted graph can move.** It can be promoted to a `kastalia-server` with its full history, or
  handed to another peer as host, because every up-to-date replica holds the sequenced log.

## Crates

Today the GUI depends on `kastalia-runtime`, whose `Workspace` composes harmos managed state with
the SQLite store and the blob store for one graph. That boundary is already right: the GUI never
touches storage directly. The engine grows from it:

| Crate | Owns | Used by |
| --- | --- | --- |
| `kastalia-runtime` | One graph's `Workspace`: harmos state, the store, the blob store, undo. Unchanged | The engine |
| `kastalia-sync` | The replica side of sync: outbox, pull, `Subscribe`, rebase of pending operations, blob fetching | The engine |
| `kastalia-engine` (new) | The `Engine`: the graph library and registry, opening and closing workspaces, attaching sync to remote graphs, the `Sequencer` for graphs it hosts, the sync service implementation, peer and account authentication, the permission model (`Policy`), audit | The desktop app, `kastalia-server`, `kastalia-mcp`, tests |
| `kastalia-transport` (new) | Carrying the sync service: TCP with gRPC and gRPC-Web for servers, iroh for peers. No graph logic | The engine's hosts and clients |
| `kastalia-server` | Configuration, listeners, health, metrics, backups, the CLI. No sync logic of its own | Deployments |
| `kastalia-gui` | Views and view state over an `Engine` handle | The desktop app |

The sync service (`Push`, `Pull`, `Subscribe`, `Snapshots`, `Blobs`, `Graphs`) is written once, in
the engine, against two traits: a `SequencedLog` that assigns sequence numbers and stores
operations, and a `Policy` that decides who may do what. The server and the desktop differ only
in which implementations they plug in:

| | `kastalia-server` | A desktop that hosts |
| --- | --- | --- |
| `SequencedLog` | A log-only `log.db` per graph, because the server need not materialize graphs (and cannot for E2EE ones) | The host's own `graph.db`: its change log already has a nullable `server_seq`, so sequencing a change is filling that column in the transaction that logs it |
| `Policy` | Access lists, organizations and server roles from `control.db` | The graph's access list kept in its own `graph.db`, with the host as owner. No organizations |
| Who signs in | OIDC or local accounts | Invite keys (and, later, OIDC accounts if the host wants) |
| Transport | TCP: gRPC and gRPC-Web | iroh |

This is one engine with one set of tests. The convergence harness that replays shuffled
concurrent histories (sync.md, Phase 1) runs against both `SequencedLog` implementations.

## The Edit Path and Speed

Speed is the product, so the embedded design has to cost nothing on the paths people feel:

- **Edits.** The GUI calls `Engine::graph(id).apply(edit)`, which is today's `Workspace::apply`:
  harmos checks and commits the transaction, the in-memory graph changes, the store logs it, and
  the GUI repaints. The engine adds no lock, channel or allocation to that call.
- **Sync observes, it does not intercept.** `Workspace` already reads committed history from
  harmos by position. The sync client and the sequencer read the same feed on a background task
  and push or fan out from there. A slow network or a slow peer fills the outbox, never the edit
  path.
- **Remote operations** are applied by the background task as a harmos transaction under a
  remote principal, so they never enter local undo, and the GUI is notified to repaint the pages
  they touched, as it already is for its own edits.
- **Hosting** adds one integer per change (the sequence number) inside a transaction that
  already happens, and fan-out happens after commit.
- **Benchmarks.** The existing desktop benchmarks keep running against the engine unchanged, and
  gain variants that run the same edits with sync attached to a busy remote graph and with the
  graph hosted for three connected peers. The gate: those variants stay within 5% of the local
  baseline on edit latency, and the local baseline itself does not regress. `server:bench`
  covers the sequencer and fan-out.

## Hosting From the Desktop

### Sharing and Joining

1. The owner chooses "Share From This PC" on a local graph. The app becomes the graph's host:
   its iroh endpoint starts (if it is not already running for another hosted graph), the graph
   gets a sequence space, and the existing change log is sequenced from 1.
2. The owner creates an invite with a role (viewer or editor), an expiry and a number of uses:

   ```
   kastalia://join/<host endpoint id>/<graph id>?role=editor&relay=<relay url>#k=<secret>
   ```

   The endpoint id is the host's public key. The secret is in the fragment, so it is never sent to
   any server even when the link travels as `https` through a landing page.
3. The joiner opens the invite. Their app dials the host by key (directly on the same LAN,
   through hole punching across the internet, or through the relay), proves the secret inside the
   encrypted connection, and is granted the role for their device key. They pick a library
   folder, receive a snapshot and the log, and from then on the graph is an ordinary remote graph
   in their library (collaboration.md), with live editing while both are online.

### Identity and Roles

- Each installation has an ed25519 device key in its app state, which is also its iroh endpoint
  id. A peer's identity on a hosted graph is that key plus a display name they choose.
- The host's access list holds device keys with roles, next to the invite each one came from. The
  owner sees "Ana (laptop), editor, joined through the invite of 13 December" and can change the
  role, remove the device, or revoke the invite and everyone it added.
- Names are self-declared, so the sharing panel marks peers as "Joined by invite" rather than as
  verified accounts. A peer who signs in with the same OIDC account on a server later can be
  linked to their device keys.
- Roles are enforced on the envelope, as on the server: a viewer's device cannot push.

### When the Host Is Offline

The host is the sequencer, so new operations from peers are acknowledged only while it is
online. Everyone keeps working offline against their replica, and the outboxes drain when the
host returns, with the conflict rules of sync.md. Each peer's window shows "Waiting for Dana's
PC" instead of "Offline". This is the honest limit of hosting from a desktop, and the reason to
offer moving the graph:

- **Promote to a server.** The owner chooses "Move to Server", signs in to a `kastalia-server`,
  and the host uploads its snapshot and the full sequenced log, keeping the sequence numbers. The
  host then tells every peer the graph's new remote. Peers who joined by invite keep their roles
  on the server as invite identities until they link an account.
- **Hand over hosting.** The owner picks another peer whose replica is up to date. That peer
  already holds every sequenced operation, so it continues the sequence from the last number, and
  the old host becomes a peer. The handover is an operation in the log, so every replica agrees on
  who hosts from which sequence number on.

### Security

- Only invited devices can open a sync connection. Anyone else who dials the endpoint is refused
  after the handshake, and repeated failures are rate-limited.
- Traffic is end-to-end encrypted by QUIC between the two device keys, so a relay sees only
  ciphertext and connection metadata (IP addresses, timing, volume).
- An invite secret can be single-use, and expires by default after 7 days. Revoking an invite
  stops further joins.
- The host serves only the graphs it shares, only to the devices on each graph's list. The rest of
  the library is never reachable.

## Relays

iroh connects most pairs of devices directly, and uses a relay when a direct path fails or while
it is being set up. Kastalia lets each user, and each deployment, choose:

| Option | Fit |
| --- | --- |
| n0's public relays | Free and need no setup, but rate-limited, with no uptime guarantee, and described by n0 as for development and hobby use. They also see connection metadata. Fine as the default for someone trying hosting at home |
| A self-hosted relay | `iroh-relay` is open source. `kastalia-server relay` embeds it, so the same public image can run as a relay, alone or next to the sync service. An organization points its desktops at it in settings or through its server's `/.well-known/kastalia` |
| n0's managed relays | Dedicated relays operated by n0, for a deployment that wants a relay without running one |

The default is n0's public relays, with a setting that takes a list of relay URLs, so Kastalia
stays usable out of the box and independent of any one operator. A relay needs HTTPS for relayed
traffic and, for the best hole-punching rates, UDP for address discovery, so a platform without
public UDP can run a relay that relays but discovers less.

## Settings

Not every setting belongs to the server. Editors, IDEs and self-hosted apps (VS Code, Zed,
Grafana, Gitea, Mattermost) settle on the same split, and Kastalia follows it: a setting lives
where its effect lives.

| Scope | Examples | Where it lives | Who edits it |
| --- | --- | --- | --- |
| **Personal preferences** | Theme, text zoom, keybindings, sidebar layout, recent pages, the graph to open on start | The desktop's `settings.toml`, per installation. Later, optionally synced per account | The person, in the Settings dialog, applied instantly and offline |
| **Graph settings** | The graph's name, default page, journal options, sharing and link options | Inside the graph (`graph.db`), as operations, so they sync and appear in history | The owner (or editors, where a setting allows), in the graph's settings |
| **Instance settings** | Library folder, blob store and bucket, sync and hosting, relays, auth mode and provider, retention, compliance, limits | The engine, through one typed schema shared by the desktop and `kastalia-server` | The desktop Settings dialog through the engine API, or a server's administrator |

**One schema, layered.** Instance settings are a single typed structure in `kastalia-engine`,
with documentation for every key, resolved in this order, later winning:

1. built-in defaults,
2. the config file (`config.toml` in the app's data folder, or `/data/config.toml` on a server),
3. environment variables (`KASTALIA_<SECTION>_<KEY>`, for example `KASTALIA_AUTH_MODE=oidc`),
   with `_FILE` variants for secrets, which is how a container is configured,
4. on a server, overrides an administrator saves from the app, stored in `control.db` and audited.

The Settings dialog never writes files itself: it calls the engine, which validates and saves the
setting in the right layer. A value fixed by an environment variable shows as locked, with the
variable's name, so nobody wonders why a change does not stick. `kastalia-server config show`
prints the resolved settings and where each one came from.

Personal preferences deliberately stay out of the engine and the server. They must apply in the
same frame, work offline, and differ between a person's laptop and desktop, and a server
administrator has no business setting someone's theme.

**What changes for the current files.**

- `settings.toml` keeps the personal preferences it holds today (theme, hidden navigation,
  recent pages, right sidebar, zoom, keybindings, the graph to open). Its `library` key moves to
  the engine's `config.toml`, because it decides where graphs live, and the engine reads the old
  key once and migrates it.
- `graphs.toml` (the registry) becomes engine state: the engine owns the list of graphs, their
  folders and remotes. The file and its format can stay as they are, read and written only by the
  engine, and remote secrets stay in the OS keychain.
- New instance settings (sync, hosting, relays) go into `config.toml` from the start.

## What Changes in the Current Desktop Code

The desktop code is being written in the MVP thread, so these are its changes to plan, in order:

1. Add `kastalia-engine` with an `Engine` that owns the registry and the open `Workspace`s, and
   move the graph list, open, close and import entry points from the GUI into it. The GUI keeps
   all view state and holds an `Engine` handle. No behaviour changes, and the benchmarks must not
   move.
2. Move the device id out of `graph.db` into the engine's per-installation state as an ed25519
   key (sync.md, Phase 0, item 1).
3. The registry's `remote` grows a kind: a server URL with an account, or a peer host with its
   endpoint id. Its `auth` becomes `oidc`, `local` or `invite` instead of `password`.
4. Instance settings move behind the engine as described under Settings: the `library` key leaves
   `settings.toml` for `config.toml`, the registry becomes engine state, and the Settings dialog
   gains a Sharing page (relays, whether this PC may host) backed by the engine.

The `Edit` model, harmos usage, storage schema and the rule that every change is an `Edit`
committed through the workspace stay as they are.

## Phasing

These fit into the phases of sync.md:

- **Phase 1:** the engine split with the benchmark gate, `SequencedLog` with both
  implementations, and sync between one user's devices through a server.
- **Phase 2** (real time) adds hosting from the desktop: the iroh transport, invites, the access
  list in `graph.db`, LAN and internet joining, relay settings, and `kastalia-server relay`.
  Hosting depends on `Subscribe` and Loro text, because people who join a session expect to type
  together.
- **Phase 3:** promote to a server, hand over hosting, and linking invite identities to accounts.

## Implemented So Far

Hosting from the desktop came ahead of the server, on the same op log:

- **Sequencing.** A hosted graph's store is its own sequencer: `start_hosting` numbers the
  existing log from 1 in `seq` order, and every later commit fills `server_seq` in the same
  transaction. Remote operations are logged with their original envelopes (device, counter,
  clock, actor) and are idempotent on `(device, counter)`.
- **Replicas.** A joiner receives a snapshot (sequence 0) and the log, adopts the host's graph
  id, and keeps unsent operations as rows with `server_seq IS NULL`. Remote operations commit
  through the workspace under the `sync` principal, so they never enter anyone's undo. Field
  writes are last writer wins in sequence order with pending local writes on top; when local
  structural changes are pending, the replica replays the log in sequence order and commits the
  difference as one `rebase` edit, so every replica converges (property-tested over shuffled
  concurrent histories, cycles included).
- **Transport.** `kastalia-transport` runs gRPC (`kastalia.sync.v1.SyncService`) over iroh QUIC
  streams dialled by public key, with n0 relays and DNS lookup by default. The protocol keeps to
  unary calls and one server stream, as gRPC-Web needs.
- **Access.** `peers` and `invites` tables in `graph.db`; invites hold only the SHA-256 of their
  secret, expire after 7 days by default and can be single use. Viewers cannot push; pushed
  operations are attributed to `peer:<name>`.
- **App.** File > Join Shared Graph…, the Share dialog's Share From This PC (people, roles,
  invites, revoke, Stop Sharing), a status line in the top bar ("Shared · 2 Others Here",
  "Waiting for Dana's PC"), and peers' cursors through the agents' presence. The device key is
  `device.key` in the app's data folder.

Known limits of this first version:

- Hosting runs only while the app is open; promote to a server and hand over hosting are not
  built.
- Block text is last writer wins per block until Loro text lands, so two people typing in the
  same block keep the later commit, and a remote edit to the block being typed in is overwritten
  when the local edit commits.
- The host trusts the device id inside pushed envelopes from an admitted peer; a malicious editor
  could write under another device's id. Envelopes should be bound to the caller's key.
- A viewer's local edits are refused in the app; the operation log could still hold unsent rows
  written by other tools, which the host refuses.
- Agent Activity undo does not cover a peer's changes, which arrive under `sync`.
- `meta.device_id` still lives in the graph file; the transport identity is per installation.

## Open Questions

1. **Default relay.** Recommendation: n0's public relays by default, so hosting works with no
   setup, and organizations point at their own.
2. **Hosting availability.** Should a hosting PC keep sharing in the background when the window is
   closed (a tray icon), or only while the app is open? Recommendation: only while open at first,
   since that is what people expect from "hosting a session".
