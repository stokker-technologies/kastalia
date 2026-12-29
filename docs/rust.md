# Rust API

The `kastalia` crate, an async client of the [graph service](sdk.md) on tokio and tonic.
[The Rust guide](../sdk/rust/README.md) shows how to install and use it.

Results are the service's generated messages, such as `PageInfo` and `BlockInfo`, re-exported at the root and
as `kastalia::proto`. Pages and blocks are named by their id. Every method of `Client` takes `&mut self`; clone
the client to share its connection. The largest message is 256 MB.

## Connect

| | |
| --- | --- |
| `Client::connect(graph)` | The server of a graph's folder or `graph.db`, as the principal `agent:sdk` |
| `Client::builder()` | A `Connect`, to set the rest: |
| `.principal("agent:notes")` | Who the edits are made as, with its own undo; `local` is refused |
| `.token(token)` | The bearer token for an address |
| `.connect_to_graph(graph)` | Finds the server from the endpoint file beside the graph |
| `.connect_to_url(url)` | A server by its address |
| `.connect_lazily_to_url(url)` | The same, connecting on the first call, so not async |

## Find

| | |
| --- | --- |
| `graph()` | The served graph and this client's principal |
| `pages()`, `journals()`, `favorites()` | Pages: all, the journal days newest first, the pinned ones |
| `page(title)`, `page_by_id(id)`, `page_by_identifier(identifier)`, `journal_page(date)` | One page, or `None` |
| `tree(page)` | A page with its whole outline |
| `block(id)`, `children(parent)` | One block without its children; the blocks directly beneath |
| `query_pages(query)`, `query_blocks(query)` | What meets a `NodeQuery`'s tags, attributes and times |
| `query(text)`, `query_with(text, today, limit)` | Rows of a query in the [query language](queries.md); 1000 at most unless `limit` says |
| `search(text, limit)` | Pages by title, then blocks by text |
| `tasks(statuses)`, `tasks_in_states(states)` | Tasks by built-in status, or by the graph's own names; no status means all |
| `tags()`, `tagged(tag)`, `tagged_pages(tag)` | Every tag with its count; the blocks or pages that carry one |
| `backlinks(page)`, `unlinked_references(page)`, `block_references(block)` | What links to a page, only names it, or quotes a block, grouped by page |
| `references(block)` | The page titles a block links to |
| `read_file(file)` | An attached file's bytes |

## Edit

Each call is one edit and one undo step.

| | |
| --- | --- |
| `create_page(title, blocks)` | A new page with its outline; returns its id |
| `ensure_page(title)`, `journal(date)`, `today()` | The page's id, creating it when missing |
| `rename_page(page, title)` | Renames it and every reference to it |
| `append_outline(page, blocks)`, `insert_outline(parent, position, blocks)` | Nested blocks; returns the ids of the top ones |
| `insert_block(parent, position, text)` | One block; returns its id |
| `set_content(block, text)`, `edit_block(block, text, collapsed)` | Text, optionally with folding |
| `move_block(block, parent, position)`, `set_collapsed(block, collapsed)` | Place and folding |
| `set_property(node, key, value)`, `remove_property(node, key)` | A typed property |
| `set_tags(node, tags)`, `set_description(page, text)`, `set_favorite(page, favorite)` | Tags, description, Favorites |
| `set_task_status(block, status)`, `set_task_state(block, state)` | A built-in status, or one of the graph's own by name; Doing starts the clock |
| `attach(node, name, data)`, `detach(node, file)` | Files |
| `delete_page(page)`, `delete_block(block)` | Deletes with everything beneath |
| `undo()`, `redo()` | This principal's own last edit; `false` when there is none |

`Position` is `First`, `Last`, `Index(n)`, `Before(id)` or `After(id)`. `Value` is `Text`, `Number`, `Checkbox`,
`Date`, `Node` or `Clock`, made with `.into()` from strings, numbers and booleans and with
`Value::date(2026, 12, 24)`. `properties(&map)` reads a received map as values. `Outline::new(text)` takes
`.child(outline)`, `.property(key, value)` and `.collapsed(true)`.

## Export and Follow

| | |
| --- | --- |
| `export(request, target)` | Writes a PDF, Markdown or website from an `ExportPagesRequest`, replacing files already there |
| `changes_since(seq)` | The change log after a number, oldest first; 0 for all of it |
| `watch(seq)` | A `Watch`, whose `next()` waits for the next batch of changes by anyone |

## Errors

| `kastalia::Error` | When |
| --- | --- |
| `NotServed` | Nothing serves the graph |
| `Endpoint` | The file beside the graph could not be read |
| `Connect` | The server could not be reached |
| `Invalid` | An argument the client cannot send, such as a malformed address |
| `Write` | An export's files could not be written |
| `Status` | The graph's own answer; `code()` gives its [gRPC code](sdk.md#calls) |
