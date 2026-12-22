# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Read and edit Kastalia graphs.

>>> import kastalia
>>> with kastalia.connect() as graph:  # doctest: +SKIP
...     today = graph.journal()
...     today.append("TODO Return [[The Odyssey]] to the library")
...     for task in graph.tasks("todo"):
...         print(task.text)

:func:`connect` opens the graph the app has open. A :class:`Graph` finds and creates pages; a
:class:`Page` or :class:`Block` reads and edits like an object, and each edit shows in the app at once.
"""

# === Imports === #

from kastalia._connect import connect
from kastalia._errors import (
    AuthenticationError,
    DeniedError,
    Error,
    InvalidArgumentError,
    NotFoundError,
    NotServedError,
    RefusedError,
    UnavailableError,
)
from kastalia._graph import Graph
from kastalia._nodes import Block, File, Page
from kastalia._results import Change, Hit, QueryResult, Row
from kastalia._values import Clock, Outline, PropertyValue, Ref

# === Public Exports === #

__all__ = [
    "AuthenticationError",
    "Block",
    "Change",
    "Clock",
    "DeniedError",
    "Error",
    "File",
    "Graph",
    "Hit",
    "InvalidArgumentError",
    "NotFoundError",
    "NotServedError",
    "Outline",
    "Page",
    "PropertyValue",
    "QueryResult",
    "Ref",
    "RefusedError",
    "Row",
    "UnavailableError",
    "connect",
]
