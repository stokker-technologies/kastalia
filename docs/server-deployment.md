# Server Deployment

Status: design. Nothing here is implemented. [sync.md](sync.md) decides how graphs sync and what
`syllogos-server` does. This document decides how the server ships and runs: one container image
per release that anyone can deploy, with many users on one volume who each see only the graphs
they may see.
[collaboration.md](collaboration.md) covers the client side: remote graphs as offline replicas,
real-time editing and link sharing. [embedded-engine.md](embedded-engine.md) covers the engine
the server shares with the desktop app, which can also host a graph for peers without a server.

Syllogos is a standalone, open-source product. Nothing in it depends on Stokker infrastructure:
it speaks standard OIDC to any identity provider, owns its permission model, and keeps data on a
local volume or any S3-compatible store. Stokker's own deployments are integrations, described in
the appendix, and the same mechanisms serve any other organization.

## Decision

- Every release publishes a public, multi-arch (`linux/amd64`, `linux/arm64`) image of
  `syllogos-server` to GHCR, built by the release workflow from the same tag as the desktop
  archives, signed and attested.
- One deployment is one container, one persistent volume and, when it has more than one user,
  one OIDC provider. Configuration comes from a TOML file and environment variables, and nothing
  in the image is specific to a platform or a provider.
- The volume holds a control database, one SQLite file per graph and, unless an S3-compatible
  bucket is configured, the blobs. Exactly one server process owns a volume at a time. The volume
  should be block storage, not a network file share.
- Every graph has one owner, who decides who can open and edit it through the graph's access list
  (Owner, Editor, Viewer). Belonging to an organization grants nothing by itself.
- Server-wide rights (operating the deployment, administering an organization, audited reading)
  are Syllogos roles. A deployment maps them from its identity provider's claims in
  configuration, or through a policy webhook. No provider's permission format is built in.
- The server never stores passwords. It signs users in with any OIDC provider, or, for a
  self-hoster without one, with tokens it issues itself.
- The sync protocol works over gRPC-Web as well as native gRPC, so it passes through proxies and
  edges that break native gRPC. The protocol therefore has no bidirectional streams.
- Backups are built in: the server snapshots each SQLite file with the online backup API and
  ships append-only op segments to object storage, and a nightly job restores them to prove it.

## Image and Release Pipeline

**Image.** A multi-stage `Dockerfile` in `crates/syllogos-server/`:

1. A builder stage on the pinned Rust toolchain runs `cargo build --locked --release -p
   syllogos-server`. The server never depends on `syllogos-gui`, so the image pulls in no GPUI,
   font or windowing libraries.
2. The runtime stage is `gcr.io/distroless/cc-debian12:nonroot` (glibc, CA certificates, no
   shell), pinned by digest like the harmos docs image. The binary bundles SQLite through
   `rusqlite`'s `bundled` feature, so the runtime needs no system SQLite.
3. It runs as a non-root user, declares `VOLUME /data`, exposes one port (gRPC, gRPC-Web and
   HTTP on the same listener), and carries OCI labels for source, revision, version and licence.
4. The health check is a subcommand, `syllogos-server health`, because distroless has no shell
   or curl.

**Release workflow.** `release.yml` gains an `image` job beside the desktop `build` jobs:

- It builds each architecture on a native runner (`ubuntu-24.04` and `ubuntu-24.04-arm`), not
  under QEMU, because emulated Rust release builds take far longer. A final step merges the two
  digests into one manifest list.
- It pushes `ghcr.io/stokker-technologies/syllogos-server:<version>` and `:<major>.<minor>`
  when the tag is pushed, so the image exists while the GitHub release is still a draft.
  `:latest` moves only when the release is published (`release: published`), so publishing stays
  the one deliberate step, as it is for the desktop archives.
- It signs the manifest with keyless cosign and attaches build provenance and an SBOM with
  `actions/attest-build-provenance`, so a deployment can verify the image came from this
  workflow.
- The job needs `packages: write` and `id-token: write`. The rest of the workflow keeps
  `contents: read`.
- The release notes from git-cliff gain an "Image" line with the pull command and digest.

**Visibility.** The package is public, so anyone pulls it with no credential. GHCR creates a new
package as private, so it is switched to public once, in the package settings, after the first
push. Deployments should pin the digest rather than a tag, so that an upgrade is a deliberate
change in their own configuration.

**Nightly and pull requests.** The nightly workflow builds the image from `dev` and pushes
`:nightly`, then runs the smoke test and the restore drill below. Pull requests that touch
`crates/syllogos-server/`, `crates/syllogos-protocol/` or the `Dockerfile` build the image for
`amd64` without pushing, so a broken `Dockerfile` is caught before release.

**Mise tasks.** `image:build` (local build with the host's architecture), `image:smoke` (start
the container on a temporary volume, wait for `health`, push and pull a few operations with a
token, stop it gracefully, start it again and check that the log survived), and `server:bench`
for the server benchmarks below.

**Compatibility.** The server advertises its protocol version range at
`/.well-known/syllogos`. A client outside the range says "Update Syllogos to sync this graph"
instead of failing. A server release supports at least the previous minor version of the client,
so a deployment can upgrade the server first and the desktops over the following days. The
desktop release and the image share one version number, which makes the support matrix obvious.

## Deployment Shape

```
HTTP edge or reverse proxy (TLS) -> syllogos-server (1 replica) -> /data (block volume)
                                            |                     \-> S3-compatible bucket (optional: blobs, backups)
                                            \-> OIDC provider (optional)
```

- **Configuration** comes from `/data/config.toml` (or `--config`), overridden by `SYLLOGOS_*`
  environment variables, with secrets readable from files so that any platform's secret mounts
  work. The repository documents every key, and `syllogos-server config check` validates a file.
  The schema is the engine's instance settings, shared with the desktop app
  ([embedded-engine.md](embedded-engine.md#settings)).
- **Transport.** Native gRPC needs HTTP/2 end to end, including trailers. Some hosted edges and
  CDNs strip trailers or downgrade to HTTP/1.1, so the server also serves gRPC-Web on the same
  port (`tonic-web`), which carries status in the body and works through any HTTP proxy. The
  desktop client tries native gRPC and falls back to gRPC-Web, and a deployment can force either
  in `/.well-known/syllogos`. Because gRPC-Web has no client-to-server streaming, `Subscribe` is
  a server stream, and pushes and presence are unary calls on the same connection.
- **Path prefix.** The server can live under a path (`base_path = "/syllogos"`) behind a proxy
  that serves several products on one host. Clients keep the prefix in the server URL and
  prepend it to every call, which works for gRPC-Web and for native gRPC through a proxy that
  strips the prefix.
- **Long-lived streams** need the proxy's idle timeout above the server's keepalive interval
  (20 seconds by default).
- **Health and metrics.** `/healthz` (process up), `/readyz` (control database open, migrations
  done, volume lease held) and `/metrics` (Prometheus: connected devices, ops per second, push
  latency, per-graph log size, backup age). Logs are JSON on stdout.
- **Shutdown.** On `SIGTERM` it stops accepting pushes, ends open streams with a reconnect hint,
  checkpoints every open WAL and releases the volume lease, within the platform's grace period.
  Clients are offline for the seconds a redeploy takes, and push their outbox when it is back.
- **Examples.** The repository ships a Compose file in `deploy/` (the server, a volume, and
  optionally MinIO and an OIDC provider) and documents the requirements for any other platform:
  one replica, a persistent volume, no overlap between old and new containers on redeploy.

## Volume Layout

```
/data/
  config.toml                 optional, environment variables override it
  server.lock                 the volume lease: instance id, host, heartbeat
  control.db                  users, organizations, graphs, grants, links, devices, tokens, audit
  graphs/<graph-id>/log.db    one graph's op log and snapshots (sync.md, "Server storage")
  blobs/<tenant-id>/<aa>/<hash>   blob bytes, when no bucket is configured
  backups/                    local staging for backup uploads, emptied after upload
```

- Graph files live under the graph id, not under a user, because graphs can be shared and change
  owner. The control database maps users to graphs.
- Blobs are deduplicated within a tenant (the graph's home organization, or its owner when there
  is none), never across tenants. A global store would let one tenant confirm that another holds
  a given file, and would make deleting a tenant's data a reference-counting job across everyone.
- With a bucket configured (any S3-compatible store: AWS S3, MinIO, Cloudflare R2, a platform's
  buckets), blobs and backups go to the bucket (`<prefix>/blobs/<tenant-id>/...`) and clients
  upload and download through presigned URLs, as sync.md describes. The volume then holds only
  SQLite files, which keeps it small and its snapshots and redeploys fast. This is the
  recommended setup wherever a bucket is available.
- Deleting a graph removes its directory and its grants, and queues its blobs for collection.
  Deleting a tenant removes its blob prefix. Both are audited.

## SQLite on a Shared Volume

SQLite is safe here only under two rules, and the server enforces both.

**One process owns the volume.** WAL mode keeps its index in shared memory, so every connection
to a WAL database must be on the same host, and SQLite's documentation is explicit that WAL does
not work over a network filesystem. Even rollback-journal mode depends on the filesystem's
locks, and NFS and SMB locks are a known source of corruption. So the server never shares a
database with another process:

- The platform runs one replica, and updates stop the old container before starting the new one.
  Many platforms enforce this for services with a volume. Kubernetes needs `Recreate`, not a
  rolling update.
- On start the server takes a lease in `server.lock` (an exclusive lock plus an instance id and a
  heartbeat that it renews). If another live instance holds the lease, the new one stays unready
  and logs why, instead of opening any database. A stale lease is taken over after a timeout.
- Each database opens with `locking_mode=EXCLUSIVE`, so SQLite keeps its WAL index in heap memory
  instead of a shared memory file, and a second process cannot open the file by accident.

**The volume is block storage.** A block volume (EBS, Azure Disk, Google Persistent Disk, Hetzner
Volumes, most platforms' service volumes, a local disk) gives one host a real filesystem with real
`fsync`. A network file share (NFS, EFS, Azure Files, SMB, CephFS) adds latency to every commit
and weakens durability guarantees, even with a single writer. If a platform offers only file
shares, the server still runs (one process, exclusive locking), but the deployment should treat
the backups as its durability and expect slower pushes. The server logs a warning at start when
it detects a network filesystem.

**What this means for scale.** One process sequences every graph on the deployment. That is the
natural model, because each graph needs one sequencer anyway, and a single node should handle a
company-sized deployment comfortably: pushes are small appends batched into one transaction per
burst, and pulls are reads that never block the writer. `server:bench` measures pushes per
second per graph, concurrent subscribed devices and catch-up throughput, and gates regressions
like the desktop benchmarks do. Outgrowing one node has two paths, neither needed now:

- **Shard by graph.** Several nodes, each owning a disjoint set of graphs on its own volume,
  with the control database (or a small Postgres) routing a graph to its node. The per-graph
  file layout already makes a graph a unit that can move.
- **Postgres storage.** sync.md keeps storage behind a trait for this. Postgres would allow
  several stateless server replicas, at the cost of losing per-graph file isolation and the
  simple backup story.

## Permission Model

Syllogos owns its permission model. Rights over one graph are that graph's access list, which its
owner controls. Rights over the deployment and over organizations are a small set of Syllogos
roles, which a deployment assigns from its identity provider. Belonging to an organization grants
nothing on any graph.

### What Others Do

| Product | Per-item roles | Who can be granted | Organization-wide access | Links | Admin limits |
| --- | --- | --- | --- | --- | --- |
| Google Drive | Owner, Editor, Commenter, Viewer | People, Google Groups | "General access": Restricted (default), or everyone in the organization as viewer or editor | The general access setting doubles as the link rule | Admins can forbid sharing outside the domain, and decide whether editors may reshare |
| OneDrive and SharePoint | Owner, Can Edit, Can View (Can Review in Word) | People, Microsoft 365 groups | A "People in your organization" link with a role | Specific people, people in the organization, people with existing access, or anyone; expiry on some | Tenant settings cap the most permissive link type and set default link type and expiry |
| Notion | Full Access, Can Edit, Can Comment, Can View | People, groups, a whole teamspace | Teamspace default access for its members | Invite, or publish to the web | Workspace owners restrict guests and public pages |
| Typst web app | Owner, collaborator (edit or view) | People, a team | Projects in a team workspace are open to the team | A share link to view or edit; people who open it become members and stay members if the link is deleted | Team settings |

The common shape: one owner, an access list of people and groups with a role each, a "general
access" switch that is restricted by default, links that resolve to a role, and an organization
policy that caps how far owners can share. Syllogos follows it.

### Graph Access

- **Owner.** Every graph has exactly one owner, a user. The owner shares, changes roles, creates
  and revokes links, turns on E2EE, transfers ownership, archives and deletes. A graph also has a
  home organization (the one it was created in, or none), whose policy caps its sharing.
- **Access list.** Each entry is a user or a group with a role:

  | Role | Can |
  | --- | --- |
  | Owner | Everything above. Exactly one |
  | Editor | Read, edit, attach files, revert changes. Shares only if the owner turns on "Editors Can Share" (off by default) |
  | Viewer | Read and pin for offline use. Never pushes |

  A Commenter role can join later if comments become a feature. They are out of scope for now.
  Groups are whatever the identity provider puts in the configured groups claim, so a provider's
  groups can be granted without Syllogos managing them.
- **General access.** Restricted by default: only people on the list. The owner can open the graph
  to everyone in its home organization as viewers or as editors, if the organization's policy
  allows it.
- **Links** always need sign-in. A link carries a role and an optional expiry. Opening it adds the
  person to the access list with that role, recorded with the link, so the owner sees who came in
  through which link and can revoke the link alone or together with everyone it added.
  [collaboration.md](collaboration.md#link-sharing) has the details.
- **Leaving.** When an owner leaves, someone with the organization's transfer role can move
  ownership to someone else, as OneDrive hands a departed user's files to their manager. The
  transfer is audited and grants no content access.

One `Policy::check(actor, graph, action)` decides every list, open, push, pull and share, and an
authorization matrix test covers every role, general access setting and server role.

### Organizations and Their Policy

An organization groups users for policy and for general access. It comes from a configured claim
in the identity provider's token (for example `org` or a tenant id), or is created by an operator
on deployments without one. Organization admins set its policy in the app or with
`syllogos-server org set`:

| Setting | Values | Default |
| --- | --- | --- |
| Who graphs may be shared with | Organization members only, or any user of the deployment | Organization members only |
| General access allowed | Off, organization as viewers, organization as editors | Organization as viewers |
| Links | Off, or on with a maximum expiry | On, 90 days at most |
| E2EE | Allowed, escrowed or forbidden (below) | Allowed |

These only narrow what an owner can do. No setting gives anyone access to a graph.

### Server Roles

| Role | Grants |
| --- | --- |
| `user` | Sign in and own graphs. A deployment can require it, so that not everyone the provider knows can use the server |
| `operator` | Users, quotas, backups, settings, and metadata of every graph (name, owner, size, members, last activity). No content |
| `org-admin` | Set one organization's policy, and see metadata of its graphs |
| `org-transfer` | Transfer ownership of one organization's graphs |
| `org-reader` | Read any graph whose home is the organization, after giving a reason. Every read is an audit event, and the graph's members see that it happened |
| `org-writer` | Edit any such graph, attributed and audited. For emergencies, assigned to nobody by default |

Graphs with no home organization are outside every `org-*` role: only their access list applies.

**Where roles come from.** A deployment chooses one source, in configuration:

1. **Claim rules** (the default). Rules match the token's claims and grant roles. Groups, a roles
   claim, a permissions claim, an email domain: whatever the provider emits.

   ```toml
   [[roles]]
   claim = "groups"
   contains = "syllogos-operators"
   grant = "operator"

   [[roles]]
   claim = "permissions"
   matches = "syllogos:read:graph:{org}"   # {org} binds the organization the role applies to
   grant = "org-reader"
   ```
2. **Policy webhook.** The server posts the verified identity (issuer, subject, claims) to a
   configured URL and gets back the roles, cached for the life of the access token. This suits a
   provider whose permission model does not fit in claims, or a directory the server should ask
   instead of trusting the token.
3. **Local.** Operators assign roles with `syllogos-server user role`, for deployments without an
   identity provider.

All three implement one `RoleSource` trait, so another adapter can be added without touching the
permission model. Roles are resolved on each request from the current token, so revoking one at
the source takes effect when the access token expires (five minutes).

### Model

All of this lives in `control.db`:

| Entity | Fields that matter |
| --- | --- |
| User | identity (issuer and subject, or local id), email, display name, status |
| Organization | external id from the claim, or local; policy; quotas |
| Graph | id, owner, home organization, name, general access, "Editors Can Share", E2EE flag, created, archived |
| Grant | graph, grantee (a user or a group), role, the link it came from |
| Link | graph, hashed secret, role, expiry, created by, revoked |
| Device | user, name, public key (for E2EE), last seen, revoked |
| Token | device or agent, graph scope, role, expiry, revoked |
| Audit event | actor, action, target, time, reason |

Per-graph files give defence in depth: a scoping bug in one query cannot return another graph's
rows. Quotas apply per user and per organization.

## Admin Access and End-to-End Encryption

The two pull in opposite directions: E2EE means the server cannot read a graph, and the
`org-reader` role means someone other than the members can. The server can never give an admin
plaintext for an E2EE graph, so the question is only what the organization's policy does with
E2EE graphs.

| Option | What admins get for an E2EE graph | Cost |
| --- | --- | --- |
| A. Existence only | Metadata: that it exists, owner, size, member and device counts, last activity. No content | Lost keys mean lost content. `org-reader` does not reach these graphs |
| B. Organization escrow key | The organization holds a recovery key pair. Its public key is wrapped into every graph whose home is the organization, as one more recipient, like a device. An admin with the recovery key decrypts on their own client, and the server still sees only ciphertext | Members must trust the organization with their content. The recovery key needs careful custody (offline, or split between admins). Using it is a client-side action the server cannot audit, so the client logs it to the graph itself |
| C. Forbid E2EE in the organization | Whatever `org-reader` gives, because no graph of the organization is encrypted | Organization content is readable by whoever runs the server |

**Recommendation.** The organization's `e2ee` setting chooses: `allowed` (option A, the default),
`escrowed` (option B, for organizations that assign `org-reader` and still want E2EE) or
`forbidden` (option C). Graphs with no home organization can always use E2EE and always behave
like option A. The client shows the effective rule on the graph's settings page, for example
"Encrypted. Admins of Acme can see that this graph exists, but not its content."

## Authentication

The server never stores passwords. It has two modes, and a deployment picks one.

**`oidc`: any OpenID Connect provider.** Keycloak, Authentik, Zitadel, Kanidm, Pocket ID,
Microsoft Entra ID, Google, Okta and others all work. Configuration names the issuer (discovery
does the rest), the client id, the scopes, and which claims hold groups and the organization:

```toml
[auth]
mode = "oidc"
issuers = ["https://id.example.com"]       # several are allowed
desktop_client_id = "syllogos-desktop"
scopes = ["openid", "profile", "email", "groups", "offline_access"]
audience = "syllogos"                       # tokens for other apps are refused
groups_claim = "groups"
organization_claim = "org"                  # optional
```

The provider must offer what every native app needs, and most do:

- a **public client** (no secret) with **PKCE**, for the desktop app,
- **loopback redirect URIs** on any port (`http://127.0.0.1:{port}/callback`, RFC 8252), so the
  app opens the browser and gets the result back,
- the **device authorization grant** (RFC 8628) for headless clients and `syllogos-mcp --replica`,
  optional but recommended,
- refresh tokens, so the server can notice a disabled user (below).

After the OIDC login the server issues its own short-lived access tokens and a per-device refresh
token (sync.md, "Auth"), so the provider is involved only at login and the server can revoke one
device alone. It refreshes the user's provider session in the background every few hours, and a
user the provider has disabled loses access at that point. An operator can revoke anyone at once.

**`local`: no identity provider.** For a self-hoster alone or with a few people. The operator
creates users with `syllogos-server user add`, and each user pairs a device with a one-time code
the command prints (or the operator sends). Devices then hold refresh tokens as in `oidc` mode.
There are still no passwords. A single-user deployment is `local` with one operator user, which
replaces the static token of sync.md's Phase 1 with the same simplicity and a path to more users.

**Discovery.** A graph's remote in the client's registry is just the server URL. The client reads
`/.well-known/syllogos` (mode, issuer, client id, scopes, transport, protocol range, deployment
name) and runs the right flow. Refresh tokens go into the OS keychain through `syllogos-registry`,
with the existing fallback on platforms without one. The registry's `auth` field becomes `oidc`
or `local` instead of `password`. One client can hold accounts on several deployments at once,
because the remote is per graph.

Agents authenticate with tokens minted by a user for one graph and role, never with a user's
session.

## Backups

Every client is a full replica, which protects against a lost server but not against a deleted
graph, and not for E2EE graphs whose keys are lost. So the server backs itself up.

- **Snapshots.** A scheduled job copies each changed graph file and `control.db` with SQLite's
  online backup API (never a raw file copy of a live database), compresses it and uploads it to
  the backup bucket, or to `/data/backups/` for a deployment without object storage, which must
  then snapshot the volume itself. Default: nightly.
- **Op segments.** Because each graph's log is append-only, an incremental backup is the
  operations since the last backed-up sequence number. The server ships them as segments every
  few minutes, so the recovery point is minutes, not a day, without a WAL-shipping tool.
- **Retention** follows a configurable grandfather-father-son schedule. Backups of E2EE graphs
  are ciphertext and only as useful as the members' keys (or the organization's escrow key).
- **Restore** is `syllogos-server restore --graph <id> --to <time>` or a whole-deployment restore
  into an empty volume. The nightly workflow restores the latest backup of a seeded test
  deployment into a fresh container and checks that the graphs converge with a client replica.
  A backup that has never been restored does not count.
- Litestream could replicate `control.db` continuously as an alternative, but one built-in
  mechanism that understands the op log covers every file and needs no sidecar.
- The platform's own volume snapshots are a useful second layer, not the primary backup.

## Migrations and Upgrades

- `control.db` and every graph file carry a `schema_version`, like the client's databases.
  Migrations are forward-only, run in a transaction, and are tested from every released version
  in CI.
- On start the server takes a backup of `control.db`, migrates it, and becomes ready. Graph files
  migrate lazily when first opened, plus a low-priority background pass, so start-up time does
  not grow with the number of graphs. Each graph is backed up before its migration.
- A server binary refuses to open a file with a newer schema than it knows, and stays unready,
  so an accidental downgrade cannot corrupt data. Rolling back a release means restoring the
  pre-migration backups, which the release notes say whenever a release migrates.
- An upgrade is a new pinned digest and a restart.
- Release order: server first, then desktops, within the compatibility window above.

## Phasing

This fits into the phases of sync.md without reordering them:

- **Phase 1** (single user, several devices) ships the image, the release job, gRPC-Web, the
  volume lease, the volume layout, health and metrics, built-in backups and `local` mode with one
  user. That is everything a personal deployment needs.
- **Phase 3** (sharing and agents) adds `oidc` mode, organizations, access lists, links,
  organization policy, server roles with claim rules and the webhook, auditing and quotas.
- **Phase 4** (E2EE) adds the `e2ee` organization setting and the escrow key.

## Open Source and Licences

Syllogos is Apache-2.0 and will be published as open source. Before the repository and the image
go public:

- **Dependencies.** `cargo metadata` on `dev` (2026-12-13) shows only permissive licences: MIT,
  Apache-2.0, BSD, ISC, Zlib, Unicode-3.0, CC0, BSL-1.0 and 0BSD. The only weak copyleft is
  MPL-2.0 in `dwrote` (Windows fonts), `option-ext` and the `cbindgen` build tool. MPL-2.0 is
  file-level, so using it unmodified is fine. `self_cell` and `r-efi` offer GPL or LGPL only as
  alternatives to MIT or Apache. Planned additions fit too: `typst` is Apache-2.0, Loro is MIT,
  and a D2 renderer under MPL-2.0 would be fine on the same terms. No GPL crate is in the tree,
  and the rule against copying from GPL projects (Zed's editor crates, Logseq) stays.
- **A gate.** Add `cargo deny check licenses` with an allow list to `mise run check`, as other
  Stokker repositories do, so a GPL dependency cannot arrive unnoticed.
- **Notices.** Apache-2.0 and BSD require the licence texts of what ships. Generate a
  third-party licences file at release (`cargo about`) and include it in the desktop archives,
  in the image at `/usr/share/doc/syllogos-server/`, and in the About dialog. The distroless base
  carries Debian's own copyright files.
- **History.** Scan the full git history for secrets before the repository becomes public.
- **Name and marks.** Check that "Syllogos" is free as a trademark in the classes that matter, as
  it was checked on crates.io and PyPI.

## Open Questions

Decided on 2026-12-13: the image is public on GHCR; per-graph access lists with Owner, Editor and
Viewer; sign-in is always required, also for links; no comments; app only; Syllogos stays
independent of Stoa and Stokker infrastructure. Still open:

1. **Blobs on the volume or in a bucket by default.** Recommendation: a bucket wherever one
   exists, so the volume holds only SQLite and redeploys and snapshots stay fast.
2. **`local` mode replacing the static token.** Recommendation: yes, so a single-user deployment
   can grow to a few users without an identity provider.

## Appendix: Stokker Deployments

This is how Stokker's two deployments integrate the generic server. It lives here until the
deployment repositories carry it, and nothing in the product depends on it.

**Platform.** Both deployments run on Railway (europe-west4), described in each deployment
repository's `.railway/railway.ts`, with one replica per service and a Caddy edge that serves
products under `/products/<name>/`. Syllogos is one more service:

- The public GHCR image, pinned by digest in the deployment's `.railway/releases.json`, so an
  upgrade is a change there. No registry credential is needed.
- One Railway volume at `/data`. Railway volumes attach to a single service, do not allow
  replicas, and are never mounted into two deployments at once, so a redeploy has a few seconds of
  downtime. That matches the single-writer rule.
- The bucket: Railway S3 on the Stokker deployment, MinIO over private networking on the personal
  one.
- `base_path = "/products/syllogos"` behind Caddy.
- gRPC-Web forced in `/.well-known/syllogos`: Railway's public edge has been reported to strip
  gRPC trailers, which breaks native gRPC.

**Identity: Stoa.** Both deployments use Stoa as their OIDC provider, and the personal
deployment's Stoa chains to Stokker's. Syllogos uses it through `oidc` mode like any provider.
Stoa needs these changes, all in Stoa:

1. **A native client kind.** Stoa bundles allow only the `web`, `stoa` and `cli` login client
   kinds today (`packages/kernel/src/bundle/validation/structure.ts`). A desktop client needs a
   public client with PKCE (S256), loopback redirects on any port, refresh tokens with rotation,
   and the device authorization grant.
2. **A Syllogos audience** (`syllogos`), so tokens for other Stokker products are refused.
3. **Permission atoms for the server roles,** granted through Stoa's permission groups:

   | Stoa atom | Mapped to |
   | --- | --- |
   | `syllogos:use:deployment:*` | `user` |
   | `syllogos:operate:deployment:*` | `operator` |
   | `syllogos:admin:organization:<org>` | `org-admin` |
   | `syllogos:transfer:graph:<org>` | `org-transfer` |
   | `syllogos:read:graph:<org>` | `org-reader` |
   | `syllogos:write:graph:<org>` | `org-writer` (granted to nobody by default) |

4. **Claims in the token** for the Syllogos audience: the permission atoms (or the webhook route
   below if the list gets too long for a token), the user's Stoa groups (so owners can grant a
   group), and the organization id.
5. **A user and group lookup** the share dialog can call, scoped to the signed-in user's
   organization, so owners can find people and groups to grant. Without it, owners type an email.
   Syllogos would call it through a generic directory interface (SCIM-style search), not a Stoa
   client.

The mapping from atoms to roles is claim rules in the deployment's configuration, kept in the
deployment repository:

```toml
[auth]
mode = "oidc"
issuers = ["https://<stoa host>"]
audience = "syllogos"
groups_claim = "groups"
organization_claim = "org"

[[roles]]
claim = "permissions"
matches = "syllogos:read:graph:{org}"
grant = "org-reader"
# ...one rule per row of the table above
```

If Stoa prefers to answer permission questions itself instead of putting atoms in tokens, a
small Stoa endpoint that speaks the policy webhook replaces the claim rules, still with no Stoa
code in Syllogos.

**Stokker's policy.** The Stokker organization keeps the defaults above: sharing within the
organization only, general access up to viewers, links up to 90 days, `org-reader` granted to
nobody until there is a reason, and every graph owned and shared by its owner.
