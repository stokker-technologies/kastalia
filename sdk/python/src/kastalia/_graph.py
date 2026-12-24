# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""A connection to one graph: finding, querying and creating pages, and following changes."""

# === Imports === #

from __future__ import annotations

import datetime
import os
import uuid
from collections.abc import Callable, Iterator, Mapping
from pathlib import Path, PurePosixPath, PureWindowsPath
from types import TracebackType
from typing import Literal, overload

import grpc

from kastalia._errors import Error, NotFoundError, translate
from kastalia._nodes import Block, Page
from kastalia._results import Change, Hit, QueryResult
from kastalia._values import (
    Identified,
    Item,
    PropertyValue,
    Tags,
    to_condition,
    to_date,
    to_id,
    to_ms,
    to_outline,
    to_tags,
)
from kastalia.graph.v1 import graph_pb2 as pb
from kastalia.graph.v1.graph_pb2_grpc import GraphServiceStub

# === Public Exports === #

__all__ = ["Graph"]

# === Constants === #

MESSAGE_LIMIT = 256 * 1024 * 1024
"""The largest message either side accepts, the same as the server's limit."""

SORTS = {
    "title": pb.QUERY_SORT_LABEL,
    "text": pb.QUERY_SORT_LABEL,
    "created_at": pb.QUERY_SORT_CREATED_AT,
    "updated_at": pb.QUERY_SORT_UPDATED_AT,
}

FORMATS = {
    "pdf": pb.EXPORT_FORMAT_PDF,
    "pdf-a": pb.EXPORT_FORMAT_PDF_A,
    "markdown": pb.EXPORT_FORMAT_MARKDOWN,
    "website": pb.EXPORT_FORMAT_WEBSITE,
}

WEBSITE_FILES = "website-files.txt"
"""The file of an exported website that names its others, one on each line."""

STATUSES = {
    "todo": pb.TASK_STATUS_TODO,
    "doing": pb.TASK_STATUS_DOING,
    "done": pb.TASK_STATUS_DONE,
    "canceled": pb.TASK_STATUS_CANCELED,
}

# === Classes === #


class Graph:
    """An open graph. :func:`kastalia.connect` makes one; use it in a ``with`` block or ``close`` it."""

    def __init__(self, url: str, token: str | None, principal: str) -> None:
        target = url.removeprefix("http://").rstrip("/")
        options = [("grpc.max_receive_message_length", MESSAGE_LIMIT), ("grpc.max_send_message_length", MESSAGE_LIMIT)]
        self._metadata: tuple[tuple[str, str], ...] = (("x-kastalia-principal", principal),)
        if token is not None:
            self._metadata += (("authorization", f"Bearer {token}"),)
        # How Many Edits and Undos This Client Made; Pages and Blocks Read Again When They Move On.
        self._edits = 0
        self._undos = 0
        # Stops the Server `connect` Started for This Graph, When It Started One.
        self._closing: Callable[[], object] | None = None
        self._channel = grpc.insecure_channel(target, options=options)
        self._stub = GraphServiceStub(self._channel)
        try:
            self._info = self._call("GetGraph", pb.GetGraphRequest()).graph
        except BaseException:
            self.close()
            raise

    def close(self) -> None:
        """Close the connection, and the graph itself when :func:`kastalia.connect` started its server."""
        self._channel.close()
        if self._closing is not None:
            self._closing()

    def __enter__(self) -> Graph:
        return self

    def __exit__(
        self, kind: type[BaseException] | None, error: BaseException | None, traceback: TracebackType | None
    ) -> None:
        self.close()

    def __repr__(self) -> str:
        return f"Graph({str(self.path)!r}, principal={self.principal!r})"

    # --- The Graph ---

    @property
    def id(self) -> str:
        """The graph's id, the same on every device that holds it."""
        return self._info.id

    @property
    def path(self) -> Path:
        """The graph's database file, on the machine that serves it."""
        return Path(self._info.path)

    @property
    def principal(self) -> str:
        """Who this connection edits as."""
        return self._info.principal

    @property
    def read_only(self) -> bool:
        """Whether the graph refuses edits."""
        return self._info.read_only

    # --- Finding ---

    def get(self, node: str | Identified) -> Page | Block | None:
        """The page or block with an id, or the page with an identifier such as ``projects/kastalia``.

        Also opens what a search hit, a query row, a change or a :class:`Ref` is about.
        """
        id = to_id(node)
        try:
            uuid.UUID(id)
        except ValueError:
            return self._page(pb.GetPageRequest(identifier=id))
        response = self._call("GetBlock", pb.GetBlockRequest(block=id))
        if response.HasField("block"):
            return Block(self, id, response.block)
        return self._page(pb.GetPageRequest(id=id))

    @overload
    def page(self, title: str, *, create: Literal[False] = False) -> Page | None: ...
    @overload
    def page(self, title: str, *, create: Literal[True]) -> Page: ...
    @overload
    def page(self, title: str, *, create: bool) -> Page | None: ...
    def page(self, title: str, *, create: bool = False) -> Page | None:
        """The page titled ``title``, ignoring case; when missing, ``None``, or a new one with ``create``."""
        if create:
            return Page(self, self._edit("EnsurePage", pb.EnsurePageRequest(title=title)).page)
        return self._page(pb.GetPageRequest(title=title))

    @overload
    def journal(self, date: datetime.date | None = None, *, create: Literal[True] = True) -> Page: ...
    @overload
    def journal(self, date: datetime.date | None = None, *, create: bool) -> Page | None: ...
    def journal(self, date: datetime.date | None = None, *, create: bool = True) -> Page | None:
        """The journal page of ``date``, today unless given, made when missing unless ``create`` is false."""
        if create:
            request = pb.EnsureJournalRequest(date=to_date(date) if date else None)
            return Page(self, self._edit("EnsureJournal", request).page)
        return self._page(pb.GetPageRequest(journal=to_date(date or datetime.date.today())))

    def journals(self) -> list[Page]:
        """The journal pages, newest first."""
        return self._pages("ListJournals", pb.ListJournalsRequest())

    def favorites(self) -> list[Page]:
        """The pages pinned to Favorites, by title."""
        return self._pages("ListFavorites", pb.ListFavoritesRequest())

    def pages(
        self,
        *,
        tags: Tags = (),
        properties: Mapping[str, PropertyValue | Identified | None] | None = None,
        created_after: datetime.datetime | None = None,
        created_before: datetime.datetime | None = None,
        updated_after: datetime.datetime | None = None,
        updated_before: datetime.datetime | None = None,
        sort: str | None = None,
        descending: bool = False,
        limit: int | None = None,
    ) -> list[Page]:
        """The pages that meet every condition; all of them without any.

        ``tags`` is one tag or several the page must carry. ``properties`` gives the value a property
        must have, or ``None`` when any will do. ``sort`` is ``"title"``, ``"created_at"``,
        ``"updated_at"`` or a property; otherwise journals come newest first, then pages by title.
        """
        times = (created_after, created_before, updated_after, updated_before)
        query = _query(tags, properties, times, sort, descending, limit)
        return self._pages("QueryPages", pb.QueryPagesRequest(query=query))

    def blocks(
        self,
        *,
        tags: Tags = (),
        properties: Mapping[str, PropertyValue | Identified | None] | None = None,
        created_after: datetime.datetime | None = None,
        created_before: datetime.datetime | None = None,
        updated_after: datetime.datetime | None = None,
        updated_before: datetime.datetime | None = None,
        sort: str | None = None,
        descending: bool = False,
        limit: int | None = None,
    ) -> list[Block]:
        """The blocks that meet every condition, given as for :meth:`pages`; ``"text"`` sorts by text.

        A block's tags include the ``#tags`` in its text.
        """
        times = (created_after, created_before, updated_after, updated_before)
        query = _query(tags, properties, times, sort, descending, limit)
        return self._blocks(self._call("QueryBlocks", pb.QueryBlocksRequest(query=query)).blocks)

    def tasks(self, *statuses: str) -> list[Block]:
        """The tasks in any of ``statuses``, such as ``"todo"``, or every task, in page and outline order.

        A graph's own statuses go by name, such as ``"waiting"``; ``todo``, ``doing``, ``done`` and
        ``canceled`` also find those of its own that count as them.
        """
        request = pb.ListTasksRequest(
            statuses=[STATUSES[status] for status in statuses if status in STATUSES],
            states=[status for status in statuses if status not in STATUSES],
        )
        return self._blocks(self._call("ListTasks", request).blocks)

    def tags(self) -> dict[str, int]:
        """Every tag, with how many pages and blocks carry it."""
        return {tag.name: tag.count for tag in self._call("ListTags", pb.ListTagsRequest()).tags}

    def search(self, text: str, *, limit: int = 50) -> list[Hit]:
        """The pages whose title and blocks whose text contains ``text``, ignoring case; pages first."""
        return [Hit._from(hit) for hit in self._call("Search", pb.SearchRequest(query=text, limit=limit)).hits]

    def query(self, text: str, *, today: datetime.date | None = None, limit: int | None = None) -> QueryResult:
        """Run a query written in Kastalia's query language, as a query block holds it.

        For example ``table title, rating from #book sort rating desc``. Relative dates such as
        ``today+7d`` count from ``today``. At most ``limit`` rows come back, 1000 unless given.
        """
        request = pb.RunQueryRequest(text=text, limit=limit or 0, today=to_date(today) if today else None)
        return QueryResult(self._call("RunQuery", request))

    # --- Exporting ---

    def export(
        self,
        target: str | os.PathLike[str],
        *pages: str | Identified,
        format: Literal["pdf", "pdf-a", "markdown", "website"] | None = None,
        child_pages: bool = True,
        title: str | None = None,
    ) -> list[str]:
        """Export ``pages``, given as pages or titles, as the app does; the whole graph without any.

        Writes a PDF when ``target`` ends in ``.pdf`` and Markdown otherwise, unless ``format`` says.
        A PDF, or one page as Markdown, goes to ``target`` itself, with the files it links to in
        ``assets`` beside it; several pages as Markdown make ``target`` a folder. Files already there are
        replaced. The pages filed under each page come along unless ``child_pages`` is false.

        ``format="website"`` makes ``target`` a folder of HTML files for any web host, called ``title``
        or else after the graph's folder. It holds only the pages the graph makes public, and deletes
        the files an earlier website left there.

        Returns what does not show as it does in the app, as sentences.
        """
        path = Path(target)
        kind = format or ("pdf" if path.suffix.lower() == ".pdf" else "markdown")
        request = pb.ExportPagesRequest(
            pages=[self._exported(page) for page in pages],
            child_pages=child_pages,
            format=FORMATS[kind],
            title=title or "",
        )
        stream = self._stub.ExportPages(request, metadata=self._metadata)
        summary, name, data = pb.ExportSummary(), None, bytearray()
        earlier = _website_files(path) if kind == "website" else []
        written: set[str] = set()
        try:
            for message in stream:
                match message.WhichOneof("part"):
                    case "summary":
                        summary = message.summary
                    case "file":
                        if name is not None:
                            _place(path, summary.folder, not written, name, data)
                            written.add(name.lower())
                        name, data = message.file, bytearray()
                    case "data":
                        data += message.data
        except grpc.RpcError as error:
            raise translate(error) from None
        finally:
            stream.cancel()
        if name is not None:
            _place(path, summary.folder, not written, name, data)
            written.add(name.lower())
        _clear(path, [name for name in earlier if name.lower() not in written])
        return list(summary.problems)

    def _exported(self, page: str | Identified) -> str:
        if not isinstance(page, str):
            return page.id
        found = self.page(page)
        if found is None:
            raise NotFoundError(f"no page is titled {page!r}")
        return found.id

    # --- Editing ---

    def create_page(self, title: str, *blocks: Item) -> Page:
        """Create a page with ``blocks`` as its outline, in one edit; the title must be free."""
        request = pb.CreatePageRequest(title=title, blocks=to_outline(blocks))
        return Page(self, self._edit("CreatePage", request).page)

    def undo(self) -> bool:
        """Take back this principal's latest edit, never anyone else's; ``False`` when there is none."""
        self._undos += 1
        return self._edit("Undo", pb.UndoRequest()).undone

    def redo(self) -> bool:
        """Make this principal's latest undone edit again; ``False`` when there is none."""
        self._undos += 1
        return self._edit("Redo", pb.RedoRequest()).redone

    # --- Changes ---

    def changes(self, after: int = 0) -> list[Change]:
        """The graph's change log after the change numbered ``after``, oldest first."""
        return [
            Change._from(change) for change in self._call("ListChanges", pb.ListChangesRequest(after=after)).changes
        ]

    def watch(self, after: int | None = None) -> Iterator[Change]:
        """Yield each change as it is made, by anyone, until the loop ends.

        Starts with what happens from now on, or after the change numbered ``after``.
        """
        # Read Now, Not on the First next(), So a Change Made in Between Is Not Missed.
        start = self._call("GetGraph", pb.GetGraphRequest()).graph.last_change if after is None else after
        return self._watch(start)

    def _watch(self, start: int) -> Iterator[Change]:
        stream = self._stub.WatchChanges(pb.WatchChangesRequest(after=start), metadata=self._metadata)
        try:
            for batch in stream:
                yield from map(Change._from, batch.changes)
        except grpc.RpcError as error:
            if error.code() != grpc.StatusCode.CANCELLED:  # type: ignore[attr-defined]
                raise translate(error) from None
        finally:
            stream.cancel()

    # --- Internals ---

    def _call(self, method: str, request: object):  # noqa: ANN202 - Each Call Returns Its Own Response Type.
        try:
            return getattr(self._stub, method)(request, metadata=self._metadata)
        except grpc.RpcError as error:
            raise translate(error) from None

    def _edit(self, method: str, request: object):  # noqa: ANN202 - Each Call Returns Its Own Response Type.
        self._edits += 1
        return self._call(method, request)

    def _page(self, request: pb.GetPageRequest) -> Page | None:
        response = self._call("GetPage", request)
        return Page(self, response.page.id, response.page) if response.HasField("page") else None

    def _pages(self, method: str, request: object) -> list[Page]:
        return [Page(self, page.id, page) for page in self._call(method, request).pages]

    def _blocks(self, blocks: Iterator[pb.BlockInfo]) -> list[Block]:
        return [Block(self, block.id, block) for block in blocks]

    def _linked(self, method: str, request: object) -> list[Block]:
        groups = self._call(method, request).groups
        return [block for group in groups for block in self._blocks(group.blocks)]


# === Private Functions === #


def _query(
    tags: Tags,
    properties: Mapping[str, PropertyValue | Identified | None] | None,
    times: tuple[datetime.datetime | None, ...],
    sort: str | None,
    descending: bool,
    limit: int | None,
) -> pb.NodeQuery:
    created_after, created_before, updated_after, updated_before = (
        to_ms(time) if time is not None else None for time in times
    )
    query = pb.NodeQuery(
        tags=to_tags(tags),
        attributes=[
            pb.AttributeCondition(key=key, value=None if value is None else to_condition(value))
            for key, value in (properties or {}).items()
        ],
        created_after_ms=created_after,
        created_before_ms=created_before,
        updated_after_ms=updated_after,
        updated_before_ms=updated_before,
        descending=descending,
        limit=limit or 0,
    )
    if sort is not None:
        query.sort = SORTS.get(sort, pb.QUERY_SORT_ATTRIBUTE)
        query.sort_attribute = "" if sort in SORTS else sort
    return query


def _place(target: Path, folder: bool, first: bool, name: str, data: bytes | bytearray) -> None:
    """Write one exported file: the document at ``target``, what it links to beside it, or a folder's file."""
    # A Server Names These Files, So One That Would Land Outside the Export Is Refused.
    if not _is_inside(name):
        raise Error(f"the export names a file outside its folder: {name}")
    file = target / name if folder else target if first else target.parent / name
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_bytes(data)


def _is_inside(name: str) -> bool:
    """Whether ``name`` stays inside the folder it is joined to, on every system."""
    windows = PureWindowsPath(name)
    return bool(name) and not (
        PurePosixPath(name).is_absolute() or windows.drive or windows.root or ".." in windows.parts
    )


def _website_files(folder: Path) -> list[str]:
    """The files of a website exported to ``folder`` before."""
    try:
        return (folder / WEBSITE_FILES).read_text("utf-8").splitlines()
    except FileNotFoundError:
        return []


def _clear(folder: Path, names: list[str]) -> None:
    """Delete the files called ``names`` in ``folder``, and the folders that leaves empty."""
    for name in filter(_is_inside, names):
        file = folder / name
        file.unlink(missing_ok=True)
        for above in file.parents:
            if above == folder or not above.is_dir() or any(above.iterdir()):
                break
            above.rmdir()
