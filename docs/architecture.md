# Architecture

Syllogos is eleven crates with dependencies pointing down the list, plus the client SDKs in `sdk/`.

| Crate | Owns |
| --- | --- |
| `syllogos-protocol` | Protobuf messages for the evolving parts of the format (property values and the change log) and the gRPC graph service |
| `syllogos-domain` | The `Graph` of nodes, the inline markup parser and the `Edit` transaction |
| `syllogos-storage` | The SQLite schema, its migrations and the `Store` that mirrors the graph |
| `syllogos-blobs` | Content-addressed stores for attached files' bytes: a local folder, or an S3 bucket behind the `s3` feature |
| `syllogos-math` | Typesetting `$math$` formulas with Typst into cached coverage masks, with the bundled New Computer Modern Math font |
| `syllogos-export` | Writing a page as a Typst document and exporting it to PDF or PDF/A-2b with bundled fonts |
| `syllogos-registry` | The graph list and graph folders: names, paths, the default graph, optional remotes with secrets in the system keychain, moving and trashing graphs |
| `syllogos-runtime` | The `Workspace`, which composes Harmos managed state with the store and the blob store |
| `syllogos-import` | Readers for other outliners' graphs, starting with Logseq DB graphs, and the neutral outline they read into |
| `syllogos-engine` | The call-level `Graph` API over a workspace, the gRPC `GraphServer` and its host queue, and the headless `syllogos-serve` binary |
| `syllogos-gui` | The `syllogos` binary: GPUI views, themes and settings, and no graph state of its own |

## Graph

Pages and blocks are both `Node`s. A page has a title, a block has content, and both
have ordered children, a collapsed flag and typed properties. Journal pages carry a
`YYYYMMDD` key. Node ids are UUIDv7. References are parsed from block content, so
backlinks are derived, not stored as edits. A node can carry attached files: rows with the SHA-256
of the bytes, a name, a media type and a size. Attaching stores the bytes in the blob store first,
then commits the row as an `AttachFile` edit, so undo detaches it and redo finds the bytes again.

## Markup

`syllogos_domain::markup` tokenizes block text into styled runs: Typst's `*strong*`,
`_emph_`, `` `raw` `` and `$math$`, plus `[[Page]]` links and `#tag` / `#[[Multi Word]]`
tags. `#` always starts a tag; Typst code mode is not supported and `\#` writes a literal
hash. [Storage](storage.md#inline-markup) explains the choice.

## Math

`syllogos-math` lays out each formula with Typst and rasterizes it to a coverage mask at the
window's scale. A space after the opening and before the closing `$` makes display math, as in
Typst, which the view centres on a line of its own. Formulas are math only: an unescaped `#` is
refused, so a formula cannot run code, read files or fetch packages, and always finishes. The
`Formulas` cache keys on source, size and scale, and the GUI's `Math` keeps the tinted image per
theme colour, so a frame that draws a block again only looks both up; a new window scale or the
cache limit hands the old images back to the window. Formulas are set 1.2 times the text size so
their lowercase matches Roboto's x-height. The math font is bundled, so nothing is fetched or read
from the system.

## Export

`syllogos-export` writes a page as Typst: the title in Roboto Slab, the page's properties, then
the block tree as a nested list, set in Roboto on A4 in the light theme's ink. Block text goes in as
Typst string literals inside `#` expressions, so nothing a person typed becomes Typst syntax;
formulas go in as math and attached images as `image` calls, each with a fallback. Compiling runs
in a world with only that document, the bundled fonts (Roboto and its italic, Roboto Slab, Roboto
Mono, New Computer Modern Math) and the page's images from the blob store, so exports match on every
platform and work offline. When a formula or image fails, its fallback, the source as raw text or
an attachment line, is swapped in and the page compiled again. `typst-pdf` writes plain PDF or
PDF/A-2b; veraPDF accepts the PDF/A output. File > Export in the app saves the open page, or today's
journal from the journals stream.

## Edits and History

Every change is one `Edit` variant, such as `InsertBlock` or `MoveBlock`. Harmos checks
and applies it as a transaction on its managed `Graph` state and records it in history.
Each edit lowers to field-level operations (`Op`: create, place, text, title, fold, value,
delete, undelete), and applying an edit applies its operations. Its inverse is
`Edit::Patch`, the operations that put back only the fields the edit changed, so undo and
redo are exact and are themselves forward operations, as sync will need.

Siblings are ordered by fractional order keys (`order::between`), so edits carry a key
instead of an index and never renumber their siblings; `Graph::order_at` turns a position
into a key. Deleting moves a subtree into `Graph::tombstones` instead of dropping it, and
every query reads only live nodes.

The workspace calls Harmos's blocking API from the UI thread. The graph lives in the Harmos
state, and `Workspace::read` reads it in place, so undo history and the graph both live only
in Harmos. After a commit, undo or redo the workspace follows Harmos's feed of applied
transactions, the edit itself or the patch Harmos made for an undo, to bring the index and
SQLite up to date. Reads hold the state while they run, so they stay short, and an edit
cannot start inside one because edits take the workspace mutably.

The workspace checks an edit before committing it, so a refused edit returns a typed
`Error::Refused` and leaves no history entry.

Edits that people experience as one action are one edit, so one undo takes them back:
`SplitBlock` for Enter, `MergeBlock` for Backspace at the start of a block, `NestBlock` for
Tab under a folded sibling, and `ImportPage` for each imported page.

## Import

An importer reads another tool's graph into an `Outline` of pages and nested blocks, then
`outline::apply` turns each page into one checked `ImportPage` edit. Imported ids derive
from the graph id, the source tool and the source id, and journal days use the id the
workspace gives that day, so importing the same graph again adds only what is new and an
open journal day gains the imported blocks. A block deleted here after an import is not
brought back.

The Logseq reader opens `db.sqlite` read-only and walks Datascript's entity index from its
root record, then applies the datoms added since the tree was written, so only current
values come over. Text is converted from Markdown to Syllogos markup, `[[uuid]]` references
become `[[Title]]`, favorites stay favorites, and hidden pages and view blocks are left out.
Headings, queries, icons, assets and numbered lists have no Syllogos equivalent yet; the
import report counts them instead. The reader refuses schema majors it was not written for.

## Storage

After each accepted commit, undo or redo, the workspace writes the nodes it touched to
SQLite. The store keeps a mirror of the graph it last stored, children included, which stands
for the graph before the next transaction when the workspace works out what it touched. It
rewrites only the changed node,
property and reference rows, keeps tombstones as rows, and appends one protobuf `Op` per
operation to the change log, numbered by device and counter and stamped with a hybrid
logical clock.
Opening a database migrates it to the current schema, then reads the graph back into
Harmos. [docs/storage.md](storage.md) is the format contract for other readers.

## Graph Service

`syllogos-engine` serves a graph over gRPC on a loopback port for scripts, agents and the SDKs
(`sdk/rust`, `sdk/python`). Each call is a job for whoever owns the workspace: the app's GUI loop
for the graph it has open, or the thread `syllogos-serve` runs. Edits commit through the workspace
for the caller's principal, so they show in the app at once and only that principal's undo takes
them back. A workspace opened for writing holds `graph.db.lock`, so one process writes a graph.
[docs/sdk.md](sdk.md) describes the service and the SDKs.

## GUI

| Module | Owns |
| --- | --- |
| `app` | The `Outliner` view state, actions, key bindings and every command that commits an edit |
| `sidebar` | Graph switcher, finder, navigation, favorites, recent pages and the create button |
| `page` | Page, journal and reference rendering, and the right sidebar |
| `views` | All pages, tags, properties and the graph view |
| `text` | Rendering markup to styled runs, or words and formula images, and mapping clicks back to source offsets |
| `export` | File > Export: the save dialog and writing the shown page as PDF or PDF/A |
| `math` | Formula images: typeset by `syllogos-math`, tinted with the theme's ink and cached |
| `theme` | The Stokker light and dark palettes, bundled Roboto fonts and user theme files |
| `menu` | The menu bar's commands; `Menus::add` extends a menu for later contributions such as plugins |
| `keymap` | Binds named commands to keys from the shipped `keybindings/default.toml` and the user's `user.toml`; menus show the bound keys |
| `share` | The Share dialog and `Sharing`, the client's view of a server's members and links; `Offline` stands in until the server exists |
| `clipboard` | Copies text, and images as PNG (with a bitmap on Windows for chat and office apps); `HoverTools` in `components` puts a Copy button on images and later on diagrams, code and math |
| `graphs` | The Graphs view: registered graphs, opening and removing them, and their remotes |
| `dialog` | Modal dialogs and the About dialog |
| `registry` | Loading the graph list and registering existing graphs on first start |
| `service` | Hosting the graph service for the open graph and running its jobs on the GUI's workspace |
| `system` | The operating system's default-app opener and Downloads folder |
| `settings` | Theme choice, hidden navigation entries, recent pages and the last graph |

Rendered and edited blocks share one font, size and line height, and the editor's insets
are cancelled, so text does not move when a block starts editing. Formulas are the one exception:
a rendered block shows them typeset, on the text's baseline, and the editor shows their source.
A block with formulas lays out as a wrapping row of words and images, because a text run cannot
hold an image; a formula that does not typeset stays as styled source.

Interface text is in Title Case: view and page headings, navigation and sidebar entries,
buttons, menu items and file dialogs, such as "Graph View" or "Import Logseq Graph". Hints,
placeholders and status messages are sentences, and user content is shown as written. The
theme selector offers System, Light and Dark, then theme files by their own names.

An empty block among siblings is a spacer: it is stored like any block, has no references,
and is drawn without a bullet until hovered. Clicking a file opens a copy under its own name
with the system's default app, or saves it to Downloads when no app handles its type; the
right-click menu always offers Download.

Graphs are registered in `graphs.toml` in the config directory, in `syllogos-registry`: each has a
name, its database path and an optional remote of URL, account and password or token, and one graph
is the default opened on start. Each graph is a folder of its own: `graph.db` with its journal
files, `files` for attachments, and its migration backups. New graphs go in the Graph Library
(`<data>/graphs` unless Settings names another folder). At start, before any graph opens, a loose
graph left in the data folder (`graph.db` with `graph.files`) moves into `graphs/default`: its
database is copied to `<data>/backups` first, every move is a rename, and a failed move is undone.
Remote secrets are never written to the list; they go to the system keychain (Credential Manager,
macOS Keychain or the Secret Service), or last only for the session when none is reachable.
Removing a graph either forgets it, keeping its files, or, after its name is typed, moves its
folder to the system trash. A database given as an argument or in `SYLLOGOS_DB` opens without
being registered; `SYLLOGOS_DATA` moves the data folder, and it follows `SYLLOGOS_CONFIG` when only
that is set.

`dialog::open` shows a modal over a dimmed overlay that Esc, a click outside or Close dismisses.
File > Settings uses it for the theme, sidebar entries, the open graph and the settings folder, and
saves each change to `settings.toml` at once.

Settings live in `settings.toml` in the config directory (`%APPDATA%\Syllogos` on
Windows, `$XDG_CONFIG_HOME/syllogos` elsewhere, or `SYLLOGOS_CONFIG`). User themes are
TOML or JSON files in its `themes` folder; a fresh folder gets `example.toml.sample`.

## Next Steps

Flashcards and spaced repetition are out of scope.

- Expose the graph service to agents over MCP, and to plugins through Harmos operations.
- Group multi-step commands, such as split, into one undo step.
- Add queries over properties and tags.
