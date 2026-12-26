# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Pages, blocks and their files: what a graph is made of, with the edits each allows."""

# === Imports === #

from __future__ import annotations

import datetime
import os
from collections.abc import Iterable, Iterator, MutableMapping
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING, Generic, TypeVar

from kastalia._errors import NotFoundError
from kastalia._values import (
    Clock,
    Identified,
    Item,
    PropertyValue,
    Tags,
    from_date,
    from_time,
    from_value,
    to_outline,
    to_tags,
    to_value,
)
from kastalia.graph.v1 import graph_pb2 as pb

if TYPE_CHECKING:
    from kastalia._graph import Graph

# === Public Exports === #

__all__ = ["Block", "File", "Page", "Properties"]

# === Constants === #

FAVORITE = "favorite"
LOGBOOK = "logbook/"
STATUS = "status"

# === Types === #

Info = TypeVar("Info", pb.PageInfo, pb.BlockInfo)

# === Classes === #


@dataclass(frozen=True)
class File:
    """A file attached to a block or page."""

    id: str
    name: str
    mime: str
    size: int
    """In bytes."""
    hash: str
    """The lowercase hexadecimal SHA-256 of its bytes."""
    _graph: Graph = field(repr=False, compare=False)
    _node: str = field(repr=False, compare=False)

    def read(self) -> bytes:
        """The file's bytes."""
        return self._graph._call("ReadFile", pb.ReadFileRequest(hash=self.hash)).data

    def save(self, path: str | os.PathLike[str]) -> Path:
        """Write the file to ``path``, or under its own name into the folder ``path``; returns where."""
        path = Path(path)
        if path.is_dir():
            # The Name Came From the Graph, So Only Its Last Part May Choose Where to Write.
            path = path / Path(self.name.replace("\\", "/")).name
        path.write_bytes(self.read())
        return path

    def detach(self) -> None:
        """Take the file off its page or block; undo puts it back."""
        self._graph._edit("DetachFile", pb.DetachFileRequest(node=self._node, file=self.id))


class Properties(MutableMapping[str, PropertyValue]):
    """A page's or block's properties. Assigning and deleting edit the graph, one undo step each."""

    __slots__ = ("_node",)

    def __init__(self, node: Page | Block) -> None:
        self._node = node

    def _read(self) -> dict[str, PropertyValue]:
        # Tags, Descriptions and Time Logs Have Attributes of Their Own on the Page or Block.
        found = {
            key: from_value(value)
            for key, value in sorted(self._node._read().metadata.attributes.items())
            if not key.startswith(LOGBOOK)
        }
        return {key: value for key, value in found.items() if value is not None}

    def __getitem__(self, key: str) -> PropertyValue:
        return self._read()[key]

    def __setitem__(self, key: str, value: PropertyValue | Identified) -> None:
        if key == STATUS and isinstance(self._node, Block) and isinstance(value, str):
            # A Task's Status Also Starts and Stops Its Clock.
            self._node.status = value
            return
        self._node._edit("SetProperty", pb.SetPropertyRequest(node=self._node.id, key=key, value=to_value(value)))

    def __delitem__(self, key: str) -> None:
        if key not in self:
            raise KeyError(key)
        if key == STATUS and isinstance(self._node, Block):
            self._node.status = None
            return
        self._node._edit("SetProperty", pb.SetPropertyRequest(node=self._node.id, key=key))

    def __iter__(self) -> Iterator[str]:
        return iter(self._read())

    def __len__(self) -> int:
        return len(self._read())

    def __repr__(self) -> str:
        return repr(self._read())


class _Node(Generic[Info]):
    """What pages and blocks share.

    A node keeps what was last read about it. An edit through it, or an undo, drops that, so the next
    look reads it again; :meth:`refresh` does so after someone else's edits. Its children are read
    again after any edit by this client.
    """

    __slots__ = ("_children", "_children_at", "_graph", "_info", "_info_at", "id")

    def __init__(self, graph: Graph, id: str, info: Info | None = None) -> None:
        self.id = id
        self._graph = graph
        self._info = info
        self._info_at = graph._undos
        self._children: list[Block] | None = None
        self._children_at = 0

    def __eq__(self, other: object) -> bool:
        return isinstance(other, _Node) and self.id == other.id

    def __hash__(self) -> int:
        return hash(self.id)

    # --- Reading ---

    @property
    def properties(self) -> Properties:
        """The typed properties, as a dict that edits the graph: ``node.properties["due"] = date``."""
        return Properties(self)  # type: ignore[arg-type]

    @property
    def tags(self) -> tuple[str, ...]:
        """The tags, a block's ``#tags`` in its text included. Assigning replaces those not in text."""
        return tuple(self._read().metadata.tags)

    @tags.setter
    def tags(self, tags: Tags) -> None:
        self._edit("SetTags", pb.SetTagsRequest(node=self.id, tags=to_tags(tags)))

    @property
    def created_at(self) -> datetime.datetime:
        """When it was created, in UTC."""
        return from_time(self._read().metadata.created_at_ms)

    @property
    def updated_at(self) -> datetime.datetime:
        """When it last changed, in UTC; a page counts its blocks' changes."""
        return from_time(self._read().metadata.updated_at_ms)

    @property
    def children(self) -> list[Block]:
        """The blocks directly beneath, in order."""
        if self._children is None or self._children_at != self._graph._edits:
            at = self._graph._edits
            self._children = self._read_children()
            self._children_at = at
        return list(self._children)

    def walk(self) -> Iterator[Block]:
        """Every block beneath, at every depth, each before its children."""
        # Listed First, So Editing the Blocks While Walking Them Reads Nothing Again.
        found: list[Block] = []
        pending = self.children[::-1]
        while pending:
            block = pending.pop()
            found.append(block)
            pending.extend(block.children[::-1])
        return iter(found)

    def backlinks(self) -> list[Block]:
        """The blocks that link to it, grouped by the page they are on."""
        raise NotImplementedError

    def refresh(self) -> None:
        """Read it again on the next look, to see what others have changed."""
        self._info = None
        self._children = None

    # --- Editing ---

    def append(self, item: Item) -> Block:
        """Add a block, with its children when it is an :class:`Outline`, as the last child."""
        return self._insert([item], pb.Position(last=True))[0]

    def extend(self, items: Iterable[Item]) -> list[Block]:
        """Add several blocks as the last children, in one edit."""
        return self._insert(items, pb.Position(last=True))

    def insert(self, index: int, item: Item) -> Block:
        """Add a block before the child at ``index``, counted from the end when negative."""
        if index < 0:
            index = max(0, len(self.children) + index)
        return self._insert([item], pb.Position(index=index))[0]

    def attach(self, source: str | os.PathLike[str] | bytes, name: str | None = None) -> File:
        """Attach the file at the path ``source``, or bytes under ``name``."""
        if isinstance(source, bytes):
            if name is None:
                raise TypeError("attaching bytes needs a name, such as name='chart.png'")
            data = source
        else:
            path = Path(source)
            name, data = name or path.name, path.read_bytes()
        response = self._edit("AttachFile", pb.AttachFileRequest(node=self.id, name=name, data=data))
        return _file(self._graph, self.id, response.file)

    # --- Internals ---

    def _read(self) -> Info:
        if self._info is None or self._info_at != self._graph._undos:
            self._info_at = self._graph._undos
            self._info = self._read_info()
        return self._info

    def _read_info(self) -> Info:
        raise NotImplementedError

    def _read_children(self) -> list[Block]:
        raise NotImplementedError

    def _edit(self, method: str, request: object):  # noqa: ANN202 - Each Call Returns Its Own Response Type.
        response = self._graph._edit(method, request)
        self._info = None
        return response

    def _insert(self, items: Iterable[Item], position: pb.Position) -> list[Block]:
        request = pb.InsertOutlineRequest(parent=self.id, position=position, blocks=to_outline(items))
        return [Block(self._graph, id) for id in self._edit("InsertOutline", request).blocks]


class Page(_Node[pb.PageInfo]):
    """A page: a title, properties and an outline of blocks."""

    __slots__ = ()

    def __repr__(self) -> str:
        return f"Page({self._info.title!r})" if self._info else f"Page(id={self.id!r})"

    @property
    def title(self) -> str:
        """The title. Assigning renames the page and rewrites the references to it, in one edit."""
        return self._read().title

    @title.setter
    def title(self, title: str) -> None:
        self._edit("RenamePage", pb.RenamePageRequest(page=self.id, title=title))

    @property
    def identifier(self) -> str:
        """The readable identifier made from the title, such as ``projects/kastalia``."""
        return self._read().metadata.identifier

    @property
    def date(self) -> datetime.date | None:
        """The day of a journal page; ``None`` for other pages."""
        info = self._read()
        return from_date(info.journal) if info.HasField("journal") else None

    @property
    def description(self) -> str | None:
        """What the page is about, in a sentence. Assigning ``None`` removes it."""
        metadata = self._read().metadata
        return metadata.description if metadata.HasField("description") else None

    @description.setter
    def description(self, description: str | None) -> None:
        self._edit("SetDescription", pb.SetDescriptionRequest(page=self.id, description=description or ""))

    @property
    def favorite(self) -> bool:
        """Whether the page is pinned to Favorites."""
        value = self._read().properties.get(FAVORITE)
        return value is not None and from_value(value) is True

    @favorite.setter
    def favorite(self, favorite: bool) -> None:
        self._edit("SetFavorite", pb.SetFavoriteRequest(page=self.id, favorite=favorite))

    def backlinks(self) -> list[Block]:
        """The blocks on other pages that link to or are tagged with this page, grouped by page."""
        return self._graph._linked("ListBacklinks", pb.ListBacklinksRequest(page=self.id))

    def mentions(self) -> list[Block]:
        """The blocks on other pages that name this page's title without linking to it."""
        return self._graph._linked("ListUnlinkedReferences", pb.ListUnlinkedReferencesRequest(page=self.id))

    def delete(self) -> None:
        """Delete the page and its blocks; undo brings them back."""
        self._edit("DeletePage", pb.DeletePageRequest(page=self.id))

    def _read_info(self) -> pb.PageInfo:
        response = self._graph._call("GetPage", pb.GetPageRequest(id=self.id))
        if not response.HasField("page"):
            raise NotFoundError(f"no page {self.id}")
        return response.page

    def _read_children(self) -> list[Block]:
        at = self._graph._edits
        tree = self._graph._call("GetTree", pb.GetTreeRequest(page=self.id)).page
        return [Block._from_tree(self._graph, block, self, at) for block in tree.blocks]


class Block(_Node[pb.BlockInfo]):
    """A block: one item of an outline, with its text, properties, files and children."""

    __slots__ = ()

    def __init__(self, graph: Graph, id: str, info: pb.BlockInfo | None = None) -> None:
        super().__init__(graph, id, info)
        if info is not None and info.child_count == 0:
            self._children, self._children_at = [], graph._edits

    @classmethod
    def _from_tree(cls, graph: Graph, tree: pb.Block, parent: Page | Block, at: int) -> Block:
        """A block read with its page's whole outline, so its children need no further call."""
        page = parent.id if isinstance(parent, Page) else parent._read().page
        info = pb.BlockInfo(
            id=tree.id,
            content=tree.content,
            page=page,
            parent=parent.id,
            collapsed=tree.collapsed,
            properties=tree.properties,
            files=tree.files,
            child_count=len(tree.children),
            metadata=tree.metadata,
        )
        block = cls(graph, tree.id, info)
        block._children = [cls._from_tree(graph, child, block, at) for child in tree.children]
        block._children_at = at
        return block

    def __repr__(self) -> str:
        return f"Block({self._info.content!r})" if self._info else f"Block(id={self.id!r})"

    @property
    def text(self) -> str:
        """The text, in Kastalia markup. Assigning ``"DONE …"`` also moves the block to that status."""
        return self._read().content

    @text.setter
    def text(self, text: str) -> None:
        self._edit("SetContent", pb.SetContentRequest(block=self.id, content=text))

    @property
    def status(self) -> str | None:
        """A task's status: ``todo``, ``doing``, ``done``, ``canceled`` or one of the graph's own.

        ``None`` for a block that is not a task. Assigning ``"doing"`` starts the task's clock, any
        other status stops it, and ``None`` makes the block an ordinary one again.
        """
        value = self._read().properties.get(STATUS)
        return str(from_value(value)) if value is not None else None

    @status.setter
    def status(self, status: str | None) -> None:
        self._edit("SetTaskStatus", pb.SetTaskStatusRequest(block=self.id, state=status))

    @property
    def clocks(self) -> list[Clock]:
        """The time logged on a task, oldest first."""
        logged = [from_value(value) for key, value in self._read().properties.items() if key.startswith(LOGBOOK)]
        return sorted((clock for clock in logged if isinstance(clock, Clock)), key=lambda clock: clock.start)

    @property
    def collapsed(self) -> bool:
        """Whether the app hides the block's children."""
        return self._read().collapsed

    @collapsed.setter
    def collapsed(self, collapsed: bool) -> None:
        self._edit("SetCollapsed", pb.SetCollapsedRequest(block=self.id, collapsed=collapsed))

    @property
    def files(self) -> list[File]:
        """The attached files."""
        return [_file(self._graph, self.id, file) for file in self._read().files]

    @property
    def page(self) -> Page:
        """The page the block is on."""
        return Page(self._graph, self._read().page)

    @property
    def parent(self) -> Page | Block:
        """The page or block it hangs under."""
        info = self._read()
        return Page(self._graph, info.page) if info.parent == info.page else Block(self._graph, info.parent)

    def links(self) -> list[str]:
        """The titles of the pages the block links to or is tagged with, as written."""
        return list(self._graph._call("ListReferences", pb.ListReferencesRequest(block=self.id)).titles)

    def backlinks(self) -> list[Block]:
        """The blocks that quote or embed this one, grouped by page."""
        return self._graph._linked("ListBlockReferences", pb.ListBlockReferencesRequest(block=self.id))

    def insert_before(self, item: Item) -> Block:
        """Add a block just before this one."""
        return self.parent._insert([item], pb.Position(before=self.id))[0]

    def insert_after(self, item: Item) -> Block:
        """Add a block just after this one."""
        return self.parent._insert([item], pb.Position(after=self.id))[0]

    def move(
        self,
        to: Page | Block | None = None,
        *,
        index: int | None = None,
        before: Block | None = None,
        after: Block | None = None,
    ) -> None:
        """Move the block and its children: under ``to``, last or at ``index``, or beside another block."""
        given = [place for place in (to, before, after) if place is not None]
        if len(given) != 1 or (index is not None and to is None):
            raise TypeError("move a block to a page or block, optionally at an index, or before or after a block")
        if to is not None:
            parent, position = to, pb.Position(last=True) if index is None else pb.Position(index=index)
        elif before is not None:
            parent, position = before.parent, pb.Position(before=before.id)
        else:
            parent, position = after.parent, pb.Position(after=after.id)  # type: ignore[union-attr]
        self._edit("MoveBlock", pb.MoveBlockRequest(block=self.id, parent=parent.id, position=position))

    def delete(self) -> None:
        """Delete the block and its children; undo brings them back."""
        self._edit("DeleteBlock", pb.DeleteBlockRequest(block=self.id))

    def _read_info(self) -> pb.BlockInfo:
        response = self._graph._call("GetBlock", pb.GetBlockRequest(block=self.id))
        if not response.HasField("block"):
            raise NotFoundError(f"no block {self.id}")
        return response.block

    def _read_children(self) -> list[Block]:
        response = self._graph._call("ListChildren", pb.ListChildrenRequest(parent=self.id))
        return [Block(self._graph, block.id, block) for block in response.blocks]


# === Private Functions === #


def _file(graph: Graph, node: str, file: pb.File) -> File:
    return File(id=file.id, name=file.name, mime=file.mime, size=file.size, hash=file.hash, _graph=graph, _node=node)
