# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""The Python values that graphs hold, and their conversion to and from the service's messages."""

# === Imports === #

from __future__ import annotations

import datetime
from collections.abc import Iterable, Mapping
from dataclasses import dataclass
from typing import Protocol, TypeAlias, runtime_checkable

from kastalia.graph.v1 import graph_pb2 as pb
from kastalia.model.v1 import property_pb2 as model_pb

# === Public Exports === #

__all__ = [
    "Clock",
    "Identified",
    "Item",
    "Outline",
    "PropertyValue",
    "Ref",
    "Tags",
    "from_date",
    "from_time",
    "from_value",
    "to_condition",
    "to_date",
    "to_id",
    "to_ms",
    "to_outline",
    "to_tags",
    "to_value",
]

# === Types === #


@runtime_checkable
class Identified(Protocol):
    """Anything that names a page or block: a page, a block, a link to one, or a result about one."""

    @property
    def id(self) -> str: ...


@dataclass(frozen=True)
class Ref:
    """A property value that links to a page or block. ``graph.get(ref)`` opens it."""

    id: str


@dataclass(frozen=True)
class Clock:
    """One stretch of work on a task: when it started and stopped, in UTC, and who worked."""

    start: datetime.datetime
    end: datetime.datetime | None
    """``None`` while the clock runs."""
    principal: str

    @property
    def duration(self) -> datetime.timedelta:
        """How long the work took, or has taken by now while the clock runs."""
        end = self.end or datetime.datetime.now(datetime.UTC)
        return max(end - self.start, datetime.timedelta())


PropertyValue: TypeAlias = "str | int | float | bool | datetime.date | Ref | Clock"
"""What a property holds. A page or block may also be assigned, which stores a :class:`Ref` to it."""

Item: TypeAlias = "str | Outline"
"""A block to write: its text, or an :class:`Outline` to give it children or properties too."""

Tags: TypeAlias = "str | Iterable[str]"
"""One tag or several, with or without their ``#``."""


# === Classes === #


class Outline:
    """A block to write, with its children: ``Outline("Books", "The Odyssey", "The Iliad")``.

    Text is Kastalia markup. As when typed in the app, a leading task marker such as ``TODO`` or
    ``DONE`` makes the block a task.
    """

    __slots__ = ("children", "collapsed", "properties", "text")

    def __init__(
        self,
        text: str,
        *children: Item,
        properties: Mapping[str, PropertyValue | Identified] | None = None,
        collapsed: bool = False,
    ) -> None:
        self.text = text
        self.children: list[Item] = list(children)
        self.properties: dict[str, PropertyValue | Identified] = dict(properties or {})
        self.collapsed = collapsed

    def __repr__(self) -> str:
        return f"Outline({', '.join(map(repr, [self.text, *self.children]))})"


# === Public Functions === #


def from_value(value: model_pb.PropertyValue) -> PropertyValue | None:
    """A received property value; ``None`` for a kind this version does not know."""
    kind = value.WhichOneof("value")
    if kind == "text":
        return value.text
    if kind == "number":
        return int(value.number) if value.number.is_integer() else value.number
    if kind == "checkbox":
        return value.checkbox
    if kind == "date":
        return from_date(value.date)
    if kind == "node":
        return Ref(value.node)
    if kind == "clock":
        end = from_time(value.clock.end_ms) if value.clock.end_ms else None
        return Clock(from_time(value.clock.start_ms), end, value.clock.principal)
    return None


def to_value(value: PropertyValue | Identified) -> model_pb.PropertyValue:
    """The message for a property value."""
    # A bool Is an int and a datetime Is a date, So Their Order Matters.
    if isinstance(value, bool):
        return model_pb.PropertyValue(checkbox=value)
    if isinstance(value, (int, float)):
        return model_pb.PropertyValue(number=float(value))
    if isinstance(value, str):
        return model_pb.PropertyValue(text=value)
    if isinstance(value, datetime.date) and not isinstance(value, datetime.datetime):
        return model_pb.PropertyValue(date=to_date(value))
    if isinstance(value, Clock):
        end = to_ms(value.end) if value.end else 0
        return model_pb.PropertyValue(
            clock=model_pb.Clock(start_ms=to_ms(value.start), end_ms=end, principal=value.principal)
        )
    if isinstance(value, Identified):
        return model_pb.PropertyValue(node=value.id)
    raise TypeError(
        f"a property holds a str, int, float, bool, datetime.date, page or block, not {type(value).__name__}"
    )


def to_condition(value: PropertyValue | Identified) -> str:
    """A property value as the text a query compares it with."""
    if isinstance(value, bool):
        return str(value).lower()
    if isinstance(value, float) and value.is_integer():
        return str(int(value))
    if isinstance(value, (str, int, float)):
        return str(value)
    if isinstance(value, datetime.date) and not isinstance(value, datetime.datetime):
        return value.isoformat()
    if isinstance(value, Identified):
        return value.id
    raise TypeError(f"pages and blocks cannot be selected by a {type(value).__name__}")


def to_outline(items: Iterable[Item]) -> list[pb.OutlineBlock]:
    """The messages for blocks to write."""
    blocks = []
    for item in items:
        outline = Outline(item) if isinstance(item, str) else item
        if not isinstance(outline, Outline):
            raise TypeError(
                f"a block is a str or an Outline, not {type(item).__name__}; unpack several blocks with *blocks"
            )
        block = pb.OutlineBlock(
            content=outline.text, collapsed=outline.collapsed, children=to_outline(outline.children)
        )
        for key, value in outline.properties.items():
            block.properties[key].CopyFrom(to_value(value))
        blocks.append(block)
    return blocks


def to_tags(tags: Tags) -> list[str]:
    """Tags as a list, whether one or several were given."""
    return [tags] if isinstance(tags, str) else list(tags)


def to_id(node: str | Identified) -> str:
    """The id of a page or block, given as itself or by its id."""
    return node if isinstance(node, str) else node.id


def from_time(ms: int) -> datetime.datetime:
    """A point in time from Unix milliseconds, in UTC."""
    return datetime.datetime.fromtimestamp(ms / 1000, datetime.UTC)


def to_ms(time: datetime.datetime) -> int:
    """Unix milliseconds; a time without a zone is local time."""
    return round(time.timestamp() * 1000)


def from_date(date: model_pb.Date) -> datetime.date:
    """A calendar date from its message."""
    return datetime.date(date.year, date.month, date.day)


def to_date(date: datetime.date) -> model_pb.Date:
    """The message for a calendar date."""
    return model_pb.Date(year=date.year, month=date.month, day=date.day)
