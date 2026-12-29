# Server Settings

What `kastalia-server` reads at start. [Running a Server](server.md) shows how to set one up.

## Variables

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
| `KASTALIA_OWNER_CODE` | none | A one-time code of your own, at least 16 letters and digits, that creates the owner, or [a new one](server.md#accounts-without-passwords) |
| `KASTALIA_ADMINS` | none | Account ids that operate the server, separated by commas |
| `KASTALIA_ACCOUNTS` | `invited` | `login` takes accounts from a [login service](server.md#accounts-from-a-login-service) |
| `KASTALIA_PROVIDER_NAME`, `_ISSUER`, `_CLIENT_ID`, `_PLANS_URL` | none | The login service, as in `[provider]` |
| `KASTALIA_PROVIDER_SECRET` | none | The server's client secret there |

Except for the data folder, the same settings can live in `config.toml` in that folder, as
`address`, `owner_code`, `admins` (a list), `accounts` and a `[server]` table with `label`,
`description`, `identifier`, `tags` (a list), `attributes` (a table) and `url`. An environment variable
wins over the file. The provider's secret comes from the environment only, and limits from the file only.

[Limits and plans](server.md#plans-and-limits) are in `config.toml` only.

## Routes

Routes on the one port: the gRPC and gRPC-Web services `kastalia.server.v2.AccountService` and
`kastalia.sync.v1.SyncService`, `/login/callback` for the login service, `/healthz`, and
`/.well-known/kastalia` (label, version, protocol).

Lists that can run long, such as `ListGraphs`, come in pages: they take a `page_size` (100 by default,
at most 500) and return a `next_page_token` until the last page.

## Backups

| Variable | `[backup]` key | Default | Meaning |
| --- | --- | --- | --- |
| `KASTALIA_BACKUP_RECIPIENTS` | `recipients` | none: backups off | `kastalia-backup-public-` keys, separated by commas; any one secret opens a backup |
| `KASTALIA_BACKUP_TARGET` | `target` | `$KASTALIA_DATA/backups` | A folder, or `s3://bucket/prefix` with credentials, region and endpoint from the `AWS_*` variables |
| `KASTALIA_BACKUP_INTERVAL` | `interval` | `24h` | `30m`, `6h`, `1d`; at least ten minutes |
| `KASTALIA_BACKUP_KEEP` | `keep` | `7,4,12` | The newest archive of each of the last 7 days, 4 weeks and 12 months, plus the newest |

Backups are off without recipients.
