# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""What searches, queries and the change log answer with."""

# === Imports === #

from __future__ import annotations

import datetime
from collections.abc import Iterator, Mapping, Sequence
from dataclasses import dataclass
from typing import Literal, TypeAlias, overload

from kastalia._values import from_time
from kastalia.graph.v1 import graph_pb2 as pb

# === Public Exports === #

__all__ = ["Change", "Hit", "Kind", "QueryResult", "Row"]

# === Constants === #

Kind: TypeAlias = Literal["page", "block"]
"""Whether a result is a page or a block."""

Action: TypeAlias = Literal[
    "create", "move", "text", "title", "fold", "property", "delete", "restore", "file", "unknown"
]
"""What a change did."""

Cause: TypeAlias = Literal["edit", "undo", "redo", "unknown"]
"""Why a change was made."""

KINDS: dict[int, Kind] = {pb.NODE_KIND_PAGE: "page", pb.NODE_KIND_BLOCK: "block"}

ACTIONS: dict[int, Action] = {
    pb.OP_KIND_CREATE: "create",
    pb.OP_KIND_PLACE: "move",
    pb.OP_KIND_TEXT: "text",
    pb.OP_KIND_TITLE: "title",
    pb.OP_KIND_FOLD: "fold",
    pb.OP_KIND_VALUE: "property",
    pb.OP_KIND_DELETE: "delete",
    pb.OP_KIND_UNDELETE: "restore",
    pb.OP_KIND_FILE: "file",
}

CAUSES: dict[int, Cause] = {
    pb.CHANGE_CAUSE_EDIT: "edit",
    pb.CHANGE_CAUSE_UNDO: "undo",
    pb.CHANGE_CAUSE_REDO: "redo",
}

# === Classes === #


@dataclass(frozen=True)
class Hit:
    """A page or block a search found. ``graph.get(hit)`` opens it."""

    id: str
    kind: Kind
    text: str
    """The page's title or the block's text."""
    page_id: str
    """The page the block is on; a page's own id."""

    @classmethod
    def _from(cls, hit: pb.Hit) -> Hit:
        return cls(id=hit.id, kind=KINDS.get(hit.kind, "block"), text=hit.text, page_id=hit.page)


@dataclass(frozen=True)
class Change:
    """One change from the graph's log. ``graph.get(change)`` opens the page or block it changed."""

    seq: int
    """Its place in the log; pass it as ``after`` to go on from here."""
    id: str
    """The page or block that changed."""
    action: Action
    actor: str
    """Who made it: ``local`` for the person using the app, or a script's principal."""
    time: datetime.datetime
    cause: Cause
    batch: int
    """Changes made by one edit share a batch."""

    @classmethod
    def _from(cls, change: pb.Change) -> Change:
        return cls(
            seq=change.seq,
            id=change.node,
            action=ACTIONS.get(change.op, "unknown"),
            actor=change.actor,
            time=from_time(change.at_ms),
            cause=CAUSES.get(change.cause, "unknown"),
            batch=change.batch,
        )


class Row(Mapping[str, "str | None"]):
    """One page or block a query found, with a table's cells by field: ``row["title"]``.

    Cells are text, as the app shows them, or ``None``. ``graph.get(row)`` opens the page or block.
    """

    __slots__ = ("_cells", "group", "id", "kind", "page_id")

    def __init__(self, row: pb.QueryRow, fields: Sequence[str]) -> None:
        self.id = row.id
        self.kind: Kind = KINDS.get(row.kind, "block")
        self.page_id = row.page
        self.group: str | None = row.group if row.HasField("group") else None
        """The heading the row is under, when the query groups."""
        self._cells = {
            field: cell.text if cell.HasField("text") else None for field, cell in zip(fields, row.cells, strict=True)
        }

    def __getitem__(self, field: str) -> str | None:
        return self._cells[field]

    def __iter__(self) -> Iterator[str]:
        return iter(self._cells)

    def __len__(self) -> int:
        return len(self._cells)

    def __bool__(self) -> bool:
        # A List Query's Rows Have No Cells but Are Still Results.
        return True

    def __repr__(self) -> str:
        return f"Row({self._cells!r})" if self._cells else f"Row(id={self.id!r})"


class QueryResult(Sequence[Row]):
    """The rows a query found, in its order."""

    __slots__ = ("_rows", "columns", "truncated")

    def __init__(self, response: pb.RunQueryResponse) -> None:
        self.columns: dict[str, str] = {column.field: column.label for column in response.columns}
        """A table's headings by field; empty for lists and tasks."""
        self.truncated: bool = response.more
        """Whether more matched than the limit let through."""
        fields = [column.field for column in response.columns]
        self._rows = [Row(row, fields) for row in response.rows]

    @overload
    def __getitem__(self, index: int) -> Row: ...
    @overload
    def __getitem__(self, index: slice) -> list[Row]: ...
    def __getitem__(self, index: int | slice) -> Row | list[Row]:
        return self._rows[index]

    def __len__(self) -> int:
        return len(self._rows)

    def __repr__(self) -> str:
        return f"QueryResult({self._rows!r})"
