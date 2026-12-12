# Architecture

Syllogos is five crates with dependencies pointing down the list.

| Crate | Owns |
| --- | --- |
| `syllogos-protocol` | Protobuf messages for the evolving parts of the format: property values and the change log |
| `syllogos-domain` | The `Graph` of nodes, the inline markup parser and the `Edit` transaction |
| `syllogos-storage` | The SQLite schema, its migrations and the `Store` that mirrors the graph |
| `syllogos-runtime` | The `Workspace`, which composes Harmos managed state with the store |
| `syllogos-gui` | The `syllogos` binary: GPUI views, themes and settings, and no graph state of its own |

## Graph

Pages and blocks are both `Node`s. A page has a title, a block has content, and both
have ordered children, a collapsed flag and typed properties. Journal pages carry a
`YYYYMMDD` key. Node ids are UUIDv7. References are parsed from block content, so
backlinks are derived, not stored as edits.

## Markup

`syllogos_domain::markup` tokenizes block text into styled runs: Typst's `*strong*`,
`_emph_`, `` `raw` `` and `$math$`, plus `[[Page]]` links and `#tag` / `#[[Multi Word]]`
tags. `#` always starts a tag; Typst code mode is not supported and `\#` writes a literal
hash. [Storage](storage.md#inline-markup) explains the choice.

## Edits and History

Every change is one `Edit` variant, such as `InsertBlock` or `MoveBlock`. Harmos checks
and applies it as a transaction on its managed `Graph` state and records it in history.
Its inverse is `Edit::Restore`, which captures the touched nodes before the change, so
undo and redo are exact.

The workspace checks an edit before committing it, so a refused edit returns a typed
`Error::Refused` and leaves no history entry.

## Storage

After each accepted commit, undo or redo, the workspace syncs the new graph to SQLite.
The store keeps a mirror of what it last wrote and rewrites only the changed node,
property and reference rows, and appends one protobuf `Change` to the change log.
Opening a database migrates it to the current schema, then reads the graph back into
Harmos. [docs/storage.md](storage.md) is the format contract for other readers.

## GUI

| Module | Owns |
| --- | --- |
| `app` | The `Outliner` view state, actions, key bindings and every command that commits an edit |
| `sidebar` | Graph switcher, finder, navigation, favorites, recent pages and the create button |
| `page` | Page, journal and reference rendering, and the right sidebar |
| `views` | All pages, tags, properties, the flashcards placeholder and the graph view |
| `text` | Rendering markup to styled runs and mapping clicks back to source offsets |
| `theme` | The Stokker light and dark palettes, bundled Roboto fonts and user theme files |
| `settings` | Theme choice, hidden navigation entries, recent pages and the last graph |

Rendered and edited blocks share one font, size and line height, and the editor's insets
are cancelled, so text does not move when a block starts editing.

Settings live in `settings.toml` in the config directory (`%APPDATA%\Syllogos` on
Windows, `$XDG_CONFIG_HOME/syllogos` elsewhere, or `SYLLOGOS_CONFIG`). User themes are
TOML or JSON files in its `themes` folder; a fresh folder gets `example.toml.sample`.

## Next Steps

- Expose the edit set to agents through Harmos operations or gRPC.
- Group multi-step commands, such as split, into one undo step.
- Add queries over properties and tags.
- Flashcards: review blocks tagged as cards on a spaced schedule.
