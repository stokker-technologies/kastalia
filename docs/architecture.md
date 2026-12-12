# Architecture

Syllogos is four crates with dependencies pointing down the list.

| Crate | Owns |
| --- | --- |
| `syllogos-domain` | The `Graph` of nodes, link parsing and the `Edit` transaction |
| `syllogos-storage` | The SQLite schema and the `Store` that mirrors the graph |
| `syllogos-runtime` | The `Workspace`, which composes Harmos managed state with the store |
| `syllogos-gui` | The `syllogos` binary and the GPUI outliner view |

## Graph

Pages and blocks are both `Node`s. A page has a title, a block has content, and both
have ordered children, a collapsed flag and typed properties. Journal pages carry a
`YYYYMMDD` key. Links are parsed from block content, so backlinks are derived, not stored
as edits.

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
property and reference rows. Opening a database reads the graph back into Harmos.

## Next Steps

- Expose the edit set to agents through Harmos operations or gRPC.
- Group multi-step commands, such as split, into one undo step.
- Add queries over properties and tags.
