# Server Deployment

Status: design. Nothing here is implemented. [sync.md](sync.md) decides how graphs sync and what
`syllogos-server` does. This document decides how the server ships and runs: one container image
per release, deployed both by Stokker Technologies and by individuals, with many users on one
volume who each see only the graphs they may see.
[collaboration.md](collaboration.md) covers the client side: remote graphs as offline replicas,
real-time editing and link sharing.

## Decision

- Every release publishes a multi-arch (`linux/amd64`, `linux/arm64`) image of `syllogos-server`
  to GHCR, built by the release workflow from the same tag as the desktop archives, signed and
  attested.
- One deployment is one container, one persistent volume and one identity provider. The Stokker
  deployment and a personal deployment run the same image with different configuration. They
  share nothing.
- The volume holds a control database, one SQLite file per graph and, unless S3 is configured,
  the blobs. Exactly one server process owns a volume at a time. The volume should be block
  storage, not a network file share.
- Tenancy is users, organizations and graphs. A graph is owned by a user or an organization, and
  nobody sees a graph without a grant. Administrators manage accounts and see graph metadata,
  and they read content only where the owning organization's policy allows it, with every read
  audited. Personal graphs are never readable by administrators.
- The server is an OIDC relying party and never stores passwords. Stokker uses its identity
  provider. A personal deployment starts with the single-user static token from sync.md and can
  move to a small self-hosted OIDC provider.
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
3. It runs as a non-root user, declares `VOLUME /data`, exposes one port (gRPC and HTTP on the
   same listener), and carries OCI labels for source, revision, version and licence.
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

**Nightly and pull requests.** The nightly workflow builds the image from `dev` and pushes
`:nightly`, then runs the smoke test and the restore drill below. Pull requests that touch
`crates/syllogos-server/`, `crates/syllogos-protocol/` or the `Dockerfile` build the image for
`amd64` without pushing, so a broken `Dockerfile` is caught before release.

**Mise tasks.** `image:build` (local build with the host's architecture), `image:smoke` (start
the container on a temporary volume, wait for `health`, push and pull a few operations with the
static token, stop it gracefully, start it again and check that the log survived), and
`server:bench` for the server benchmarks below.

**Visibility.** The repository is private, so the GHCR package starts private, and every
deployment needs a pull credential (a fine-grained token with `read:packages`, stored as the
platform's registry secret). Making the package public costs nothing if the code is meant to be
open source under Apache-2.0 anyway.

**Compatibility.** The server advertises its protocol version range at
`/.well-known/syllogos`. A client outside the range says "Update Syllogos to sync this graph"
instead of failing. A server release supports at least the previous minor version of the client,
so a deployment can upgrade the server first and the desktops over the following days. The
desktop release and the image share one version number, which makes the support matrix obvious.

## Deployment Shape

One deployment is:

```
reverse proxy (TLS, HTTP/2)  ->  syllogos-server (1 replica)  ->  /data (block volume)
                                         |                       \-> S3 bucket (optional, blobs and backups)
                                         \-> OIDC provider
```

- The reverse proxy terminates TLS and must pass HTTP/2 through, because gRPC needs it. Caddy,
  Traefik, nginx and cloud load balancers all can. Long-lived `Subscribe` streams need the
  proxy's idle timeout raised or the server's keepalive pings set below it.
- Configuration comes from `/data/config.toml` or environment variables (`SYLLOGOS_*`), with
  secrets from files so that platform secret mounts work.
- The server exposes `/healthz` (process up), `/readyz` (control database open, migrations done,
  volume lease held) and `/metrics` (Prometheus: connected devices, ops per second, push latency,
  per-graph log size, backup age). Logs are JSON on stdout.
- On `SIGTERM` it stops accepting pushes, drains open streams with a reconnect hint, checkpoints
  every open WAL and releases the volume lease, within the platform's grace period.
- A Compose file and a Kubernetes manifest (a `StatefulSet` with one replica, a
  `ReadWriteOnce` volume claim and `Recreate` semantics) ship in `deploy/` as examples. Each
  deployment keeps its own values in its own infrastructure repository.

## Volume Layout

```
/data/
  config.toml                 optional, environment variables override it
  server.lock                 the volume lease: instance id, host, heartbeat
  control.db                  users, organizations, memberships, graphs, grants, devices, tokens, audit
  graphs/<graph-id>/log.db    one graph's op log and snapshots (sync.md, "Server storage")
  blobs/<tenant-id>/<aa>/<hash>   blob bytes, when no S3 bucket is configured
  backups/                    local staging for backup uploads, emptied after upload
```

- Graph files live under the graph id, not under a user, because graphs can be shared and change
  owner. The control database maps users to graphs.
- Blobs are deduplicated within a tenant (a user or an organization), never across tenants. A
  global store would let one tenant confirm that another holds a given file, and would make
  deleting a tenant's data a reference-counting job across everyone.
- With S3 configured, blobs and backups go to the bucket (`<prefix>/blobs/<tenant-id>/...`) and
  clients upload and download through presigned URLs, as sync.md describes. The volume then holds
  only SQLite files, which keeps it small and its snapshots fast. This is the recommended setup
  wherever an S3-compatible store is available.
- Deleting a graph removes its directory and its grants, and queues its blobs for collection.
  Deleting a tenant removes its blob prefix. Both are audited.

## SQLite on a Shared Volume

SQLite is safe here only under two rules, and the server enforces both.

**One process owns the volume.** WAL mode keeps its index in shared memory, so every connection
to a WAL database must be on the same host, and SQLite's documentation is explicit that WAL does
not work over a network filesystem. Even rollback-journal mode depends on the filesystem's
locks, and NFS and SMB locks are a known source of corruption. So the server never shares a
database with another process:

- The platform runs one replica, and updates stop the old container before starting the new one
  (`Recreate`, not a rolling update).
- On start the server takes a lease in `server.lock` (an exclusive lock plus an instance id and a
  heartbeat that it renews). If another live instance holds the lease, the new one stays unready
  and logs why, instead of opening any database. A stale lease is taken over after a timeout.
- Each database opens with `locking_mode=EXCLUSIVE`, so SQLite keeps its WAL index in heap memory
  instead of a shared memory file, and a second process cannot open the file by accident.

**The volume is block storage.** A block volume (EBS, Azure Disk, Google Persistent Disk, Hetzner
Volumes, a local disk) gives one host a real filesystem with real `fsync`. A network file share
(NFS, EFS, Azure Files, SMB, CephFS) adds latency to every commit and weakens durability
guarantees, even with a single writer. If a platform offers only file shares, the server still
runs (one process, exclusive locking), but the deployment should treat the hourly backups as its
durability and expect slower pushes. The server logs a warning at start when it detects a
network filesystem.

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

## Tenancy and Authorization

**Model.** All of this lives in `control.db`:

| Entity | Fields that matter |
| --- | --- |
| User | OIDC issuer and subject (the identity), email, display name, `operator` flag, status |
| Organization | name, slug, admin policy, E2EE policy, quotas |
| Membership | user, organization, role: `owner`, `admin` or `member` |
| Graph | id, owner (a user or an organization), name, E2EE flag, created, archived |
| Grant | graph, grantee (a user, an organization, or an organization group from OIDC), role: `owner`, `editor` or `viewer` |
| Device | user, name, public key (for E2EE), last seen, revoked |
| Token | device or agent, graph scope, role, expiry, revoked |
| Audit event | actor, action, target, time, reason |

**Rules.**

- A user sees a graph only through a grant: their own graphs (owner grant), graphs shared with
  them, and graphs shared with an organization or group they belong to. Listing, opening,
  pushing and pulling all go through one `Policy::check(actor, graph, action)` function, and an
  authorization matrix test covers every role and action.
- A graph owned by a user is personal. A graph owned by an organization belongs to it, and
  survives the creator leaving. A user can transfer a personal graph to an organization they
  belong to. The reverse needs an organization owner.
- Per-graph files give defence in depth: a scoping bug in one query cannot return another graph's
  rows, because each graph's operations are in a different file.
- Quotas (graphs, storage bytes, devices) apply per user and per organization.

**Three kinds of administrator.** Keeping them apart is what keeps "admins may see other people's
graphs" safe:

| Role | Can | Cannot |
| --- | --- | --- |
| Deployment operator | Manage users and organizations, quotas, backups and server settings; see metadata of every graph (name, owner, size, member count, last activity) | Read graph content |
| Organization admin | Manage members and groups; see metadata of the organization's graphs; read or edit their content as the organization's admin policy allows | See personal graphs, or other organizations' graphs |
| Graph owner | Share, transfer, archive and delete the graph; turn on E2EE | Override the organization's policy for an organization graph |

**Admin access to content.** Each organization has an `admin_access` policy, set by its owners:

| Policy | Organization admins | Notes |
| --- | --- | --- |
| `metadata` (default) | See that graphs exist, their owner, size and activity | Support needs the owner to share the graph |
| `audited-read` | Read any organization graph, after giving a reason | Each read is an audit event, and members see on the graph that admins can read it and who did last |
| `read-write` | Read and edit any organization graph | Edits are attributed to the admin like any actor, and audited |

Personal graphs are outside every policy. If the Stokker deployment also hosts employees'
personal graphs, administrators there still cannot read them. An organization that wants
everything work-related to be visible should make work graphs organization graphs, not widen
admin access to personal ones.

## Admin Access and End-to-End Encryption

The two pull in opposite directions: E2EE means the server cannot read a graph, and admin access
means someone other than the members can. The server can never give admins plaintext for an E2EE
graph, so the question is only what the policy does with E2EE graphs.

| Option | What admins get for an E2EE graph | Cost |
| --- | --- | --- |
| A. Existence only | Metadata: that it exists, owner, size, member and device counts, last activity. No content | Lost keys mean lost content. Admin policy does not reach these graphs |
| B. Organization escrow key | The organization holds a recovery key pair. Its public key is wrapped into every organization graph as one more recipient, like a device. An admin with the recovery key decrypts on their own client, and the server still sees only ciphertext | Members must trust the organization with their content. The recovery key needs careful custody (offline, or split between owners). Using it is a client-side action the server cannot audit, so the client logs it to the graph itself |
| C. Forbid E2EE for organization graphs | Whatever the admin policy gives, because no organization graph is encrypted | Organization content is readable by whoever runs the server |

**Recommendation.** Make it the organization's `e2ee` policy, alongside `admin_access`:
`allowed` (option A, the default), `escrowed` (option B, required when `admin_access` is above
`metadata` and E2EE is wanted) or `forbidden` (option C). Personal graphs can always use E2EE and
always behave like option A. The client shows the effective rule on the graph's settings page,
for example "Encrypted. Stokker Technologies admins can see that this graph exists, but not its
content."

## Authentication

**The server is an OIDC relying party.** It never stores passwords. After an OIDC login it issues
its own short-lived access tokens and a per-device refresh token (sync.md, "Auth"), so the
identity provider is involved only at login and the server can revoke one device alone.

- **Desktop sign-in** uses the authorization code flow with PKCE and a loopback redirect
  (RFC 8252), which opens the browser and returns to the app. The device authorization flow
  (RFC 8628) covers headless clients and `syllogos-mcp --replica`, and is the fallback when the
  loopback port is blocked.
- **Discovery.** A graph's remote in the registry is just the server URL. The client reads
  `/.well-known/syllogos` (issuer, client id, scopes, protocol range, deployment name) and runs
  the right flow. Refresh tokens go into the OS keychain through `syllogos-registry`, with the
  existing fallback on platforms without one. One client can hold accounts on several
  deployments at once, because the remote is per graph.
- **Provisioning.** Users are created on their first login if the deployment's rules admit them:
  allowed issuers, email domains or OIDC groups. A configurable groups claim maps to
  organization membership and roles (for example `syllogos-admins` to organization admin, and
  `syllogos-operators` to the operator flag), so the identity provider stays the source of truth
  for who is an admin. Removing someone there disables them at their next refresh, and an
  operator can revoke them at once.

**Stokker deployment.** Register Syllogos as a client in the Stokker identity provider, restrict
logins to the Stokker domain or group, and map its groups to the `stokker` organization.

**Personal deployment.**

1. Start with the single-user static token mode from sync.md: no identity provider, one user who
   is the operator. Good enough for one person syncing their own devices.
2. When a second person (or a fine-grained agent token) is needed, add a small self-hosted OIDC
   provider. Pocket ID (passkeys only, a single container) or Kanidm fit a personal deployment;
   Authentik or Zitadel if a fuller IdP is wanted for other services too. Any provider that
   speaks standard OIDC works, so this is the deployment's choice, not Syllogos's.

Agents authenticate with tokens minted by a user for one graph and role, never with a user's
OIDC session.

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
- Upgrades are "pull the new tag and restart". The Stokker deployment can follow the `:<major>.<minor>`
  tag for patches automatically (Renovate or the platform's image updater). A personal deployment
  pins exact versions.
- Release order: server first, then desktops, within the compatibility window above.

## Phasing

This fits into the phases of sync.md without reordering them:

- **Phase 1** (single user, several devices) ships the image, the release job, the volume lease,
  the volume layout, health and metrics, built-in backups and the static-token mode. That is
  everything a personal deployment needs.
- **Phase 3** (sharing and agents) adds OIDC, users, organizations, grants, the operator and
  organization admin roles, `admin_access` with auditing, quotas, and the Stokker deployment.
- **Phase 4** (E2EE) adds the `e2ee` organization policy and the escrow key.

## Open Questions

These need a decision before Phase 1 and Phase 3 respectively:

1. **Where both deployments run**, and what the "shared cloud volume" is: a block volume
   attached to one host (recommended) or a network file share. This decides whether the SQLite
   rules above are comfortable or merely tolerable, and whether to use S3 for blobs.
2. **The default admin policy.** Recommendation: `metadata` by default, organizations opt into
   `audited-read`, and personal graphs are never admin-readable, including on the Stokker
   deployment.
3. **Which identity provider Stokker uses**, so the groups-claim mapping can be designed against
   it, and whether the personal deployment starts with the static token (recommended) or an IdP.
4. **Whether the image is public.** Recommendation: public, if Syllogos is going to be released
   under Apache-2.0, so that deployments need no pull credential.
