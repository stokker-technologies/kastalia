# Kastalia Python SDK

`kastalia` reads and edits Kastalia graphs from Python 3.11 or later, through the graph service
that the desktop app runs for the graph it has open, or that `kastalia-serve` runs without the app.

## Install

```sh
uv add kastalia
```

## Quick Start

```python
import datetime
import kastalia
from kastalia import Outline

# The app serves its open graph; or run `kastalia-serve <graph folder>`.
with kastalia.connect("~/.local/share/kastalia/graphs/default", principal="agent:notes") as graph:
    page = graph.create_page("Reading List", [Outline("Books", ["The Odyssey", "The Iliad"])])
    graph.insert_block(page, "Articles #todo")
    graph.set_property(page, "due", datetime.date(2026, 12, 24))

    for hit in graph.search("odyssey"):
        print(hit.kind, hit.text)

    for batch in graph.watch():  # new changes by anyone, as they happen
        for change in batch:
            print(change.actor, change.op, change.node)
```

`connect` finds the server from the endpoint file (`graph.db.endpoint`) beside the graph. Pass
`url=` and `token=` instead to reach a server elsewhere.

## Principals and Undo

Every edit is made for the client's principal, `agent:sdk` unless `connect` names another. Edits
show in the app at once, enter the change log under that name, and `graph.undo()` takes back only
that principal's edits, never the person's. The person's own principal, `local`, is refused.

## Results and Errors

Calls return the service's protobuf messages (`kastalia.proto`), typed by the bundled stubs.
`kastalia.properties(page.properties)` turns a properties map into Python values: `str`, `float`,
`bool`, `datetime.date` and `kastalia.Ref`. Errors are `kastalia.Error` subclasses:
`NotServedError`, `NotFoundError`, `RefusedError`, `DeniedError`, `InvalidArgumentError`,
`AuthenticationError` and `UnavailableError`.

See [docs/sdk.md](https://github.com/stokker-technologies/kastalia/blob/dev/docs/sdk.md) for the
design and the full list of calls.
