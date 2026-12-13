# ***
#
# Syllogos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Read and edit Syllogos graphs through the graph service.

The desktop app serves the graph it has open, and ``syllogos-serve`` serves one without the app.
:func:`connect` finds the server from the graph's folder. Edits are made for the client's principal
(``agent:sdk`` by default): they enter the graph's history and change log under that name, show in
the app at once, and :meth:`Graph.undo` takes back only them.

>>> import syllogos
>>> with syllogos.connect("graphs/default", principal="agent:notes") as graph:  # doctest: +SKIP
...     page = graph.create_page("Reading List", [syllogos.Outline("Books", ["The Odyssey"])])
...     graph.insert_block(page, "Articles #todo")
"""

# === Imports === #

from syllogos._client import (
    DEFAULT_PRINCIPAL,
    Endpoint,
    Graph,
    Outline,
    OutlineItem,
    PropertyValue,
    Ref,
    connect,
    properties,
    value,
)
from syllogos._errors import (
    AuthenticationError,
    DeniedError,
    Error,
    InvalidArgumentError,
    NotFoundError,
    NotServedError,
    RefusedError,
    UnavailableError,
)
from syllogos.graph.v1 import graph_pb2 as proto

# === Public Exports === #

__all__ = [
    "DEFAULT_PRINCIPAL",
    "AuthenticationError",
    "DeniedError",
    "Endpoint",
    "Error",
    "Graph",
    "InvalidArgumentError",
    "NotFoundError",
    "NotServedError",
    "Outline",
    "OutlineItem",
    "PropertyValue",
    "Ref",
    "RefusedError",
    "UnavailableError",
    "connect",
    "properties",
    "proto",
    "value",
]
