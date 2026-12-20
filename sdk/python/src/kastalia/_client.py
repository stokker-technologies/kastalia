# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""The graph service client: one method per call, each sending the token and principal headers."""

# === Imports === #

from __future__ import annotations

import datetime
import os
import tomllib
from collections.abc import Iterable, Iterator, Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import Path
from types import TracebackType
from typing import TypeAlias

import grpc

from kastalia._errors import NotServedError, translate
from kastalia.graph.v1 import graph_pb2 as pb
from kastalia.graph.v1.graph_pb2_grpc import GraphServiceStub
from kastalia.model.v1 import property_pb2 as model_pb

# === Public Exports === #

__all__ = [
    "DEFAULT_PRINCIPAL",
    "TASK_STATUSES",
    "Clock",
    "Endpoint",
    "Graph",
    "Outline",
    "OutlineItem",
    "PropertyValue",
    "Ref",
    "connect",
    "properties",
    "value",
]

# === Constants === #

DEFAULT_PRINCIPAL = "agent:sdk"
"""The principal a client edits for unless ``connect`` names another."""

TASK_STATUSES = ("todo", "doing", "done", "canceled")
"""The task statuses, as ``status`` properties hold them."""

MESSAGE_LIMIT = 256 * 1024 * 1024
"""The largest message either side accepts, the same as the server's limit."""

# === Types === #


@dataclass(frozen=True)
class Ref:
    """A reference to a page or block, as a ``node`` property's value."""

    id: str


@dataclass(frozen=True)
class Clock:
    """One time log entry of a task, a member of its ``logbook`` property; times are UTC."""

    start: datetime.datetime
    end: datetime.datetime | None
    principal: str

    def duration(self, now: datetime.datetime | None = None) -> datetime.timedelta:
        """How long the entry lasted, or has lasted by ``now`` while it runs."""
        end = self.end or now or datetime.datetime.now(datetime.UTC)
        return max(end - self.start, datetime.timedelta())


@dataclass
class Outline:
    """One block of an outline to create: its text, properties and children."""

    content: str
    children: list[OutlineItem] = field(default_factory=list)
    properties: dict[str, PropertyValue] = field(default_factory=dict)
    collapsed: bool = False


PropertyValue: TypeAlias = "str | int | float | bool | datetime.date | Ref | Clock"
OutlineItem: TypeAlias = "str | Outline"
Instant: TypeAlias = "datetime.datetime | int"
"""A point in time: an aware ``datetime``, or Unix milliseconds."""


@dataclass(frozen=True)
class Endpoint:
    """What a client needs to reach a local server, from the endpoint file beside a graph."""

    url: str
    token: str
    pid: int

    @staticmethod
    def path_for(graph: str | os.PathLike[str]) -> Path:
        """The endpoint file for a graph folder or database file; ``~`` is the home folder."""
        path = Path(graph).expanduser()
        database = path / "graph.db" if path.is_dir() else path
        return database.with_name(database.name + ".endpoint")

    @classmethod
    def find(cls, graph: str | os.PathLike[str]) -> Endpoint:
        """Read the endpoint of the server for a graph folder or database file."""
        path = cls.path_for(graph)
        try:
            data = tomllib.loads(path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            raise NotServedError(
                f"nothing serves the graph at {graph}; open it in the app or run `kastalia-serve` on it"
            ) from None
        return cls(url=str(data["url"]), token=str(data["token"]), pid=int(data["pid"]))


# === Classes === #


class Graph:
    """A connection to one served graph. Use it as a context manager, or call ``close``."""

    def __init__(self, url: str, *, token: str | None = None, principal: str = DEFAULT_PRINCIPAL) -> None:
        target = url.removeprefix("http://").removeprefix("https://")
        options = [("grpc.max_receive_message_length", MESSAGE_LIMIT), ("grpc.max_send_message_length", MESSAGE_LIMIT)]
        self._channel = grpc.insecure_channel(target, options=options)
        self._stub = GraphServiceStub(self._channel)
        self._metadata: tuple[tuple[str, str], ...] = (("x-kastalia-principal", principal),)
        if token is not None:
            self._metadata += (("authorization", f"Bearer {token}"),)
        self.principal = principal

    def close(self) -> None:
        """Close the connection."""
        self._channel.close()

    def __enter__(self) -> Graph:
        return self

    def __exit__(
        self, kind: type[BaseException] | None, error: BaseException | None, traceback: TracebackType | None
    ) -> None:
        self.close()

    def __repr__(self) -> str:
        return f"Graph(principal={self.principal!r})"

    # --- The Graph ---

    def info(self) -> pb.GraphInfo:
        """The served graph, and the principal this client edits for."""
        return self._call("GetGraph", pb.GetGraphRequest()).graph

    # --- Pages ---

    def pages(self) -> list[pb.PageInfo]:
        """Every page: journals newest first, then named pages by title."""
        return list(self._call("ListPages", pb.ListPagesRequest()).pages)

    def page(self, title: str) -> pb.PageInfo | None:
        """The page titled ``title``, ignoring case."""
        response = self._call("GetPage", pb.GetPageRequest(title=title))
        return response.page if response.HasField("page") else None

    def page_by_id(self, id: str) -> pb.PageInfo | None:
        """The page with id ``id``."""
        response = self._call("GetPage", pb.GetPageRequest(id=id))
        return response.page if response.HasField("page") else None

    def page_by_identifier(self, identifier: str) -> pb.PageInfo | None:
        """The page whose readable identifier is ``identifier``, such as ``projects/kastalia``."""
        response = self._call("GetPage", pb.GetPageRequest(identifier=identifier))
        return response.page if response.HasField("page") else None

    def journal_page(self, date: datetime.date) -> pb.PageInfo | None:
        """The journal page of ``date``, without creating it."""
        response = self._call("GetPage", pb.GetPageRequest(journal=_date(date)))
        return response.page if response.HasField("page") else None

    def query_pages(
        self,
        *,
        tags: Iterable[str] = (),
        attributes: Mapping[str, str | None] | None = None,
        created_after: Instant | None = None,
        created_before: Instant | None = None,
        updated_after: Instant | None = None,
        updated_before: Instant | None = None,
        sort: str | None = None,
        descending: bool = False,
        limit: int = 0,
    ) -> list[pb.PageInfo]:
        """Pages that carry every tag in ``tags`` and meet ``attributes``, in the order ``sort`` gives.

        ``attributes`` maps a property key to the value it must hold (ignoring case; a page link
        also matches its page's title), or to ``None`` to only require the key. Times are
        ``datetime`` values or Unix milliseconds. ``sort`` is ``"label"``, ``"created_at"``,
        ``"updated_at"``, any other attribute key, or ``None`` for journals newest first and then
        titles. Each page carries its ``metadata``: identifier, label, description, tags,
        attributes, ``created_at_ms`` and ``updated_at_ms``.
        """
        query = _query(
            tags, attributes, created_after, created_before, updated_after, updated_before, sort, descending, limit
        )
        return list(self._call("QueryPages", pb.QueryPagesRequest(query=query)).pages)

    def query_blocks(
        self,
        *,
        tags: Iterable[str] = (),
        attributes: Mapping[str, str | None] | None = None,
        created_after: Instant | None = None,
        created_before: Instant | None = None,
        updated_after: Instant | None = None,
        updated_before: Instant | None = None,
        sort: str | None = None,
        descending: bool = False,
        limit: int = 0,
    ) -> list[pb.BlockInfo]:
        """Blocks selected like :meth:`query_pages`; a block's tags include the ``#tags`` in its text."""
        query = _query(
            tags, attributes, created_after, created_before, updated_after, updated_before, sort, descending, limit
        )
        return list(self._call("QueryBlocks", pb.QueryBlocksRequest(query=query)).blocks)

    def query(self, text: str, *, today: datetime.date | None = None, limit: int = 0) -> pb.RunQueryResponse:
        """Runs a query in Kastalia's query language, as a query block holds it.

        ``text`` is a view line (``list``, ``table title, status``, ``tasks``) then ``from``,
        ``where``, ``group by``, ``sort`` and ``limit``. Relative dates such as ``today+7d`` count
        from ``today``, the graph's local day when left out; ``limit`` caps a query that sets no
        lower limit (0 = 1000). A query that does not read raises with each problem.
        """
        request = pb.RunQueryRequest(text=text, limit=limit)
        if today is not None:
            request.today.CopyFrom(_date(today))
        return self._call("RunQuery", request)

    def tree(self, page: str) -> pb.Page:
        """A page with its whole outline."""
        return self._call("GetTree", pb.GetTreeRequest(page=page)).page

    def journals(self) -> list[pb.PageInfo]:
        """Journal pages, newest first."""
        return list(self._call("ListJournals", pb.ListJournalsRequest()).pages)

    def favorites(self) -> list[pb.PageInfo]:
        """Pages pinned to Favorites."""
        return list(self._call("ListFavorites", pb.ListFavoritesRequest()).pages)

    # --- Blocks ---

    def block(self, id: str) -> pb.BlockInfo | None:
        """One block without its children."""
        response = self._call("GetBlock", pb.GetBlockRequest(block=id))
        return response.block if response.HasField("block") else None

    def children(self, parent: str) -> list[pb.BlockInfo]:
        """A page's or block's direct children."""
        return list(self._call("ListChildren", pb.ListChildrenRequest(parent=parent)).blocks)

    # --- Search, Tags and References ---

    def search(self, query: str, limit: int = 50) -> list[pb.Hit]:
        """Pages by title and blocks by text containing ``query``, ignoring case; pages first."""
        return list(self._call("Search", pb.SearchRequest(query=query, limit=limit)).hits)

    def tags(self) -> list[pb.Tag]:
        """Every tag, from block text and ``tags`` properties, with how many pages and blocks carry it."""
        return list(self._call("ListTags", pb.ListTagsRequest()).tags)

    def tasks(self, statuses: Iterable[str] = ()) -> list[pb.BlockInfo]:
        """Tasks in page and outline order, only those with one of ``statuses`` unless it is empty.

        Each block's ``status``, ``priority``, ``scheduled``, ``deadline`` and ``logbook/<entry>``
        properties describe the task; :func:`properties` reads the time log entries as :class:`Clock`.
        """
        request = pb.ListTasksRequest(statuses=[_status(status) for status in statuses])
        return list(self._call("ListTasks", request).blocks)

    def tagged(self, tag: str) -> list[pb.BlockInfo]:
        """Blocks tagged ``tag``, written with or without its ``#``, in their text or ``tags`` property."""
        return list(self._call("ListTagged", pb.ListTaggedRequest(tag=tag)).blocks)

    def tagged_pages(self, tag: str) -> list[pb.PageInfo]:
        """Pages whose ``tags`` property holds ``tag``, in page order."""
        return list(self._call("ListTagged", pb.ListTaggedRequest(tag=tag)).pages)

    def backlinks(self, page: str) -> list[pb.Backlinks]:
        """Blocks on other pages that reference ``page``, grouped by page."""
        return list(self._call("ListBacklinks", pb.ListBacklinksRequest(page=page)).groups)

    def unlinked_references(self, page: str) -> list[pb.Backlinks]:
        """Blocks on other pages that mention ``page``'s title without referencing it."""
        return list(self._call("ListUnlinkedReferences", pb.ListUnlinkedReferencesRequest(page=page)).groups)

    def block_references(self, block: str) -> list[pb.Backlinks]:
        """Blocks that reference or embed ``block`` by its id, grouped by page, its own page included."""
        return list(self._call("ListBlockReferences", pb.ListBlockReferencesRequest(block=block)).groups)

    def references(self, block: str) -> list[str]:
        """The page titles a block references, as written."""
        return list(self._call("ListReferences", pb.ListReferencesRequest(block=block)).titles)

    # --- Files ---

    def read_file(self, file: pb.File) -> bytes:
        """An attached file's bytes."""
        return self._call("ReadFile", pb.ReadFileRequest(hash=file.hash)).data

    # --- Changes ---

    def last_change(self) -> int:
        """The sequence number of the newest change, or 0 for an empty log."""
        changes = self.changes_since(0)
        return changes[-1].seq if changes else 0

    def changes_since(self, after: int = 0) -> list[pb.Change]:
        """Change-log entries after sequence number ``after``, oldest first."""
        return list(self._call("ListChanges", pb.ListChangesRequest(after=after)).changes)

    def watch(self, after: int | None = None) -> Iterator[list[pb.Change]]:
        """Yield each batch of new changes, by anyone, as they are logged.

        Starts after the newest change unless ``after`` names a sequence number. Stop by breaking
        out of the loop.
        """
        # The starting point is read now, not on the first next(), so changes made between this
        # call and the first read are not missed.
        start = self.last_change() if after is None else after
        return self._watch(start)

    def _watch(self, start: int) -> Iterator[list[pb.Change]]:
        stream = self._stub.WatchChanges(pb.WatchChangesRequest(after=start), metadata=self._metadata)
        try:
            for batch in stream:
                yield list(batch.changes)
        except grpc.RpcError as error:
            if error.code() != grpc.StatusCode.CANCELLED:  # type: ignore[attr-defined]
                raise translate(error) from None
        finally:
            stream.cancel()

    # --- Editing ---

    def create_page(self, title: str, blocks: Iterable[OutlineItem] = ()) -> str:
        """Create a page with ``blocks`` as its outline, in one edit; returns its id."""
        request = pb.CreatePageRequest(title=title, blocks=_outline(blocks))
        return self._call("CreatePage", request).page

    def ensure_page(self, title: str) -> str:
        """The page titled ``title``, created with one empty block when missing."""
        return self._call("EnsurePage", pb.EnsurePageRequest(title=title)).page

    def journal(self, date: datetime.date | None = None) -> str:
        """The journal page of ``date`` (today on the serving machine when omitted), created when missing."""
        request = pb.EnsureJournalRequest()
        if date is not None:
            request.date.CopyFrom(_date(date))
        return self._call("EnsureJournal", request).page

    def append_outline(self, page: str, blocks: Iterable[OutlineItem]) -> list[str]:
        """Append ``blocks`` to the end of ``page``, in one edit; returns the top-level block ids."""
        request = pb.AppendOutlineRequest(page=page, blocks=_outline(blocks))
        return list(self._call("AppendOutline", request).blocks)

    def insert_block(
        self,
        parent: str,
        content: str,
        *,
        index: int | None = None,
        before: str | None = None,
        after: str | None = None,
    ) -> str:
        """Insert a block under the page or block ``parent``; last unless a position is given."""
        request = pb.InsertBlockRequest(parent=parent, content=content, position=_position(index, before, after))
        return self._call("InsertBlock", request).block

    def set_content(self, block: str, content: str, collapsed: bool | None = None) -> None:
        """Replace a block's text and, when ``collapsed`` is given, fold or unfold it in the same edit."""
        self._call("SetContent", pb.SetContentRequest(block=block, content=content, collapsed=collapsed))

    def move_block(
        self,
        block: str,
        parent: str,
        *,
        index: int | None = None,
        before: str | None = None,
        after: str | None = None,
    ) -> None:
        """Move a block with its children under the page or block ``parent``."""
        request = pb.MoveBlockRequest(block=block, parent=parent, position=_position(index, before, after))
        self._call("MoveBlock", request)

    def delete_block(self, block: str) -> None:
        """Delete a block with its children; undo brings them back."""
        self._call("DeleteBlock", pb.DeleteBlockRequest(block=block))

    def set_task_status(self, block: str, status: str | None) -> None:
        """Move a block to a task status (``todo``, ``doing``, ``done`` or ``canceled``), or make it a
        plain block again with ``None``. Doing starts a time log entry for this client's principal and
        leaving it stops the running one, all as one undoable edit."""
        self._call("SetTaskStatus", pb.SetTaskStatusRequest(block=block, status=_status(status)))

    def set_collapsed(self, block: str, collapsed: bool) -> None:
        """Fold or unfold a block."""
        self._call("SetCollapsed", pb.SetCollapsedRequest(block=block, collapsed=collapsed))

    def set_property(self, node: str, key: str, value: PropertyValue) -> None:
        """Set a typed property on a page or block."""
        self._call("SetProperty", pb.SetPropertyRequest(node=node, key=key, value=_value(value)))

    def remove_property(self, node: str, key: str) -> None:
        """Remove a property; removing a missing one does nothing."""
        self._call("SetProperty", pb.SetPropertyRequest(node=node, key=key))

    def set_favorite(self, page: str, favorite: bool = True) -> None:
        """Pin a page to Favorites, or unpin it."""
        self._call("SetFavorite", pb.SetFavoriteRequest(page=page, favorite=favorite))

    def set_description(self, page: str, description: str) -> None:
        """Set a page's description, or remove it when ``description`` is blank."""
        self._call("SetDescription", pb.SetDescriptionRequest(page=page, description=description))

    def set_tags(self, node: str, tags: Iterable[str]) -> None:
        """Make ``tags`` a page's or block's own tags. A block's inline ``#tags`` stay in its text."""
        self._call("SetTags", pb.SetTagsRequest(node=node, tags=list(tags)))

    def attach(self, node: str, name: str, data: bytes) -> pb.File:
        """Attach ``data`` to a page or block as a file named ``name``."""
        return self._call("AttachFile", pb.AttachFileRequest(node=node, name=name, data=data)).file

    def attach_path(self, node: str, path: str | os.PathLike[str]) -> pb.File:
        """Attach the file at ``path`` under its own name."""
        path = Path(path)
        return self.attach(node, path.name, path.read_bytes())

    def detach(self, node: str, file: str) -> None:
        """Detach a file; undo attaches it again."""
        self._call("DetachFile", pb.DetachFileRequest(node=node, file=file))

    def undo(self) -> bool:
        """Undo this principal's latest edit, never the person's or another agent's."""
        return self._call("Undo", pb.UndoRequest()).undone

    def redo(self) -> bool:
        """Redo this principal's latest undone edit."""
        return self._call("Redo", pb.RedoRequest()).redone

    # --- Internals ---

    def _call(self, method: str, request: object):  # noqa: ANN202 - Each Call Returns Its Own Response Type.
        try:
            return getattr(self._stub, method)(request, metadata=self._metadata)
        except grpc.RpcError as error:
            raise translate(error) from None


# === Public Functions === #


def connect(
    graph: str | os.PathLike[str] | None = None,
    *,
    url: str | None = None,
    token: str | None = None,
    principal: str = DEFAULT_PRINCIPAL,
) -> Graph:
    """Connect to the server for a graph folder, or to a server's ``url`` with its ``token``.

    The app serves the graph it has open, and ``kastalia-serve`` serves one without the app; both
    write the endpoint file this reads. Edits are made for ``principal``, such as ``agent:notes``.
    """
    if graph is not None:
        endpoint = Endpoint.find(graph)
        url, token = endpoint.url, endpoint.token
    if url is None:
        raise ValueError("give a graph folder or a url")
    return Graph(url, token=token, principal=principal)


def value(value: model_pb.PropertyValue) -> PropertyValue | None:
    """A received property value as a Python value; ``None`` for a variant this SDK does not know."""
    kind = value.WhichOneof("value")
    if kind == "text":
        return value.text
    if kind == "number":
        return value.number
    if kind == "checkbox":
        return value.checkbox
    if kind == "date":
        return datetime.date(value.date.year, value.date.month, value.date.day)
    if kind == "node":
        return Ref(value.node)
    if kind == "clock":
        end = _time(value.clock.end_ms) if value.clock.end_ms else None
        return Clock(_time(value.clock.start_ms), end, value.clock.principal)
    return None


def properties(values: Mapping[str, model_pb.PropertyValue]) -> dict[str, PropertyValue]:
    """A received properties map as Python values, by key."""
    found = {key: value(item) for key, item in values.items()}
    return {key: item for key, item in sorted(found.items()) if item is not None}


# === Private Functions === #


def _value(item: PropertyValue) -> model_pb.PropertyValue:
    if isinstance(item, Clock):
        end = _ms(item.end) if item.end else 0
        return model_pb.PropertyValue(
            clock=model_pb.Clock(start_ms=_ms(item.start), end_ms=end, principal=item.principal)
        )
    if isinstance(item, Ref):
        return model_pb.PropertyValue(node=item.id)
    if isinstance(item, bool):
        return model_pb.PropertyValue(checkbox=item)
    if isinstance(item, (int, float)):
        return model_pb.PropertyValue(number=float(item))
    if isinstance(item, str):
        return model_pb.PropertyValue(text=item)
    if isinstance(item, datetime.date) and not isinstance(item, datetime.datetime):
        return model_pb.PropertyValue(date=_date(item))
    raise TypeError("a property value is a str, int, float, bool, datetime.date or Ref")


def _status(status: str | None) -> int:
    if status is None:
        return pb.TASK_STATUS_UNSPECIFIED
    if status.lower() not in TASK_STATUSES:
        raise ValueError(f"{status!r} is not a status; use todo, doing, done or canceled")
    return pb.TaskStatus.Value(f"TASK_STATUS_{status.upper()}")


_SORTS = {
    "label": pb.QUERY_SORT_LABEL,
    "created_at": pb.QUERY_SORT_CREATED_AT,
    "updated_at": pb.QUERY_SORT_UPDATED_AT,
}


def _instant(time: Instant | None) -> int | None:
    if time is None:
        return None
    return _ms(time) if isinstance(time, datetime.datetime) else int(time)


def _query(
    tags: Iterable[str],
    attributes: Mapping[str, str | None] | None,
    created_after: Instant | None,
    created_before: Instant | None,
    updated_after: Instant | None,
    updated_before: Instant | None,
    sort: str | None,
    descending: bool,
    limit: int,
) -> pb.NodeQuery:
    query = pb.NodeQuery(tags=list(tags), descending=descending, limit=limit)
    for key, wanted in (attributes or {}).items():
        condition = query.attributes.add(key=key)
        if wanted is not None:
            condition.value = wanted
    for name, time in (
        ("created_after_ms", created_after),
        ("created_before_ms", created_before),
        ("updated_after_ms", updated_after),
        ("updated_before_ms", updated_before),
    ):
        ms = _instant(time)
        if ms is not None:
            setattr(query, name, ms)
    if sort in _SORTS:
        query.sort = _SORTS[sort]
    elif sort:
        query.sort = pb.QUERY_SORT_ATTRIBUTE
        query.sort_attribute = sort
    return query


def _time(ms: int) -> datetime.datetime:
    return datetime.datetime.fromtimestamp(ms / 1000, datetime.UTC)


def _ms(time: datetime.datetime) -> int:
    return int(time.timestamp() * 1000)


def _date(date: datetime.date) -> model_pb.Date:
    return model_pb.Date(year=date.year, month=date.month, day=date.day)


def _position(index: int | None, before: str | None, after: str | None) -> pb.Position:
    given = [name for name, item in (("index", index), ("before", before), ("after", after)) if item is not None]
    if len(given) > 1:
        raise ValueError("give at most one of index, before and after")
    if index is not None:
        return pb.Position(index=index)
    if before is not None:
        return pb.Position(before=before)
    if after is not None:
        return pb.Position(after=after)
    return pb.Position(last=True)


def _outline(blocks: Iterable[OutlineItem]) -> Sequence[pb.OutlineBlock]:
    out = []
    for block in blocks:
        item = Outline(block) if isinstance(block, str) else block
        message = pb.OutlineBlock(content=item.content, collapsed=item.collapsed, children=_outline(item.children))
        for key, entry in item.properties.items():
            message.properties[key].CopyFrom(_value(entry))
        out.append(message)
    return out
