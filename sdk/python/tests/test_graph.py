# ***
#
# Syllogos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""End-to-end journeys against a graph served by syllogos-serve."""

# === Imports === #

from __future__ import annotations

import datetime
import threading
from pathlib import Path

import pytest

import syllogos
from syllogos import Outline, Ref, proto

# === Tests === #


def test_pages_and_outlines_round_trip(graph: syllogos.Graph) -> None:
    info = graph.info()
    assert info.principal == "agent:test"
    page = graph.create_page("Reading List", [Outline("Books", ["The Odyssey", "The Iliad"]), "Articles"])
    tree = graph.tree(page)
    assert tree.info.title == "Reading List"
    assert [block.content for block in tree.blocks] == ["Books", "Articles"]
    assert [child.content for child in tree.blocks[0].children] == ["The Odyssey", "The Iliad"]

    top = graph.insert_block(page, "Top", index=0)
    second = graph.insert_block(page, "Second", after=top)
    assert [block.content for block in graph.children(page)] == ["Top", "Second", "Books", "Articles"]
    graph.move_block(second, tree.blocks[0].id, index=0)
    assert graph.block(second).parent == tree.blocks[0].id
    graph.set_content(second, "Moved")
    graph.delete_block(top)
    assert graph.block(top) is None
    assert graph.undo()
    assert graph.block(top) is not None
    assert graph.page("reading list").id == page
    assert graph.ensure_page("Reading List") == page


def test_typed_properties(graph: syllogos.Graph) -> None:
    page = graph.create_page("Typed", [Outline("block", properties={"rating": 4.5})])
    graph.set_property(page, "status", "draft")
    graph.set_property(page, "done", True)
    graph.set_property(page, "due", datetime.date(2026, 12, 24))
    graph.set_property(page, "related", Ref(page))
    values = syllogos.properties(graph.page_by_id(page).properties)
    assert values == {"done": True, "due": datetime.date(2026, 12, 24), "related": Ref(page), "status": "draft"}
    assert syllogos.properties(graph.tree(page).blocks[0].properties) == {"rating": 4.5}
    graph.remove_property(page, "status")
    assert "status" not in graph.page_by_id(page).properties
    graph.set_favorite(page)
    assert [favorite.id for favorite in graph.favorites()] == [page]


def test_search_tags_and_references(graph: syllogos.Graph) -> None:
    homer = graph.create_page("Homer", ["Poet"])
    graph.create_page("Notes", ["Read [[Homer]] #todo", "homer was blind", "#todo #[[Big Idea]]"])
    hits = graph.search("homer")
    assert hits[0].kind == proto.NODE_KIND_PAGE
    assert len(hits) == 3
    assert {tag.name: tag.count for tag in graph.tags()}["todo"] == 2
    assert len(graph.tagged("#todo")) == 2
    backlinks = graph.backlinks(homer)
    assert [group.title for group in backlinks] == ["Notes"]
    assert graph.unlinked_references(homer)[0].blocks[0].content == "homer was blind"
    assert graph.references(backlinks[0].blocks[0].id) == ["Homer", "todo"]


def test_edits_belong_to_their_principal(served: Path) -> None:
    with (
        syllogos.connect(served, principal="agent:alice") as alice,
        syllogos.connect(served, principal="agent:bob") as bob,
    ):
        page = alice.create_page("Shared", ["one"])
        mine = alice.insert_block(page, "alice")
        theirs = bob.insert_block(page, "bob")
        assert alice.undo()
        assert alice.block(mine) is None
        assert alice.block(theirs) is not None
        actors = {change.actor for change in alice.changes_since()}
        assert {"agent:alice", "agent:bob"} <= actors


def test_watch_streams_other_writers(served: Path) -> None:
    with syllogos.connect(served, principal="agent:watcher") as watcher:
        batches: list[list[proto.Change]] = []
        stream = watcher.watch()
        ready = threading.Event()

        def read() -> None:
            ready.set()
            batches.append(next(stream))

        reader = threading.Thread(target=read, daemon=True)
        reader.start()
        ready.wait()
        with syllogos.connect(served, principal="agent:writer") as writer:
            page = writer.create_page("Live")
        reader.join(timeout=10)
        assert batches, "a batch arrived"
        assert all(change.actor == "agent:writer" for change in batches[0])
        assert any(change.node == page for change in batches[0])
        stream.close()


def test_attachments_and_journals(graph: syllogos.Graph, tmp_path: Path) -> None:
    page = graph.create_page("Files")
    file = graph.attach(page, "notes.txt", b"hello")
    assert (file.name, file.mime, file.size) == ("notes.txt", "text/plain", 5)
    assert graph.read_file(file) == b"hello"
    path = tmp_path / "data.csv"
    path.write_text("a,b\n")
    assert graph.attach_path(page, path).mime == "text/csv"
    graph.detach(page, file.id)
    assert graph.undo()

    day = datetime.date(2026, 12, 13)
    journal = graph.journal(day)
    assert graph.journal(day) == journal
    assert graph.journals()[0].title == "Dec 13th, 2026"


def test_errors_are_typed(served: Path, graph: syllogos.Graph) -> None:
    graph.create_page("Taken")
    with pytest.raises(syllogos.RefusedError):
        graph.create_page("taken")
    with pytest.raises(syllogos.NotFoundError):
        graph.tree("019b1b59-0000-7000-8000-000000000000")
    with pytest.raises(syllogos.InvalidArgumentError):
        graph.tree("not an id")
    with pytest.raises(ValueError):
        graph.insert_block("x", "y", index=0, before="z")
    with syllogos.connect(served, principal="local") as impostor, pytest.raises(syllogos.DeniedError):
        impostor.pages()
    url = syllogos.Endpoint.find(served).url
    with syllogos.connect(url=url, token="wrong") as stranger, pytest.raises(syllogos.AuthenticationError):
        stranger.pages()


def test_missing_server(tmp_path: Path) -> None:
    with pytest.raises(syllogos.NotServedError):
        syllogos.connect(tmp_path)
