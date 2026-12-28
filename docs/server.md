# Kastalia Server

`kastalia-server` hosts graphs for accounts. Desktop apps keep a full replica of each graph and
sync through the server ([sync.md](sync.md)) over gRPC and gRPC-Web on one HTTP port, so it works
behind proxies and edges that drop HTTP/2 trailers. The app runs the same server for Share From This
Device.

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

## Accounts From a Login Service

A server for many people can take logins from any OpenID Connect provider instead of sending invites.
Whoever can log in there gets an account:

```toml
# config.toml in the data folder
accounts = "login"

[server]
label = "Example Notes"
url = "https://notes.example.com"

[provider]
name = "Example"                              # what people see
issuer = "https://login.example.com"
client_id = "kastalia"
plans_url = "https://example.com/plans"       # optional
```

Register the server at the provider as a confidential client with the redirect address
`https://notes.example.com/login/callback`, and give the server the client's secret in
`KASTALIA_PROVIDER_SECRET`. It is read from nowhere else.

A login says who someone is. It never opens a graph: a second device still needs a code from the first
one, or the Recovery Phrase. The server asks the provider for `openid offline_access` and keeps the
person's id there, their plan and a refresh token. It asks for no name or email address.

The setup code and invites still work, without a login. Someone with a share link logs in first.

### Plans and Limits

Nothing is limited unless the settings say so. `[free]` is for everyone without a plan, on any server.
`[plans.<name>]` is for people whose profile at the provider (its UserInfo) has a `plan` claim with that name:

```toml
[free]
graphs = 1
storage = "250 MiB"
people = 5              # who can open the graphs, their owner included
total = "20 GiB"        # everyone without a plan together
unused = "12 months"    # deletes accounts nobody used for that long

[plans.personal]
label = "Personal"
storage = "50 GiB"
```

- A limit left out is no limit, and operators have none.
- A graph counts for its owner, whoever writes in it. A machine is not a person.
- On a full account syncing up stops and the app says why. Reading, receiving and deleting go on, and what
  waits is sent once there is room.
- When a plan ends, the oldest graphs that still fit go on syncing. The others stay readable for 90 days
  and are then deleted from the server; copies on devices stay. Nobody loses access to a shared graph at once.
- The server asks the provider about each plan once a day, and when someone presses Check Again.

## This Device

The desktop app runs the same server, on loopback and under one local account, and lists it first in
Settings > Server as **This Device**. It cannot be removed. The app calls it as it calls any other
server, with a token that lasts until the app quits (`Server::sign_in_app`), so people, devices,
invites, admins and sync are one implementation. Two things differ:

- Its graphs are the ones shared from the device. It keeps their sealed changes and files in `shared`
  in the data folder, and relays only the graph the app has open (`Server::open_graph`).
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

Removing a graph moves its folder to `deleted/`, from where an operator can still recover it for 30
days. Then [the server deletes it](#what-the-server-cleans-up).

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
| `KASTALIA_SERVER_TAGS` | none | Words of your own, separated by commas, such as `family, basement`. Signed-in devices show them |
| `KASTALIA_SERVER_ATTRIBUTES` | none | Values of your own for scripts, such as `region=eu, tier=2` |
| `KASTALIA_SERVER_URL` | the request's `Host` | The address people reach the server at, which a sign-in with a Recovery Phrase names. Needed for logins |
| `KASTALIA_OWNER_CODE` | none | A one-time code of your own, at least 16 letters and digits, that creates the owner, or a new one (see above) |
| `KASTALIA_ADMINS` | none | Account ids that operate the server, separated by commas |
| `KASTALIA_ACCOUNTS` | `invited` | `login` takes accounts from a [login service](#accounts-from-a-login-service) |
| `KASTALIA_PROVIDER_NAME`, `_ISSUER`, `_CLIENT_ID`, `_PLANS_URL` | none | The login service, as in `[provider]` |
| `KASTALIA_PROVIDER_SECRET` | none | The server's client secret there |

Except for the data folder, the same settings can live in `config.toml` in that folder, as
`address`, `owner_code`, `admins` (a list), `accounts` and a `[server]` table with `label`,
`description`, `identifier`, `tags` (a list), `attributes` (a table) and `url`. An environment variable
wins over the file. The provider's secret comes from the environment only, and limits from the file only.

Routes on the one port: the gRPC and gRPC-Web services `kastalia.server.v2.AccountService` and
`kastalia.sync.v1.SyncService`, `/login/callback` for the login service, `/healthz`, and
`/.well-known/kastalia` (label, version, protocol).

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

## What the Server Cleans Up

At every start and once an hour, the server deletes for good what was set aside 30 days before:

- removed graphs, in `deleted/<graph>-<time>`
- the data of an older version that an upgrade could not carry over, in `old/version-<n>-<time>`

`<time>` is when it was put there, in Unix milliseconds. To keep one longer, move it elsewhere or rename
the folder. The server deletes nothing with another name, and nothing outside its data folder: a folder an
earlier `KASTALIA_DATA` named stays until you delete it yourself.

Settings > Server > Storage shows admins what takes up space in the data folder. Files that no block uses
any more and the change history of a graph stay on the server for as long as the graph does.

## Upgrading to Server Protocol 2

Accounts, graph keys and backup keys are new, and nothing is converted. An older server does not talk to
this version's app, nor the other way round. Started on an older data folder, the server moves what is in
it to `old/version-<n>-<time>` there, which it keeps for 30 days, and starts empty. To move a server:

1. Sync every graph to a device, and check in Graphs that nothing waits to upload.
2. Back up the server, then start the new version. With `KASTALIA_DATA` set to a new folder the old one
   stays as it is, so going back only takes the old version and the old setting.
3. On that device, press Reconnect at the server on the Graphs page, choose "With a Setup Code or Invite" and
   type the setup code. Keep the Recovery Phrase, then publish the graphs again: they are under On This
   Device now, and keep their ids and their history. Open each one once, so its changes upload.
4. Invite the others, and share the graphs with new links. Old links and invites no longer work.
5. Make a new backup key with `kastalia-server backup key`. Old backups open only with the old version.

## Exactly One Process per Volume

Each graph's log is written by one process. Run one replica per volume; two servers writing the
same `relay.db` would number operations twice.
