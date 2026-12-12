# Storage Format

A Syllogos graph is one SQLite file. The schema is plain, documented and versioned, so agents,
scripts and other tools can read a graph directly, including while the app has it open. This
document is the contract for those readers. The source of truth is
`crates/syllogos-storage/src/schema.rs`.

Syllogos does not store its graph as an opaque key-value log, as Datascript-based outliners do.
Every page, block, property and reference is a row you can query with ordinary SQL.

## Opening a Graph

- The app opens the database in **WAL mode** (`PRAGMA journal_mode = WAL`). Readers never block the
  writer, and a reader only ever sees whole committed transactions. Every app change, including undo
  and redo, is one transaction.
- Readers should open the file read-only, for example `sqlite3 -readonly graph.db` or
  `file:graph.db?mode=ro` as a URI. They should also set a busy timeout.
- `PRAGMA application_id` is `0x53594C4C` ("SYLL").
- `meta.schema_version` holds the schema version as text. `PRAGMA user_version` holds the same
  number. A reader should refuse a version newer than the one it understands.

Only the app writes. Tools that want to change a graph go through the app's edit API, which records
each change in the undo history. Writing rows behind the app's back is not supported: the app's
in-memory mirror would overwrite those rows.

## Identifiers

Every node has a **UUIDv7**, stored as canonical lowercase hyphenated text, such as
`019b1f2e-7c4a-7d10-9a3b-6f0c2d4e8a11`. IDs are minted when a node is created and never change or
get reused, and undo and redo bring back the same ID. A UUIDv7 starts with its creation time in Unix
milliseconds, so sorting by ID sorts by creation time.

## Tables

All times are Unix milliseconds (UTC).

### `meta`

| Column | Type | Meaning |
| --- | --- | --- |
| `key` | TEXT PK | `schema_version` or `application` |
| `value` | TEXT | The value |

### `nodes`

Every page and block has one row here. Deleting a node cascades to its page or block row, its
properties and its references.

| Column | Type | Meaning |
| --- | --- | --- |
| `id` | TEXT PK | UUIDv7 |
| `kind` | TEXT | `page` or `block` |
| `created_at` | INTEGER | Taken from the UUIDv7 |
| `updated_at` | INTEGER | Last write of any of the node's rows |

### `pages`

| Column | Type | Meaning |
| --- | --- | --- |
| `id` | TEXT PK | The node |
| `title` | TEXT | The title as written |
| `name` | TEXT | The title trimmed and lowercased; references match on it |
| `journal_day` | INTEGER NULL | `YYYYMMDD` for a daily journal page |

Titles are unique by `name` within a graph.

### `blocks`

| Column | Type | Meaning |
| --- | --- | --- |
| `id` | TEXT PK | The node |
| `page` | TEXT | The page at the root of its parent chain |
| `parent` | TEXT | The parent page or block |
| `position` | INTEGER | Zero-based index among its parent's children |
| `content` | TEXT | Block text with inline markup (see below) |
| `collapsed` | INTEGER | 1 when its children are folded |

The outline of a page is the tree of `parent` links, with siblings ordered by `position`.

### `properties`

| Column | Type | Meaning |
| --- | --- | --- |
| `node` | TEXT | The page or block |
| `key` | TEXT | Property name, such as `favorite` |
| `type` | TEXT | `text`, `number`, `checkbox`, `date` or `node` |
| `value_text` | TEXT | A readable projection: `3`, `true`, `2026-12-12`, a UUID |
| `value` | BLOB | `syllogos.model.v1.PropertyValue`, protobuf |

**`value` is authoritative.** `type` and `value_text` are projections that the app writes in the
same row, for SQL queries such as `WHERE key = 'status' AND value_text = 'done'`. A reader that
meets a `PropertyValue` variant it doesn't know should fall back to `value_text`.

The app reads the page property `favorite` (a checkbox) to pin pages to the sidebar.

### `refs`

References are derived from block text on every write, so they never disagree with `content`.

| Column | Type | Meaning |
| --- | --- | --- |
| `source` | TEXT | The block whose text holds the reference |
| `position` | INTEGER | Order within the block |
| `target_name` | TEXT | The referenced title, normalized like `pages.name` |
| `kind` | TEXT | `link` for `[[Page]]`, `tag` for `#tag` or `#[[Multi Word]]` |

A reference can name a page that does not exist yet. Join on `pages.name` to resolve it:

```sql
SELECT p.title, b.content
FROM refs r JOIN blocks b ON b.id = r.source JOIN pages p ON p.id = b.page
WHERE r.target_name = 'rust';
```

### `changes`

The append-only change log. Each committed edit, undo or redo adds one row, inside the same
transaction as the rows it changed.

| Column | Type | Meaning |
| --- | --- | --- |
| `seq` | INTEGER PK | Strictly increasing; never reused |
| `at` | INTEGER | Commit time |
| `principal` | TEXT | Who made the change; `local` for the desktop user |
| `cause` | TEXT | `edit`, `undo` or `redo` |
| `edit` | TEXT | The edit name, such as `insert_block`, for an `edit` cause |
| `payload` | BLOB | `syllogos.model.v1.Change`, protobuf |

To follow a graph live, remember the last `seq` you processed and poll
`SELECT seq, payload FROM changes WHERE seq > ? ORDER BY seq`. Each `Change` lists the touched node
IDs, whether each was upserted or deleted, and its kind. Read the current rows for the new values.
The log doesn't copy node contents. This keeps it small, and it stays independent of the app's
internal edit model.

## Inline Markup

Block text uses Typst-style markup:

| Markup | Meaning |
| --- | --- |
| `*strong*` | Strong |
| `_emph_` | Emphasis, only at word boundaries, so `snake_case` stays literal |
| `` `raw` `` | Raw text; nothing inside is markup or a reference |
| `$math$` | Math, shown in a math style; nothing inside is markup or a reference |
| `[[Page]]` | Link to a page |
| `#tag`, `#[[Multi Word]]` | Tag, a reference to the page of that name |
| `\*`, `\_`, `` \` ``, `\$`, `\#`, `\[`, `\\` | The literal character |

**Why `#` is a tag and not Typst code.** In Typst, `#` enters code mode, as in `#let` or
`#link(...)`. Syllogos block text is notes, not a Typst document. Tags are the main way an outliner
files those notes, and they are typed far more often than code would be. So `#` followed by a word is
a tag, and Typst code mode isn't supported. A `#` inside a word (`issue#42`), inside raw or math, or
escaped as `\#` is literal. If Syllogos later evaluates a subset of Typst, it will use a syntax that
can't collide with existing tags.

## Protobuf Messages

The parts of the format that need to evolve compatibly are protobuf, defined in
`proto/syllogos/model/v1/`:

- `property.proto`: `PropertyValue` and `Date`.
- `change.proto`: `Change`, `NodeChange` and their enums.

These are the same types the agent and plugin API will exchange, through Harmos operations, so a
tool that reads the log and a plugin that receives events decode the same messages. Rust bindings
are checked in at `crates/syllogos-protocol/src/model/v1.rs`. `mise run generate` rewrites them, and
`mise run generate --check` fails if they drift from the proto files.

## Compatibility Rules

Within a schema version, the app only adds:

1. **Tables and columns may be added** with a default, and indexes may be added. Readers must
   select columns by name and ignore unknown tables and columns.
2. **Existing columns keep their name, type and meaning.** Nothing is renamed or repurposed in place.
3. **Enumerated text values may grow.** For example, a new `kind`, `type` or `cause` may appear.
   Readers must skip rows with values they don't know instead of failing.
4. **Protobuf follows wire and JSON compatibility** (`buf breaking` with `WIRE_JSON`). Field numbers
   and names are never changed or reused, and removed fields are `reserved`. New fields and new
   `oneof` variants are added with new numbers. Enums keep `*_UNSPECIFIED = 0` and only gain values.
   Readers keep unknown fields and treat an unknown `oneof` variant as absent.
5. **The change log is append-only.** `seq` never goes backwards and rows are never rewritten.

Anything else, such as dropping a column or changing what a value means, needs a new schema
version:

- The app migrates forward in place, in one transaction, through every step in order. Each step is
  in `schema.rs` and is never edited once released.
- `schema_version` and `user_version` move together, after the migration commits.
- An app refuses to open a graph whose version is newer than it knows, so an old build never
  damages a newer graph.
- Each version's migration and any change to these rules are recorded here.

## History

| Version | Change |
| --- | --- |
| 1 | Integer IDs, one `nodes` table, untyped property text. |
| 2 | UUIDv7 IDs; `pages`, `blocks`, typed protobuf properties, ordered `refs`, `changes` log, `meta`, WAL. Migrating re-keys every node with a fresh UUIDv7, in the old ID order. |
