# Kastalia Server

Status: Phase 1, accounts and sync. [server-deployment.md](server-deployment.md) holds the longer
design; this page describes what `kastalia-server` does today and how to run it.

`kastalia-server` hosts graphs for accounts. Desktop apps keep a full replica of each graph and
sync through the server with the same sync service that powers Share From This Device
([sync.md](sync.md)), here over gRPC and gRPC-Web on one HTTP port, so it works behind proxies
and edges that drop HTTP/2 trailers.

## Accounts Without Passwords

Kastalia keeps no passwords and sends no email. An account's keys are made on the person's device, and
the server stores public keys, a locked copy of the account key and sealed names: it cannot read what
an account, a device or a graph is called. [Accounts and Signing In](onboarding.md) describes what
people see.

- **Setup code.** A server without an owner prints a setup code at start (or uses
  `KASTALIA_OWNER_CODE`). The account made with it owns the server. It works once, for 24 hours; a
  restart renews it while there is still no owner.
- **A new owner.** When the owner lost every device and the Recovery Phrase, set `KASTALIA_OWNER_CODE`
  to a new value and restart. The code makes a new account that owns the server. The old account keeps
  its graphs, which only its own keys open. The code works once, within 24 hours of the first start that
  sees it, so leaving it set does no harm.
- **Admins.** The owner is an operator, and can make others operators in Settings > Server > People. So
  is every account whose id `KASTALIA_ADMINS` lists, for as long as it is listed; the app shows those as
  locked. Settings > Server shows your own account id, and the server logs the id of every new account.
- **Invites.** An operator makes an invite in the app or with `kastalia-server account invite`. It
  creates one account, within 7 days.
- **Device tokens.** Each signed-in device gets one opaque token. The server stores only its SHA-256
  hash and checks it on every call; a token unused for 90 days stops working.
- **Machines.** A CI job or script is an account of its own that serves one graph. The graph's owner puts
  it on the [member list](#graphs) with an end date, and the server makes and deletes the account with
  that entry. Its token holds the account key, which signs the machine in at every run; the server never
  sees the token, and ends a machine's login after a day without a call.

Sign-in through an OIDC provider comes in a later phase.

## This Device

The desktop app runs the same server, on loopback and under one local account, and lists it first in
Settings > Server as **This Device**. It cannot be removed. The app calls it as it calls any other
server, with a token that lasts until the app quits (`Server::sign_in_app`), so people, devices,
invites and admins are one implementation. Two things differ:

- Its graphs are the ones on the device (`Server::set_library`), read from their own files. There is
  no second copy and no sync, and the window edits the same files in process.
- It is reached from outside only while a graph is shared, through the tunnel. Share links name the
  tunnel's address.

## Graphs

Each graph has one owner account on this server and is end-to-end encrypted: it lives at
`graphs/<id>/relay.db`, a log of sealed, signed operations the server cannot open, with sealed
files in `graphs/<id>/sealed/` under locators only members can compute. Owners and editors can
push. Viewers receive changes without uploading. The server numbers each accepted operation once,
checks its device signature and refuses anything unsealed; it cannot check the operations
themselves, so members' devices do. See [End-to-End Encryption](sync.md#end-to-end-encryption).

Who may open a graph is a list its owner signs. The server enforces it, and cannot change it: every
member's app checks the signature and refuses an older list than one it has seen.

A folder from before end-to-end encryption still holds a plaintext `graph.db`. The server no
longer opens it: the graph starts an empty log under a new generation, and members' devices upload
their copies again, sealed. Delete the old `graph.db` once they have.

In Graphs, Publish adds the same graph to another server, including its history and files.
While the graph is open this device relays changes between its linked servers. Signing in
alone does not link graphs. Disconnect stops one link and keeps the local copy.

The sync service returns the authenticated account and the log's generation in
`kastalia-account` and `kastalia-generation` response metadata on Hello, and
`kastalia-encryption: sealed` for an encrypted graph. A copied or restored `relay.db` takes a new
generation. The replica checks
them before using its cursor. If the database identity changes or the receipt log
moves backwards on the same graph and account, the replica clears that link's
receipts and refusals, reads from zero and offers any missing originals. Other
links keep their progress. Conflicting operation identities still stop the affected
link. Peer and agent names are display labels only.

A healthy stream checks the role and receipt head every 30 seconds. Due work retries
locally every five seconds. File transfers run separately from log traffic. Each blob
request gets 30 seconds plus one second per 64 KiB, bounded by the message limit.

Deleting a graph moves its folder to `deleted/`, from where an operator can still recover it.

## Running It

The image is `ghcr.io/stokker-technologies/kastalia-server`, for `linux/amd64` and `linux/arm64`,
tagged with each release's version and `latest`. It runs as a non-root user with its data on the
`/data` volume.

```sh
docker run -d --name kastalia -p 8080:8080 -v kastalia-data:/data ghcr.io/stokker-technologies/kastalia-server
docker logs kastalia            # shows the setup code
```

[`crates/kastalia-server/compose.yaml`](../crates/kastalia-server/compose.yaml) does the same with
Docker Compose, and can build the image from a checkout. Put the server behind HTTPS before using it
over the internet; platforms such as Railway terminate TLS for you.

| Variable | Default | Meaning |
| --- | --- | --- |
| `KASTALIA_DATA` | `/data` in the image, `./data` otherwise | Where the account database, the server key and the graphs live |
| `KASTALIA_ADDRESS` | `0.0.0.0:$PORT`, or `0.0.0.0:8080` | Where to listen |
| `KASTALIA_SERVER_LABEL` | `Kastalia Server` | The name devices show; `KASTALIA_SERVER_NAME` still works |
| `KASTALIA_SERVER_DESCRIPTION` | none | A sentence devices show under it |
| `KASTALIA_SERVER_IDENTIFIER` | none | A short stable name of your own, such as `dana-notes` |
| `KASTALIA_SERVER_URL` | the request's `Host` | The address people reach the server at, which a sign-in with a Recovery Phrase names |
| `KASTALIA_OWNER_CODE` | none | A one-time code of your own, at least 16 letters and digits, that creates the owner, or a new one (see above) |
| `KASTALIA_ADMINS` | none | Account ids that operate the server, separated by commas |

Except for the data folder, the same settings can live in `config.toml` in that folder, as
`address`, `owner_code`, `admins` (a list) and a `[server]` table with `label`, `description`,
`identifier` and `url`. An environment variable wins over the
file.

Routes on the one port: the gRPC and gRPC-Web services `kastalia.server.v2.AccountService` and
`kastalia.sync.v1.SyncService`, `/healthz`, and `/.well-known/kastalia` (name, version, protocol).

Lists that can run long, such as `ListGraphs`, come in pages: they take a `page_size` (100 by default,
at most 500) and return a `next_page_token` until the last page.

### Commands

The program also manages accounts from the same data folder, while the server runs or not. The names
from before these (`invite`, `accounts`, `backup-key`, `backups` and `restore`) still work:

```sh
docker exec kastalia kastalia-server account invite                 # a code that creates an account
docker exec kastalia kastalia-server account list                   # ids and roles
```

### Backups

The server backs itself up once `KASTALIA_BACKUP_RECIPIENTS` is set. Each run takes consistent
snapshots of `control.db` and every graph's `relay.db` (`VACUUM INTO`, while the server runs),
seals them to the recipients and writes them to the target, with each stored file uploaded once.
The server holds only public keys, so neither it nor the bucket can read the backups.

```sh
kastalia-server backup key        # prints a secret (keep it offline) and its recipient
```

| Variable | `[backup]` key | Default | Meaning |
| --- | --- | --- | --- |
| `KASTALIA_BACKUP_RECIPIENTS` | `recipients` | none: backups off | `kastalia-backup-public-` keys, separated by commas; any one secret opens a backup |
| `KASTALIA_BACKUP_TARGET` | `target` | `$KASTALIA_DATA/backups` | A folder, or `s3://bucket/prefix` with credentials, region and endpoint from the `AWS_*` variables |
| `KASTALIA_BACKUP_INTERVAL` | `interval` | `24h` | `30m`, `6h`, `1d`; at least ten minutes |
| `KASTALIA_BACKUP_KEEP` | `keep` | `7,4,12` | The newest archive of each of the last 7 days, 4 weeks and 12 months, plus the newest |

A target or schedule without recipients stops the start. A folder target on the same disk only
guards against mistakes; use another volume or a bucket. `GET /backupz` reports the last success,
the last error after it and `overdue` once two intervals pass without one; `/healthz` never
depends on it, so a late backup restarts nothing.

`kastalia-server backup` runs one now and `kastalia-server backup list` lists them. To restore, start
with an empty data folder, the same backup settings and `KASTALIA_BACKUP_SECRET`: `serve` restores
the newest backup before it opens, which works on hosts without a shell, and
`kastalia-server backup restore [<archive>]` does it by hand. Every file is checked against the archive's
manifest before it lands.

## Upgrading to Server Protocol 2

Accounts, graph keys and backup keys are new, and nothing is converted. An older server does not talk to
this version's app, nor the other way round, and an older `control.db` does not open. To move a server:

1. Sync every graph to a device, and check in Graphs that nothing waits to upload.
2. Back up the server, then start the new version on an empty data folder.
3. Sign in with its setup code, keep the Recovery Phrase, and publish the graphs again from that
   device. They keep their ids and their history.
4. Invite the others, and share the graphs with new links. Old links and invites no longer work.
5. Make a new backup key with `kastalia-server backup key`. Old backups open only with the old version.

## Exactly One Process per Volume

Each graph's log is written by one process. Run one replica per volume; two servers writing the
same `relay.db` would number operations twice.
