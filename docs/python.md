# Python API

The `kastalia` package, a synchronous client of the [graph service](sdk.md) for Python 3.11 or later, with type
hints. [The Python guide](../sdk/python/README.md) shows how to install and use it.

## `kastalia.connect`

```py
connect(graph=None, *, principal="agent:sdk", url=None, token=None, start=True) -> Graph
```

| Argument | |
| --- | --- |
| `graph` | A graph's name in the app or on a server this device is signed in to, or its folder. Without it, the graph the app has open, or else the default graph |
| `principal` | Who the edits are made as, with its own undo |
| `url`, `token` | A server directly, instead of a graph |
| `start` | Whether to start `kastalia serve` when nothing serves the graph; `False` raises `NotServedError` |

With `KASTALIA_TOKEN` set, it opens the graph of that [machine's token](cli.md#machines-and-ci) unless `graph` is a
path that exists. A server that `connect` started belongs to the script: it ends with the script or `close()`, and a
second script that used it loses it then. `KASTALIA_PROGRAM` names the `kastalia` command to start.

## `Graph`

Use it in a `with` block, or `close()` it.

| | |
| --- | --- |
| `id`, `path`, `principal`, `read_only` | The graph's id and database file, who this connection edits as, and whether it can |
| `page(title, create=False)` | A page by title, or `None` |
| `journal(date=None, create=True)` | A day's journal page |
| `journals()`, `favorites()` | The journal pages, newest first; the pinned pages |
| `pages(...)`, `blocks(...)` | Those that meet every condition: `tags`, `properties`, `created_after`, `created_before`, `updated_after`, `updated_before`, with `sort`, `descending` and `limit` |
| `tasks(*statuses)` | Tasks by status, or all |
| `tags()` | Every tag, with how many pages and blocks carry it |
| `search(text, limit=50)` | `Hit`s, pages first |
| `query(text, today=None, limit=None)` | A `QueryResult` for a query in the [query language](queries.md), at most 1000 rows unless `limit` says |
| `get(node)` | The page or block that an id, identifier, hit, row, change or `Ref` is about |
| `create_page(title, *blocks)` | A new page with its outline, in one edit |
| `export(target, *pages, format=None, child_pages=True, title=None)` | Writes `pdf`, `pdf-a`, `markdown` or `website`; returns what does not show as in the app |
| `changes(after=0)`, `watch(after=None)` | The change log; new changes as they are made, by anyone |
| `undo()`, `redo()` | This principal's own last edit; `False` when there is none |

## `Page` and `Block`

Attributes marked ✎ can be assigned. Each assignment or call is one edit and one undo step.

| Both | |
| --- | --- |
| `id`, `created_at`, `updated_at` | Times are in UTC |
| `properties` ✎ | A dict of Python values: `str`, `int`, `float`, `bool`, `date`, `Ref` or `Clock`; assign a page or block to link it |
| `tags` ✎ | A block's include the `#tags` in its text, which assigning leaves alone |
| `children`, `walk()` | The blocks directly beneath; every block beneath |
| `append(item)`, `extend(items)`, `insert(index, item)` | Add blocks, each a string or an `Outline` |
| `attach(source, name=None)` | Attach a file by its path, or bytes under a name |
| `backlinks()` | The blocks that link to it |
| `refresh()`, `delete()` | Read it again on the next look; delete it with everything beneath |

| `Page` | |
| --- | --- |
| `title` ✎, `description` ✎, `favorite` ✎ | A new title rewrites every reference to the page |
| `identifier`, `date` | Such as `projects/kastalia`; a journal page's day |
| `mentions()` | The blocks that name the page without linking to it |

| `Block` | |
| --- | --- |
| `text` ✎, `collapsed` ✎ | |
| `status` ✎, `clocks` | A task's status, `None` for no task, and its logged time |
| `files`, `page`, `parent`, `links()` | Attached files, where the block is, and the page titles it links to |
| `insert_before(item)`, `insert_after(item)` | Add a block beside it |
| `move(to, index=None)`, `move(before=block)`, `move(after=block)` | Move it with its children |

A page or block keeps what it last read. Its own edits and this client's undo and redo drop that, and children are
read again after any edit by the client; `refresh()` picks up what others changed.

## Values

| | |
| --- | --- |
| `Outline(text, *children, properties=None, collapsed=False)` | A block to write; a plain string is one without children |
| `Ref` | A property that links to a page or block, with its `id` |
| `Clock` | One time log entry: `start`, `end` (`None` while it runs), `principal`, `duration` |
| `File` | `id`, `name`, `mime`, `size`, `hash`, and `read()`, `save(path)`, `detach()` |
| `Hit` | `id`, `kind`, `text`, `page_id` |
| `QueryResult`, `Row` | A sequence of rows with `columns` and `truncated`; a row maps fields to text and has `id`, `kind`, `page_id`, `group` |
| `Change` | `seq`, `id`, `action`, `actor`, `time`, `cause`, `batch` |

## Errors

| Every one is a `kastalia.Error` | When |
| --- | --- |
| `NotServedError` | Nothing serves the graph, and no server could be started for it |
| `UnavailableError` | The server could not be reached, or its graph is closed |
| `AuthenticationError` | The token was missing or wrong |
| `NotFoundError` | No page, block or file has the id |
| `RefusedError` | The graph cannot take the edit, such as a title in use, or could not export |
| `DeniedError` | The graph is read-only, or the principal is not allowed |
| `InvalidArgumentError` | The request was malformed, such as a query that does not read |
