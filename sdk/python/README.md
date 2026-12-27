# Kastalia for Python

Read and edit your Kastalia graph from Python 3.11 or later. Edits show in the open app at once, and
a script can only undo its own.

```sh
uv add "kastalia @ git+https://github.com/stokker-technologies/kastalia@dev#subdirectory=sdk/python"
```

## Quick Start

With the app installed, run:

```python
import kastalia
from kastalia import Outline

with kastalia.connect() as graph:
    graph.journal().append("TODO Return [[The Odyssey]] to the library")

    page = graph.create_page("Reading List", Outline("Books #reading", "DONE The Iliad", "TODO The Odyssey"))
    page.properties["rating"] = 5

    for task in graph.tasks("todo"):
        print(task.text, "on", task.page.title)
```

## Connect

| | |
| --- | --- |
| `kastalia.connect()` | The graph open in the app, or else the default graph |
| `kastalia.connect("Research")` | A graph by its name, in the app or on a server this device is signed in to |
| `kastalia.connect("path/to/graph")` | A graph by its folder |
| `kastalia.connect(url=..., token=...)` | A server directly |

A graph the app has open is reached through the app. For any other, `connect` starts `kastalia serve`
and stops it when you close the graph or the script ends; the app cannot open that graph meanwhile.
`start=False` never starts one. The `kastalia` command is the one inside this package when it has one, then
the one on your `PATH` or the installed app's; `KASTALIA_PROGRAM` names another.

`principal="agent:notes"` names your script in the graph's history. Each principal has its own undo:
`graph.undo()` never takes back what you or another script did.

### From CI

A job has nobody logged in, so it gets a token. `kastalia share` makes one for a graph you own, which the
app lists under **Share**:

```sh
kastalia share "Test Reports" --machine "Nightly tests" --role editor --days 90
```

Store the token as a secret and pass it as `KASTALIA_TOKEN`. `connect()` then opens that graph from a
temporary copy, and closing the graph waits until the server has every change:

```py
with kastalia.connect() as graph:
    page = graph.create_page(f"Run {run}", Outline("Passed #ci"))
    page.properties["duration"] = 42
    page.append("Report").attach("report.pdf")
```

The job also needs the `kastalia` command. Each [release](https://github.com/stokker-technologies/kastalia/releases)
has this package with the command inside, a `.whl` file per platform, so installing that one is enough.

A token opens one graph until it expires or `kastalia unshare "Test Reports" "Nightly tests"` removes it.
Whoever has it can read that graph, so give a job a graph of its own.

## Find

| | |
| --- | --- |
| `graph.page("Reading List")` | A page by title, or `None`; `create=True` makes it when missing |
| `graph.journal(date)` | A day's journal page, today's without a date |
| `graph.pages(tags="book", properties={"rating": 5}, sort="title")` | Pages that meet every condition |
| `graph.blocks(tags=["lab", "urgent"])` | Blocks, selected the same way |
| `graph.tasks("todo", "doing")` | Tasks by status |
| `graph.search("odyssey")` | Pages and blocks by text |
| `graph.query("table title, rating from #book sort rating desc")` | Rows from the app's [query language](https://github.com/stokker-technologies/kastalia/blob/dev/docs/queries.md), read as `row["title"]` |
| `graph.get(hit)` | The page or block that an id, search hit, query row or change is about |

## Export

| | |
| --- | --- |
| `graph.export("Plans.pdf", "Plans")` | A page and the pages filed under it, as one PDF |
| `graph.export("notes")` | The whole graph as a folder of Markdown files |
| `graph.export("notes.pdf", format="pdf-a")` | The whole graph as PDF/A, for archiving |
| `graph.export("site", format="website", title="Notes")` | The public pages as a folder of HTML files, for any web host |

## Read and Edit

Pages and blocks are objects. Assigning an attribute edits the graph, and each edit is one undo step.

```py
page.title = "Books"  # renames it and every reference to it
page.properties["due"] = date(2026, 12, 24)  # str, number, bool, date, page or block
page.tags = ["reading", "2026"]

block = page.append("TODO Buy *The Aeneid*")  # TODO, DOING, DONE… make a task
block.status = "doing"  # starts its clock
block.text = "Buy *The Aeneid*, used"
block.append(Outline("Shops", "Orell Füssli", "ZVAB"))
block.attach("cover.jpg")
block.move(other_page)
block.delete()

for block in page.walk():  # every block, at every depth
    print(block.text)
page.backlinks()  # the blocks that link here
```

A page or block keeps what it last read and reads again after your own edits to it. Call `refresh()`
to see what someone else has changed since.

## Follow Changes

```py
for change in graph.watch():
    print(change.actor, change.action, graph.get(change))
```

## Errors

Every error is a `kastalia.Error`: `NotServedError` when no server has the graph, `NotFoundError`,
`RefusedError` when the graph cannot take an edit (such as a title in use), `InvalidArgumentError`,
`DeniedError`, `AuthenticationError` and `UnavailableError`.

[tour.py](examples/tour.py) and [watch.py](examples/watch.py) are complete scripts;
[docs/sdk.md](https://github.com/stokker-technologies/kastalia/blob/dev/docs/sdk.md) describes the
service underneath.
