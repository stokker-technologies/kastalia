# Storage Format

A Kastalia graph is one SQLite file, plus a folder of attached files' bytes beside it. The schema is plain, documented and versioned, so agents,
scripts and other tools can read a graph directly, including while the app has it open. This
document is the contract for those readers. The source of truth is
`crates/kastalia-storage/src/schema.rs`.

Kastalia does not store its graph as an opaque key-value log, as Datascript-based outliners do.
Every page, block, property and reference is a row you can query with ordinary SQL.

## Opening a Graph

- The app opens the database in **WAL mode** (`PRAGMA journal_mode = WAL`). Readers never block the
  writer, and a reader only ever sees whole committed transactions. Every app change, including undo
  and redo, is one transaction. The app writes on a thread of its own (`Workspace::save_in_background`),
  so a row can follow the screen by a moment while the disk is busy.
- Readers should open the file read-only, for example `sqlite3 -readonly graph.db` or
  `file:graph.db?mode=ro` as a URI. They should also set a busy timeout.
- `PRAGMA application_id` is `0x53594C4C` ("SYLL").
- `meta.schema_version` holds the schema version as text. `PRAGMA user_version` holds the same
  number. A reader should refuse a version newer than the one it understands.
- The database is a Harmos storage layout with format id `kastalia.graph`; its layout version is
  the schema version. Opening reports a Harmos `OpenOutcome`: current, upgraded from an older
  version, or refused. A refused database (newer than the build, older than `schema::MINIMUM`, or
  not a graph: another application id, or tables without a version) is left untouched.
  `Workspace::storage_status` reports the database and its blob root, one line each.

Only the app writes. Tools that want to change a graph go through the graph service
([SDKs](sdk.md)), which records each change in the undo history. Writing rows behind the app's back
is not supported: the app's in-memory mirror would overwrite those rows.

Two files sit beside an open database. `graph.db.lock` is held with an OS file lock by the one
process writing the graph; the file itself stays and is empty. `graph.db.endpoint` exists while the
graph service runs: TOML with its `url`, bearer `token` and `pid`, readable only by its owner.

## Identifiers

Every node has a **UUIDv7**, stored as canonical lowercase hyphenated text, such as
`019b1f2e-7c4a-7d10-9a3b-6f0c2d4e8a11`. IDs are minted when a node is created and never change or
get reused, and undo and redo bring back the same ID. A UUIDv7 starts with its creation time in Unix
milliseconds, so sorting by ID sorts by creation time.

A journal page created from version 3 on is the exception: its ID, and the ID of its first block,
is a **UUIDv5** of the graph ID and the day (`journal/20261212` and `journal/20261212/block`). Two
devices that each open the same day offline then create the same page instead of two. Journal
pages created before version 3 keep their UUIDv7. Imported pages and blocks are UUIDv5s too, of the
graph ID, the source tool and the source's own ID (`logseq/<uuid>`), so importing again finds what
an earlier import brought in.

The graph and the device that writes it have IDs too, in `meta`. Every operation in the change log
is identified by `(device, counter)`, so it is unique across devices and a retried push could be
recognized.

## Tables

All times are Unix milliseconds (UTC).

### `meta`

| Column | Type | Meaning |
| --- | --- | --- |
| `key` | TEXT PK | See below |
| `value` | TEXT | The value |

| Key | Value |
| --- | --- |
| `schema_version` | The schema version |
| `application` | `kastalia` |
| `graph_id` | The graph's UUIDv7, minted once and the same on every device that holds the graph |
| `device_id` | This device's UUIDv7, the first half of every operation ID it writes |
| `counter` | The last operation counter this device used |
| `hlc` | The last hybrid logical clock value this device stamped |

### `nodes`

Every page and block has one row here, live or deleted. Deleting a node does not remove its rows:
it sets `deleted_at` and keeps the page or block row and the properties, so an undo, or later an
operation from another device, still has something to resolve against. Only the references of a
deleted block are removed, since they are derived. Readers filter `deleted_at IS NULL`.

| Column | Type | Meaning |
| --- | --- | --- |
| `id` | TEXT PK | UUIDv7 |
| `kind` | TEXT | `page` or `block` |
| `created_at` | INTEGER | Physical milliseconds of the canonical birth clock |
| `updated_at` | INTEGER | Greatest contributing field time, including a page's blocks |
| `deleted_at` | INTEGER NULL | When the node was deleted; `NULL` while live |
| `deleted_with` | TEXT NULL | The root of the deletion that took the node, which is the node itself or a deleted ancestor |

### `pages`

| Column | Type | Meaning |
| --- | --- | --- |
| `id` | TEXT PK | The node |
| `title` | TEXT | The page's own name as written, such as `Acme` for the page titled `Projects/Acme`; a journal's date |
| `name` | TEXT | That name trimmed and lowercased |
| `journal_day` | INTEGER NULL | `YYYYMMDD` for a daily journal page |

A page's title is its name after the names of the pages above it, joined by `/`, as the `parent`
property files it ([Page Namespaces](#page-namespaces)); no column holds it. Local edits check sibling names. For concurrent duplicates, lookup chooses the lowest live id.

### `blocks`

| Column | Type | Meaning |
| --- | --- | --- |
| `id` | TEXT PK | The node |
| `page` | TEXT | The page at the root of its parent chain |
| `parent` | TEXT | The parent page or block |
| `order_key` | TEXT | Fractional order key among its siblings |
| `content` | TEXT | Block text with inline markup (see below) |
| `collapsed` | INTEGER | 1 when its children are folded |

The outline of a page is the tree of `parent` links, with siblings ordered by `order_key` and then
by `id`. An order key is a base-62 fraction (digits `0-9A-Za-z`, never ending in `0`) that compares
as a plain string, so a block can be put between two others without renumbering its siblings, and
two devices that insert at once never rewrite each other's rows. Equal keys are possible after a
concurrent insert, which is why `id` breaks ties.

`page` is kept current for every descendant when a block moves to another page. Hidden blocks follow their effective parent too.

### `properties`

| Column | Type | Meaning |
| --- | --- | --- |
| `node` | TEXT | The page or block |
| `key` | TEXT | Property name, such as `favorite` |
| `member` | TEXT | One member of a multi-valued property, such as a tag's ID; empty for a single value |
| `type` | TEXT NULL | `text`, `number`, `checkbox`, `date`, `node` or `clock` |
| `value_text` | TEXT NULL | A readable projection: `3`, `true`, `2026-12-12`, a UUID |
| `value` | BLOB NULL | `kastalia.model.v1.PropertyValue`, protobuf |

The primary key is `(node, key, member)`. A removed property or member keeps its row with `type`,
`value_text` and `value` set to `NULL`, as a tombstone; readers filter `value IS NOT NULL`. A
multi-valued property has one row per member, so two devices that each add a different member both
keep theirs. The app's domain model names a member as `key/member`.

Plugin bookkeeping uses the existing text rows with key `plugin` and member
`<package-id>.<device-key>.<card-key>`. The last two components contain no dots.
Each member merges independently and uses the same removal tombstone as any
other property. Full backups and sync include these rows. Ordinary queries and
exports omit them. See [plugin properties](plugins.md#properties-and-history).

Graph plugin preferences use the [hidden project page](#typst-projects) as
their stable owner. The key is `plugin` and the member is
`settings/<package-id>/<schema>/<field-id>`. The text starts with `t:` for
literal text, `b:` for `true` or `false`, or `i:` for a signed decimal integer.
Reset writes a property tombstone. The shared page can exist without files.
Reading defaults creates no rows. Credentials never enter this format.

**`value` is authoritative.** `type` and `value_text` are projections that the app writes in the
same row, for SQL queries such as `WHERE key = 'status' AND value_text = 'done'`. A reader that
meets a `PropertyValue` variant it doesn't know should fall back to `value_text`.

The page property `parent` (a `node`, holding a page's ID) files a page under another page, as
`Projects/Acme` sits under `Projects`; see [Page Namespaces](#page-namespaces).

A node's own tags are the multi-valued `tags` property: one member per tag, keyed by the lowercase
tag, with the tag as written as its `text` value (empty means the member key). A page's description
is the `text` property `description`. Both are ordinary property rows, so the metadata needs no
table of its own; see [architecture](architecture.md#metadata).

The app reads the page property `favorite` (a checkbox) to pin pages to the sidebar, and the block
properties `status`, `priority`, `scheduled`, `deadline` and the multi-valued `logbook` (one `clock`
per time log entry) as tasks; [tasks](tasks.md) describes them.

### `files`

Files attached to a page, to the Typst project, or beside a block's text. Files in a block's text are
written there instead, as `#file(…)` calls, and have no row; see [Inline Markup](#inline-markup). A row holds the file's metadata only. The bytes live in the
graph's blob store under the file's hash, never in SQLite or the change log.

| Column | Type | Meaning |
| --- | --- | --- |
| `id` | TEXT PK | The file's UUIDv7 |
| `node` | TEXT | The page or block it is attached to |
| `hash` | TEXT | The lowercase hexadecimal SHA-256 of the bytes: the blob's address |
| `name` | TEXT | The file name as attached, such as `diagram.png` |
| `mime` | TEXT | The media type, such as `image/png`, guessed from the extension |
| `size` | INTEGER | The size in bytes |
| `created_at` | INTEGER | When the row was first written, in Unix milliseconds |
| `deleted_at` | INTEGER NULL | Set when the file was detached; the row stays as a tombstone |

When `mime` is empty or `application/octet-stream` (ASCII case-insensitive), readers infer the
type from the file name extension. Unknown extensions resolve to `application/octet-stream`.
A specific stored type takes precedence. This lookup leaves SQLite and wire values unchanged.

Readers filter `deleted_at IS NULL`. A file on a deleted node keeps its row, so it comes back when
the node is undeleted. Two files with the same bytes share one blob.

### Blobs

The app's blob store is the `files` folder of the graph's own folder, beside `graph.db`. A loose
database keeps a folder named after it beside it, such as `notes.files` for `notes.db`.
A blob is the file `<folder>/<first two hash characters>/<hash>`, holding the exact bytes, with no
extension. Blobs are written to a temporary file and renamed into place, so a blob is always whole,
and they are never changed. A reader can verify a blob by hashing it.

A file the app adds is renamed into place before the disk confirms its bytes, so it shows as soon as
it is copied. Until then an empty file named by its hash stands in `.unconfirmed`, made before the
rename. When a graph opens, the app reads every blob still named there through: a whole one is
confirmed, and one a power cut damaged moves to `.damaged`, laid out like the store, which is purged
with the trash. Its file shows as a red card until the same bytes are added again. Blobs that arrive
in any other way, such as through sync, are confirmed before the rename.

Detaching a file or replacing a drawing leaves its bytes available for undo. On opening
a graph, the app keeps bytes referenced by live nodes, hidden nodes and deferred operations.
A graph linked to any server or hosting peers also keeps the bytes named in its retained
history for relay. Disconnecting the last link ends that extra retention unless the graph
still hosts peers.

Collection moves unused blobs to the trash and purges them on a later collection after
at least 30 days there. Linking a graph before purge restores the bytes its history names
even if they have spent more than 30 days in the trash. If the bytes are already gone,
the original operation can still sync once a newer write supersedes its references.

File > Unused Files… lists the files that only deleted blocks and pages hold, one per blob
(`kastalia_domain::file_block::unused`), with their size and the page they were on. Restore
undeletes the top of what was deleted, as one edit. Delete All Permanently
(`Workspace::purge_unused`) removes their bytes and empties the trash at once; undoing the delete
of a block that held one then brings it back with a missing file.

A store that cannot list its blobs, such as a bucket, collects nothing yet. Builds with
the `s3` feature of `kastalia-blobs` can keep blobs in an S3-compatible bucket under
`<prefix>/<first two hash characters>/<hash>`, with a local cache laid out like the folder.

Every blob root carries a stamp, `kastalia-blobs.format` at its top (an object under the prefix in a
bucket), holding `kastalia.blobs <version>`. It is the root's Harmos layout: this build writes
version 1, the layout every release has written. A root without a stamp was written before stamps
existed, so it opens as version 1 and gains the stamp. A root stamped with a newer version or
another format is refused without being touched. A read-only reader checks the stamp but never
writes it. The in-memory store declares `kastalia.blobs.memory`.

### Backups

`backups/` in a graph's folder holds copies of the database alone, made with `VACUUM INTO` and checked:
`graph-<UTC time>.db` while the app runs and `before-update-<UTC time>.db` before an update.

A `.kastalia-backup` file is a zip of the whole graph: `graph.db`, a copy of the database without its
sync state and server keys, and `files/<hash>` for each blob a node uses, deleted ones included. The
schema version in `graph.db` is the only version it has, so the [compatibility
rules](#compatibility-rules) apply to it. Restoring checks the database and every blob's hash.

### `refs`

References are derived from block text on every write, so they never disagree with `content`.

| Column | Type | Meaning |
| --- | --- | --- |
| `source` | TEXT | The block whose text holds the reference |
| `position` | INTEGER | Order within the block |
| `target_name` | TEXT | The referenced title, as written in the text (`Projects/Acme` for a namespaced page), trimmed, lowercased and with no spaces around `/` |
| `kind` | TEXT | `link` for `[[Page]]`, `tag` for `#tag` or `#tag("Multi Word")` |

A reference can name a page that does not exist yet. A top-level page resolves by joining on
`pages.name`; a namespaced one resolves by walking its `parent` chain:

```sql
SELECT p.title, b.content
FROM refs r JOIN blocks b ON b.id = r.source JOIN pages p ON p.id = b.page
WHERE r.target_name = 'rust';
```

### `changes`

The append-only operation log. Each committed edit, undo or redo adds one row per field-level
operation, inside the same transaction as the rows it changed. Undo is not a snapshot restore: it
logs the forward operations that put back only the fields the edit changed, such as a `place` back
under the old parent or a `text` with the old content.

| Column | Type | Meaning |
| --- | --- | --- |
| `seq` | INTEGER PK | Local order; strictly increasing, never reused |
| `device` | TEXT | The writing device's ID |
| `counter` | INTEGER | The device's operation counter; `(device, counter)` is unique |
| `hlc` | INTEGER | Hybrid logical clock: milliseconds in the high bits, a counter in the low 16 bits; never goes back on one device |
| `at` | INTEGER | Commit time |
| `actor` | TEXT | Who made the change: `local` for the desktop user, later `agent:<name>` |
| `cause` | TEXT | `edit`, `undo` or `redo` |
| `edit` | TEXT | The edit name, such as `insert_block`, for an `edit` cause |
| `batch` | INTEGER | The `counter` of the first operation of the same commit |
| `node` | TEXT | The node the operation is about |
| `op` | TEXT | `create`, `place`, `text`, `title`, `fold`, `value`, `delete`, `undelete` or `file` |
| `payload` | BLOB | `kastalia.model.v1.Op`, protobuf, with the operation's new values |
| `provisional` | INTEGER | Marks legacy snapshot rows and their temporary repairs until the original receipts have been recovered. These rows never enter the outbox. |

Schema 7 keeps the original operation identities and local sequence numbers. After the
pre-upgrade backup, migration replays originals and supplies missing baseline fields and
explicit visibility changes. A missing birth uses the old row's creation time. Other
unlogged fields use its update time. Negative or future dates fall back to the Unix
epoch for creation and to the creation time for updates. Only repairs that must
supersede a recorded operation can use a fresh clock. Each migration uses private
device ids for repairs, including snapshot repairs. Copies retain existing operations
unchanged and never use the repair ids to issue new ones. Joined copies recover
originals from receipt zero.
New replicas pull pages of originals from the start.

Upgrading a graph to schema 7 is one way. Opening it in a build with schema 7 writes the
pre-upgrade backup and then migrates it, and older builds refuse the upgraded file. When a
graph syncs with a server, sync every device first, then upgrade the app and the server
together. Delete Everywhere is hidden for a graph that syncs with more than one server.

To follow a graph live, remember the last `seq` you processed and poll
`SELECT seq, node, op, payload FROM changes WHERE seq > ? ORDER BY seq`. Rows with the same `(device, batch)`
came from one commit. The `refs` table and other derived indexes are never logged.

The version 2 log, which listed touched nodes per commit, is kept unchanged as `legacy_changes`.

### Merge and sync tables

- `ledger` identifies each winning operation by HLC, device and counter for an entity,
  field, key and member. It includes removals. `movements` holds outline and namespace
  history in version order, including skipped moves. `contributions` indexes the update
  time of each node by its current page.
- `sync_state.role` and `host_receipts` are from versions that shared a graph from its own database.
  Opening such a graph moves it to the app's own server.
- `sync_links` holds server, account, graph, generation, role, host name, status, contiguous
  cursor and any legacy snapshot cut. Each server account has its own row, and the app's own
  server is called `this-device`. `sync_acks` maps
  original ids to that link's receipts. A push acknowledgement alone leaves the cursor
  unchanged. `sync_refusals` can park an operation per link. Each log reader tracks
  the still-pending ranges of local sequence numbers and the last position scanned.
  A reset increments `sync_state.outbox/<link>` in the same transaction as clearing
  receipts so readers discard stale ranges, even when the generation stays the same.
- `deferred` holds future envelopes outside the accepted log until their physical clock
  is within five minutes. A pull can advance once these bytes and its receipt are durable.

## Typst Projects

The [project](typst.md) lives in `typst/` beside `graph.db`, or `notes.typst/` beside
`notes.db`. The registry includes it and the adjacent `graph.typst-state` or `notes.typst-state`
in graph moves and trash. Other extensions keep the complete database name, for example
`notes.sqlite.typst-project/` and `notes.sqlite.typst-project-state`. The JSON state records
the carrier and device ids, the common SHA-256 hashes, pending restores and local publication
counters by path. After the first successful file sync a private `.kastalia-owner` names the carrier.
When the database, state and marker agree and the project is disjoint from the personal folder,
deletion takes only files matching their last synced hashes, along with the marker and state.
It removes project directories only when empty. Attachments and backups shared with another
registered graph stay on disk. Beside `graph.db`, deletion takes `files/` and `backups/` only
in a dedicated graph folder. If the folder also contains unrelated items, the registry leaves
those two directories in place and reports them. A loose `notes.db` still uses the specific
`notes.files/` and `notes.backups/` directories.

The marker and temporary holding directories stay out of the overlay and sync.
Reconciliation refuses state belonging to another graph. This file stays outside
the synced tree. SQLite snapshots include the committed
rows. A `.kastalia-backup` file adds the blob store; the editable folder requires a separate copy. Server
backup archives include uploaded blobs alongside the relay database.

The graph's `bibliography.yml` is an ordinary project attachment. Its keys and entries
live entirely in [Hayagriva YAML](typst.md#bibliography). Personal sources enter the
graph only when explicitly copied.

The carrier is an ordinary non-journal page with UUIDv5 derived from the graph id and
`typst`. The store supplies the reserved id to the domain graph. `Graph::is_project` recognizes
that id and its outline descendants even if an older client renames or deletes the page.
Ordinary edits cannot target them. Reconciliation restores a deleted carrier, and incoming
sync operations still apply. Omit this subtree from user-facing listings. Each project file is attached
directly to it. The file id is UUIDv5 of the carrier id and the exact slash-separated relative
path, which also goes in `files.name`. See [sync](sync.md#typst-projects) for reconciliation.

## Page Namespaces

A named page can sit under another named page. The link is the child's `parent` page property, a
real relation by ID, and the only record of where the page sits: the page stores just its own name,
and its title, `Projects/Acme`, is built from the chain above it. Renaming or moving a page carries
the pages under it along without touching them. Journal pages have no parent and are no one's
parent. Pages under a page are read with:

```sql
SELECT c.id, c.title
FROM properties p JOIN pages c ON c.id = p.node JOIN nodes n ON n.id = c.id
WHERE p.key = 'parent' AND p.member = '' AND p.value IS NOT NULL
  AND p.value_text = ? AND n.deleted_at IS NULL;
```

- **Slash titles create the path.** Opening `Projects/Acme/Q1` (by following a reference, typing it
  in search, or through the graph service) creates whichever of `Projects`, `Acme` under it and
  `Q1` under that are missing, each named by its part, as one undoable edit. Parts are trimmed, and
  a title with an empty part, such as `a//b` or a URL, stays flat. Pages created above another take
  a UUIDv5 of the graph ID and `namespace/<title>`, so two devices that open the same new path
  offline create the same pages. References in block text keep naming the whole title,
  `[[Projects/Acme]]`, and follow a rename or move of any page on the path.
- **Renaming moves.** Renaming a page to `Areas/Notes` names it `Notes` and files it under `Areas`,
  creating `Areas` when missing; a title without `/` takes it to the top level. A rename under the
  page itself is refused.
- **Older graphs are upgraded on open.** Before version 6 a page stored its whole title. Opening a
  graph gives every page whose stored name is still a slash title its own name and files it under
  the pages that title names, creating the missing ones, as one edit by the `upkeep` principal, so
  no undo reverts it and it syncs like any edit. A page filed under a parent whose title its own
  does not start with keeps its name under that parent. Two pages that would end up with one title
  keep apart with a number, as `Acme (2)`. A replica leaves this to its server.
- **Readers stay tolerant.** A `parent` that names a deleted page, a block, a journal or the page
  itself counts as none, so the page shows at the top level. Two devices that each move a page under
  the other can make a cycle; the app then shows the page with the lowest ID in the cycle at the
  top level. Deleting a page leaves its child pages in place, at the top level until an undo.
- **Logseq imports.** A Logseq DB page under another page (its `block/parent`) comes over with its
  whole path as its title, such as `Projects/Acme`, and is then named and filed like an older page.

The `parent` property needs no schema change: it is an ordinary property row, logged as a `value`
operation, so version 4 graphs carry namespaces as they are.

## Inline Markup

Block text uses Typst markup:

| Markup | Meaning |
| --- | --- |
| `*strong*` | Strong |
| `_emph_` | Emphasis, only at word boundaries, so `snake_case` stays literal |
| `` `raw` `` | Raw text; nothing inside is markup or a reference |
| `$math$` | Typst math, typeset; spaces inside both dollars make display math; nothing inside is markup or a reference. A formula that uses `#` code is typeset in the sandbox, like a function call |
| `[[Page]]` | Link to a page |
| `#tag`, `#tag("Multi Word")` | Tag, a reference to the page of that name |
| `#today`, `#yesterday`, `#tomorrow`, `#time`, `#page.title` | A template variable, filled in when a template is inserted |
| `@label`, `@label[text]` | A reference to the block whose `label` property is `label`: it shows that block's text, or `text` |
| `#embed(<label>)`, `#embed("Page")` | As the whole block: the labelled block with its children, or the page's blocks, in place |
| `#time(12:34)`, `#time(12:34, <label>)` | A position in a recording, optionally naming the recording by its label |
| `#file("blob:<hash>", name: "plan.pdf", size: 48213)` | A file, shown as a card where it stands (see below) |
| `#name[…]`, `#name(…)`, `#name(…)[…]` | A Typst function call: a name directly followed by a bracket or parenthesis (see below) |
| `= `, `== ` … `====== ` at the start | The block is a heading of that level |
| `+ ` at the start | The block is an item of a numbered list; a run of such siblings counts from 1 |
| `\*`, `\_`, `` \` ``, `\$`, `\#`, `\[`, `\]`, `\=`, `\+`, `\~`, `\\` | The literal character |
| ```` ```lang ```` … ```` ``` ```` | A fenced raw block, when it is the whole block: the first line names the language, the lines up to the closing fence are raw text with no markup or references. A `d2` block is drawn as a [D2](https://d2lang.com) diagram and a `drawing` block as a handwritten drawing (one line per stroke; see the architecture notes); any other language is shown as code |

**Files.** `#file(…)` opens with the blob the file's bytes are stored under, as `"blob:<hash>"` with a
lowercase hexadecimal SHA-256, then gives its `name` and its `size` in bytes. `type` gives the media
type when the name's extension does not, `caption` a caption, and `drawing` the annotations of an
image: a drawing's lines, starting with the image's `size W H` in pixels, as one escaped string. The
call stands on one line, anywhere in the text but raw text and math, any number to a block. A call
with an argument this version does not know is left to Typst, so nothing written by a newer version
is lost. Collection and sync find a file's bytes by the `blob:` name. Up to version 0.1.9 a file was a
block of its own, a `file` fence with `source`, `caption` and drawing lines beside a row in `files`;
a graph without the `meta.files` mark `inline` is backed up and converted once when it is opened.

**Timestamps.** Write `MM:SS` or `H:MM:SS`. The first field takes one or more decimal digits.
In two fields minutes may exceed 59. Every later field takes exactly two digits from 00 to 59.
An optional decimal fraction of one to three digits gives fractions of a second. For example,
`#time(90:00.5)` displays as `1:30:00.500`. Labels omit zero hours and zero fractions and show
nonzero fractions with three digits. The position must fit in unsigned 64-bit milliseconds.

Spaces may surround either argument and the comma. The only optional argument is one `<label>`
(or, in text from before labels, `((uuid))`). It counts as a block reference for backlinks and
Markdown `id::` lines.
Markdown preserves the call. Invalid times, other arguments and trailing content brackets leave
the call to Typst. Bare times, escaped hashes, raw text, math and fences hold no timestamps.

An explicit reference names a block that holds an audio or video file, on any page. If the target is missing
or is not a recording, the timestamp stays unbound. Without a reference, the closest enclosing
recording wins. Otherwise the timestamp uses the last recording before its block in depth-first
page order, including folded branches and skipping deleted blocks.

**Tags, variables and Typst calls.** Block text is plain Typst. `#` enters code mode: a name
directly followed by `[` or `(` is a function call, and a bare `#name` is a variable. Kastalia
defines a variable for each tag, so `#rust` tags a block and stays valid Typst. A bare tag is a
Typst identifier with at least one letter (`#rust`, `#café`, `#v2`, `#to-do`, `#a_b`); the first
other character ends it, and a hyphen at the end belongs to the text after it. A name Typst or
Kastalia already defines is not a tag: `#today`, `#yesterday`, `#tomorrow`, `#time` and
`#page.title` are template variables, and Typst's own names such as `#quote`, `#red` or
`#sym.arrow` are typeset like a call. Any other title, with spaces, slashes, only digits or one of
those names, is written with the `tag` function, `#tag("Multi Word")` or `#tag("quote")`.
Completion, renames, Markdown habits (typing `#quote ` or `#[[Two Words]]`) and imports write that
form for such titles, and opening a graph written before converts its text once (a backup is
taken first): `#[[…]]` tags become `#tag("…")` and `<% today %>` placeholders `#today`. So
`#strike[old]` is a call and `#rust [1]` a tag followed by text. A `#` before a digit (`#42`),
inside raw or math, or escaped as `\#` is never a tag. Arguments are Typst code: strings, nested parentheses and content blocks
must balance, and a call that is never closed stays text.

These calls are drawn as styled text, with their content read as markup again:

| Call | Drawn as |
| --- | --- |
| `#strong[…]`, `#emph[…]` | Strong, emphasis |
| `#strike[…]`, `#underline[…]` | Struck through, underlined |
| `#highlight[…]`, `#highlight(fill: <colour>)[…]` | Highlighted, in Typst's yellow or the colour given |
| `#text(fill: <colour>)[…]` | Text in that colour |
| `#link("https://…")[…]`, `#link("https://…")` | A link to the address, labelled with the content or the address |
| `#quote[…]` | The content in quotation marks |
| `#sub[…]`, `#super[…]` | Subscript and superscript, when every character has a Unicode form; otherwise Typst sets it |

A colour is a Typst named colour (`red`, `blue`, `eastern`…), `rgb("#rrggbb")` with optional alpha,
`rgb("#rgb")` or `rgb(r, g, b)`. Any other call, or one of these with other arguments, is typeset by
Typst and shown inline like a formula, with its source while the block is edited. It runs in a
worker process with only the [project](typst.md) files and no packages, network or clock, which is stopped after 3
seconds or once it holds 512 MB; a call that fails shows its source underlined, with Typst's message
on hover. PDF export runs only calls that typeset in that sandbox and prints the rest as source.

**Block references.** A block is referenced the way Typst references a labelled element. A
referenced block carries a readable label in its text property `label`, such as `acme-kickoff`,
made from its first words the first time something references it (`-2`, `-3` and so on keep it
unique) and renamable, which rewrites the references. `@acme-kickoff` shows the block's text,
`@acme-kickoff[the kickoff]` shows the text given, and a block written as `#embed(<acme-kickoff>)` or
`#embed("Projects/Acme")` embeds the block or the page. A label is a Typst label name (letters,
digits, `_`, `-`, `.` and `:`, not ending in `.` or `:`). Where two blocks carry one label,
references go to the one with the lower id and the app marks the other. `[[Page]]` links are the one
form that is not Typst. The older `((uuid))` reference still resolves; opening a graph written before
labels (`meta.block_refs` absent) takes a backup and converts once: each referenced block gets a
label, `((uuid))` becomes `@label`, `{{embed ((uuid))}}` becomes `#embed(<label>)`,
`{{embed [[Page]]}}` becomes `#embed("Page")` and a timestamp's `((uuid))` becomes `<label>`. An
`@name` written before that, such as a mention, is escaped as `\@name` so it stays text. Imports
do the same after they rewrite Logseq's ids. Markdown export writes Logseq's forms back:
`((uuid))`, `[text](((uuid)))` and `{{embed …}}`, with `id::` on referenced blocks.

**Typing it.** Shortcuts wrap the selection: Ctrl+B bold, Ctrl+I italic, Ctrl+U underline,
Ctrl+Shift+S strikethrough, Ctrl+Shift+H highlight and Ctrl+Shift+K link (Cmd on macOS), and the same
buttons show over a selection. Slash commands such as `/heading-2`, `/numbered-list`,
`/highlight` and `/colored-text` write the markup, and typing a `#` name offers the functions drawn
as text. Markdown habits typed or pasted convert as they complete: `**x**` to `*x*`, `~~x~~` to
`#strike[x]`, `==x==` to `#highlight[x]` and `[label](url)` to `#link("url")[label]`. Logseq and
Markdown imports convert the same forms and headings, and Markdown export writes them back.

## Protobuf Messages

The parts of the format that need to evolve compatibly are protobuf, defined in
`proto/kastalia/model/v1/`:

- `property.proto`: `PropertyValue`, `Date` and `Clock`, a task's time log entry.
- `op.proto`: `Op`, one field-level operation, and its variants.
- `change.proto`: `Change`, `NodeChange` and their enums, for the version 2 log in `legacy_changes`;
  `NodeKind` is shared.

These are the same types the agent and plugin API will exchange, through Harmos operations, so a
tool that reads the log and a plugin that receives events decode the same messages. Rust bindings
are checked in at `crates/kastalia-protocol/src/model/v1.rs`. `mise run generate` rewrites them, and
`mise run generate --check` fails if they drift from the proto files.

## Compatibility Rules

Within a schema version, the schema itself never changes, and the data only grows:

1. **Tables, columns and indexes are added with a new schema version** whose step only adds them,
   so the fingerprint `storage.lock` pins for each released version stays true. Columns are added
   with a default. Readers must select columns by name and ignore unknown tables and columns.
2. **Existing columns keep their name, type and meaning.** Nothing is renamed or repurposed in place.
3. **Enumerated text values may grow.** For example, a new `kind`, `type` or `cause` may appear.
   Readers must skip rows with values they don't know instead of failing.
4. **Protobuf follows wire and JSON compatibility** (`buf breaking` with `WIRE_JSON`). Field numbers
   and names are never changed or reused, and removed fields are `reserved`. New fields and new
   `oneof` variants are added with new numbers. Enums keep `*_UNSPECIFIED = 0` and only gain values.
   Readers keep unknown fields and treat an unknown `oneof` variant as absent. `mise run breaking`,
   part of `mise run check` in CI, compares the proto files with the released `main` branch.
5. **The change log is append-only.** `seq` never goes backwards and rows are never rewritten.
6. **Writers keep what they cannot read.** The app rewrites only the property rows whose value
   changed. A row it cannot decode, or a known value with fields it does not know, keeps its stored
   bytes until the property is set again, so an older build never erases what a newer one wrote.

Anything else, such as dropping a column or changing what a value means, needs a new schema
version:

- Before migrating, the app copies the database next to itself as `<name>.v<old>-backup.db.bak`
  (with `VACUUM INTO`), so the graph as the older build left it survives.
- The app migrates forward in place, in one transaction, through every step in order. Each step is
  in `schema.rs` and is never edited once released.
- `schema_version` and `user_version` move together, after the migration commits.
- An app refuses to open a graph whose version is newer than it knows, so an old build never
  damages a newer graph.
- Each version's migration and any change to these rules are recorded here.
- Every schema version from 4 on has a golden fixture graph, recorded by a released build, in
  `crates/kastalia-storage/tests/fixtures`. The tests migrate a copy of each one to the current
  version and check it reads back the same graph.
- Each crate that owns a layout commits a Harmos `storage.lock`: `crates/kastalia-storage/storage.lock`
  for the database and `crates/kastalia-blobs/storage.lock` for blob roots. It pins a fingerprint
  per released layout version (for the database, every table, index and trigger definition with
  the user version and application id). Harmos's `conformance::formats::check` fails when a layout
  changes without a version bump, when a released version disappears, or when a database upgraded
  from the version 1 fixture differs from a fresh one. A new version is appended to the lock with
  `HARMOS_UPDATE_LOCK=1 cargo test -p kastalia-storage --test integration layout`; existing entries
  never change.
- No downgrade steps are declared. Going back to an older build means opening the backup the
  migration left, so `StorageLayout::downgrade` refuses as irreversible.

Harmos's managed graph and the workspace's undo history live in memory only, so no `graph.edit`
transaction revision is ever written. Once Kastalia persists that journal or its snapshots, each
released revision of `Edit` is kept as a `Superseded` shape registered with
`StateCatalog::superseded`, so older journal entries upgrade on replay instead of refusing the root.

## History

| Version | Change |
| --- | --- |
| 1 | Integer IDs, one `nodes` table, untyped property text. |
| 2 | UUIDv7 IDs; `pages`, `blocks`, typed protobuf properties, ordered `refs`, `changes` log, `meta`, WAL. Migrating re-keys every node with a fresh UUIDv7, in the old ID order. |
| 3 | Ready for sync: graph and device IDs in `meta`; `blocks.order_key` replaces `position`; `nodes.deleted_at` and `deleted_with` tombstones; `properties.member` with nullable values as tombstones; an operation log with `(device, counter)`, `hlc`, `actor`, `batch`, `Op` payloads and `server_seq`; empty `sync_state`. Migrating spreads order keys over each parent's children in their old order, keeps the old log as `legacy_changes`, and mints the graph and device IDs. |
| 4 | Attached files: the `files` table, a `file` operation (`SetFile`) in the log, and blobs in the `.files` folder beside the database. Migrating adds the empty table. |
| 5 | The peer-to-peer sharing tables go; a graph's access list lives with the server that shares it. |
| 6 | Pages store their own names: `pages.title` holds `Acme`, not `Projects/Acme`, and `meta.page_names` is `own`. The tables keep their shape; the workspace renames older pages when it opens the graph. |
| 7 | Field ledger, ordered movement history and inverses, indexed page times, link receipts, deferred operations and host receipt log. |

## Sync Readiness

Each linked server has its own receipt order. The engine relays originals between links using
the [merge rules](sync.md#field-versions). Disconnecting marks a link inactive and preserves
its progress for the same server account. A different account starts with an empty cursor.

- **Device ID in the graph file.** `claim_device` changes `meta.device_id` when it detects a
  different file identity. This does not authenticate the writer.
- **Operation set.** The log has `create`, `place`, `text`, `title`, `fold`, `value`, `delete` and
  `undelete`, plus `file` since version 4. There is no `SetJournal`, because the journal day is set only at creation.
- **Create over a tombstone.** A repeated birth leaves the deletion register alone. Redo
  of creation emits an explicit undelete.
- **Tombstone shape.** A deleted subtree keeps its shape: only its root leaves its parent's children,
  and `deleted_with` records the root, so an `undelete` brings back exactly what one delete took.
- **Undo.** Workspace compensations check ownership of each field before issuing fresh
  operations through Harmos. Undo and redo stay personal to each principal for the open session.
  The workspace reserves 1,024 steps across both stacks for the person. Other principals
  share a second 1,024 steps. Each pool evicts its oldest step first. Plugin bookkeeping
  only enters the durable operation log and takes no space in either pool.
- **Multi-valued properties.** Tags use one member row per tag with a null value for removal.
- **Journal IDs.** Only journal pages created from version 3 on derive their ID. Existing journal
  pages keep their UUIDv7 rather than being re-keyed, since every reference, property and log entry
  points at them.
- **Files.** File rows sync as `file` operations, last writer wins per file, with `deleted_at` as
  the tombstone. A file belongs to one node for its whole life; moving it means detaching it and
  attaching a new row.
