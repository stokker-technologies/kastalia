# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""End-to-end journeys against a served graph."""

# === Imports === #

from __future__ import annotations

import datetime
import subprocess
import threading
from pathlib import Path

import pytest

import kastalia
from kastalia import Outline, Ref

# === Functions === #


def texts(node: kastalia.Page | kastalia.Block) -> list[str]:
    return [block.text for block in node.children]


def make_vault(folder: Path) -> Path:
    """A folder of Markdown to import, with one page."""
    vault = folder / "vault"
    vault.mkdir()
    (vault / "Reading List.md").write_text("- The Odyssey\n")
    return vault


# === Tests === #


def test_pages_hold_an_outline(graph: kastalia.Graph) -> None:
    page = graph.create_page(
        "Reading List", Outline("Books", "The Odyssey", Outline("The Iliad", "Book 1")), "Articles"
    )
    assert page.title == "Reading List"
    assert texts(page) == ["Books", "Articles"]
    books = page.children[0]
    assert texts(books) == ["The Odyssey", "The Iliad"]
    assert [block.text for block in page.walk()] == ["Books", "The Odyssey", "The Iliad", "Book 1", "Articles"]
    assert [block.text for block in books.walk()] == ["The Odyssey", "The Iliad", "Book 1"]
    assert books.page == page and books.parent == page
    assert books.children[0].parent == books
    assert graph.page("reading list") == page
    assert graph.page("Reading List", create=True) == page
    assert graph.page("Missing") is None
    assert graph.page("Missing", create=True).title == "Missing"


def test_blocks_go_anywhere(graph: kastalia.Graph) -> None:
    page = graph.create_page("Order", "b", "e")
    b, e = page.children
    page.insert(0, "a")
    page.insert(-1, "d")
    b.insert_after(Outline("c", "nested"))
    e.insert_before("d2")
    page.append("f")
    page.extend(["g", Outline("h", "i")])
    assert texts(page) == ["a", "b", "c", "d", "d2", "e", "f", "g", "h"]
    assert texts(page.children[2]) == ["nested"]
    b.append("inside")
    b.insert(0, "first")
    assert texts(b) == ["first", "inside"]

    e.move(b)
    assert e.parent == b and texts(b) == ["first", "inside", "e"]
    e.move(b, index=0)
    assert texts(b) == ["e", "first", "inside"]
    e.move(before=page.children[0])
    assert texts(page)[:3] == ["e", "a", "b"]
    e.move(after=page.children[1])
    assert texts(page)[:3] == ["a", "e", "b"]
    with pytest.raises(kastalia.RefusedError):
        b.move(b.children[0])
    with pytest.raises(TypeError):
        e.move(index=0)
    with pytest.raises(TypeError, match="unpack"):
        graph.create_page("List", ["not", "unpacked"])


def test_edits_show_at_once_and_undo(graph: kastalia.Graph) -> None:
    page = graph.create_page("Edits", "one")
    block = page.children[0]
    block.text = "two"
    assert block.text == "two"
    block.collapsed = True
    assert block.collapsed
    assert graph.undo() and graph.undo()
    assert (block.text, block.collapsed) == ("one", False)
    assert graph.redo()
    assert block.text == "two"
    block.delete()
    assert texts(page) == []
    assert graph.get(block) is None
    with pytest.raises(kastalia.NotFoundError):
        _ = block.text
    assert graph.undo()
    assert texts(page) == ["two"]


def test_pages_rename_and_delete(graph: kastalia.Graph) -> None:
    page = graph.create_page("Homer")
    notes = graph.create_page("Notes", "Read [[Homer]]")
    page.title = "Homer the Poet"
    assert page.title == "Homer the Poet"
    notes.refresh()
    assert texts(notes) == ["Read [[Homer the Poet]]"]
    page.delete()
    assert graph.page("Homer the Poet") is None
    assert graph.undo()
    assert graph.page("Homer the Poet") == page


def test_typed_properties(graph: kastalia.Graph) -> None:
    page = graph.create_page("Typed", Outline("block", properties={"rating": 4.5}))
    page.properties["stage"] = "draft"
    page.properties["done"] = True
    page.properties["due"] = datetime.date(2026, 12, 24)
    page.properties["pages"] = 300
    page.properties["related"] = page
    assert page.properties == {
        "done": True,
        "due": datetime.date(2026, 12, 24),
        "pages": 300,
        "related": Ref(page.id),
        "stage": "draft",
    }
    assert graph.get(page.properties["related"]) == page
    assert page.children[0].properties == {"rating": 4.5}
    del page.properties["stage"]
    assert "stage" not in page.properties
    with pytest.raises(KeyError):
        del page.properties["stage"]
    with pytest.raises(TypeError):
        page.properties["due"] = datetime.datetime(2026, 12, 24)
    page.favorite = True
    assert page.favorite and graph.favorites() == [page]
    page.favorite = False
    assert graph.favorites() == []


def test_written_markers_make_tasks(graph: kastalia.Graph) -> None:
    page = graph.create_page("Work", "TODO write the report", Outline("Plan", "DOING outline it"), "plain")
    report = page.children[0]
    assert (report.text, report.status) == ("write the report", "todo")
    assert page.children[2].status is None
    (doing,) = graph.tasks("doing")
    assert doing.text == "outline it"
    assert doing.clocks[0].end is None and doing.clocks[0].principal == "agent:test"
    call = page.append("TODO call Anna")
    assert (call.text, call.status) == ("call Anna", "todo")
    call.text = "DONE call Anna back"
    assert (call.text, call.status) == ("call Anna back", "done")
    assert graph.undo()
    assert (call.text, call.status) == ("call Anna", "todo")


def test_tasks_log_time(graph: kastalia.Graph) -> None:
    page = graph.create_page("Work", "write the report", "plain")
    task = page.children[0]
    task.status = "doing"
    assert graph.tasks("doing") == [task]
    task.properties["status"] = "done"
    assert graph.tasks("doing") == [] and graph.tasks() == [task]
    (clock,) = task.clocks
    assert clock.end is not None and clock.principal == "agent:test"
    assert clock.duration >= datetime.timedelta()
    assert not any(key.startswith("logbook") for key in task.properties)
    with pytest.raises(kastalia.InvalidArgumentError, match="todo, doing, done, canceled"):
        task.status = "someday"
    task.status = None
    assert graph.tasks() == []


def test_search_tags_and_links(graph: kastalia.Graph) -> None:
    homer = graph.create_page("Homer", "Poet")
    graph.create_page("Notes", "Read [[Homer]] #todo", "homer was blind", '#todo #tag("Big Idea")')
    hits = graph.search("homer")
    assert (hits[0].kind, hits[0].text) == ("page", "Homer")
    assert len(hits) == 3 and len(graph.search("homer", limit=1)) == 1
    assert graph.get(hits[0]) == homer
    assert graph.tags()["todo"] == 2
    assert len(graph.blocks(tags="#todo")) == 2
    (link,) = homer.backlinks()
    assert link.page.title == "Notes"
    assert link.links() == ["Homer", "todo"]
    assert [block.text for block in homer.mentions()] == ["homer was blind"]
    link.page.append(f"(({link.id}))")
    assert len(link.backlinks()) == 1


def test_selecting_pages_and_blocks(graph: kastalia.Graph) -> None:
    odyssey = graph.create_page("The Odyssey")
    iliad = graph.create_page("Iliad", "War #epic")
    odyssey.description = "Homecoming"
    odyssey.tags = ["Epic", "#Homer"]
    iliad.tags = "epic"
    iliad.properties["rating"] = 5
    odyssey.properties["rating"] = 4
    odyssey.properties["after"] = iliad

    assert graph.get("the-odyssey") == odyssey
    assert odyssey.identifier == "the-odyssey"
    assert odyssey.description == "Homecoming"
    assert odyssey.tags == ("Epic", "Homer")
    assert odyssey.created_at <= odyssey.updated_at <= datetime.datetime.now(datetime.UTC)
    odyssey.description = None
    assert odyssey.description is None

    assert set(graph.pages()) == {odyssey, iliad}
    assert graph.pages(tags="EPIC", sort="created_at", descending=True) == [iliad, odyssey]
    assert graph.pages(tags=["epic", "homer"]) == [odyssey]
    assert graph.pages(properties={"rating": None}, sort="rating") == [odyssey, iliad]
    assert graph.pages(properties={"rating": 5}) == [iliad]
    assert graph.pages(properties={"after": iliad}) == [odyssey]
    assert graph.pages(sort="title", limit=1) == [iliad]
    hour_ago = datetime.datetime.now(datetime.UTC) - datetime.timedelta(hours=1)
    assert graph.pages(created_before=hour_ago) == []
    assert len(graph.pages(created_after=hour_ago)) == 2
    assert [block.text for block in graph.blocks(tags="epic")] == ["War #epic"]


def test_queries(graph: kastalia.Graph) -> None:
    for title, rating in (("The Odyssey", 4), ("Iliad", 5)):
        page = graph.create_page(title)
        page.tags = "epic"
        page.properties["rating"] = rating
    table = graph.query("table title, rating, due\nfrom #epic and pages\nsort rating desc")
    assert list(table.columns) == ["title", "rating", "due"]
    assert [dict(row) for row in table] == [
        {"title": "Iliad", "rating": "5", "due": None},
        {"title": "The Odyssey", "rating": "4", "due": None},
    ]
    assert graph.get(table[0]).title == "Iliad"
    assert not table.truncated
    assert graph.query("table title from #epic", limit=1).truncated
    with pytest.raises(kastalia.InvalidArgumentError):
        graph.query("wher rating > 3")


def test_edits_belong_to_their_principal(served: Path) -> None:
    with (
        kastalia.connect(served, principal="agent:alice") as alice,
        kastalia.connect(served, principal="agent:bob") as bob,
    ):
        page = alice.create_page("Shared", "one")
        mine = page.append("alice")
        theirs = bob.page("Shared").append("bob")
        assert alice.undo()
        assert alice.get(mine) is None
        assert alice.get(theirs) == theirs
        changes = alice.changes()
        assert {change.actor for change in changes} >= {"agent:alice", "agent:bob"}
        assert alice.changes(after=changes[-1].seq) == []


def test_watch_streams_other_writers(served: Path) -> None:
    with kastalia.connect(served, principal="agent:watcher") as watcher:
        watcher.create_page("Before")
        changes: list[kastalia.Change] = []
        stream = watcher.watch()
        reader = threading.Thread(target=lambda: changes.append(next(stream)), daemon=True)
        reader.start()
        with kastalia.connect(served, principal="agent:writer") as writer:
            page = writer.create_page("Live")
        reader.join(timeout=10)
        assert changes, "a change arrived"
        assert (changes[0].actor, changes[0].action, changes[0].id) == ("agent:writer", "create", page.id)
        assert watcher.get(changes[0]).title == "Live"
        stream.close()


def test_files(graph: kastalia.Graph, tmp_path: Path) -> None:
    block = graph.create_page("Files", "notes").children[0]
    file = block.attach(b"hello", name="notes.txt")
    assert (file.name, file.mime, file.size) == ("notes.txt", "text/plain", 5)
    assert file.read() == b"hello"
    assert block.files == [file]
    assert file.save(tmp_path) == tmp_path / "notes.txt"
    assert (tmp_path / "notes.txt").read_bytes() == b"hello"
    path = tmp_path / "data.csv"
    path.write_text("a,b\n")
    assert block.attach(path).mime == "text/csv"
    file.detach()
    block.refresh()
    assert [file.name for file in block.files] == ["data.csv"]
    assert graph.undo()
    assert len(block.files) == 2
    with pytest.raises(TypeError):
        block.attach(b"nameless")


def test_journals(graph: kastalia.Graph) -> None:
    day = datetime.date(2026, 12, 13)
    assert graph.journal(day, create=False) is None
    journal = graph.journal(day)
    assert journal.date == day and journal.title == "Dec 13th, 2026"
    assert graph.journal(day, create=False) == journal == graph.journal(day)
    today = graph.journal()
    assert graph.journals() == [today, journal]


def test_errors_are_typed(served: Path, graph: kastalia.Graph) -> None:
    graph.create_page("Taken")
    with pytest.raises(kastalia.RefusedError):
        graph.create_page("taken")
    assert graph.get("019b1b59-0000-7000-8000-000000000000") is None
    with pytest.raises(kastalia.DeniedError):
        kastalia.connect(served, principal="local")


def test_connecting(served: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    config = tmp_path / "config"
    config.mkdir()
    monkeypatch.setenv("KASTALIA_CONFIG", str(config))
    with pytest.raises(kastalia.NotServedError, match="no graph is open"):
        kastalia.connect(start=False)
    closed = tmp_path / "closed"
    closed.mkdir()
    (closed / "graph.db.endpoint").write_text('url = "http://127.0.0.1:9"\ntoken = "old"\npid = 1\n')
    (config / "graphs.toml").write_text(
        f"[[graph]]\nname = \"Research\"\npath = '{served}'\n\n[[graph]]\nname = \"Old\"\npath = '{closed}'\n"
    )
    for name in ((), ("research",), (str(served),), (served / "graph.db",)):
        with kastalia.connect(*name) as graph:
            assert graph.path.parent.samefile(served)
            assert not graph.read_only and graph.principal == "agent:sdk"
    for missing in ("Old", "nowhere", tmp_path):
        with pytest.raises(kastalia.NotServedError, match="nothing serves"):
            kastalia.connect(missing, start=False)
    with pytest.raises(kastalia.AuthenticationError):
        endpoint = (served / "graph.db.endpoint").read_text()
        kastalia.connect(url=endpoint.split('"')[1], token="wrong")


def test_a_graph_nothing_serves_is_served_for_the_script(
    binary: Path, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    folder = tmp_path / "graphs" / "Notes"
    monkeypatch.setenv("KASTALIA_CONFIG", str(tmp_path))
    monkeypatch.setenv("KASTALIA_PROGRAM", str(binary))
    with pytest.raises(kastalia.NotServedError, match="no graph is named Notes"):
        kastalia.connect("Notes")
    subprocess.run([str(binary), "import", str(make_vault(tmp_path)), str(folder), "--create"], check=True)
    (tmp_path / "graphs.toml").write_text(f"[[graph]]\nname = \"Notes\"\npath = '{folder / 'graph.db'}'\n")

    endpoint = folder / "graph.db.endpoint"
    for name in ((), ("notes",), (folder,)):
        with kastalia.connect(*name) as graph:
            assert endpoint.is_file() and graph.page("Reading List") is not None
            # A Second Connection Uses the Server That Runs, and Leaves It Running.
            kastalia.connect(folder, start=False).close()
            assert graph.page("Reading List") is not None
        assert not endpoint.exists(), "closing the graph stops the server it started"

    monkeypatch.setenv("KASTALIA_PROGRAM", str(tmp_path / "missing"))
    with pytest.raises(kastalia.NotServedError, match="cannot start"):
        kastalia.connect(folder)


def test_pages_export(graph: kastalia.Graph, tmp_path: Path) -> None:
    plans = graph.create_page("Plans", "Sail home")
    graph.create_page("Ideas", "A wooden horse")
    assert graph.export(tmp_path / "Plans.pdf", plans) == []
    assert (tmp_path / "Plans.pdf").read_bytes().startswith(b"%PDF-")
    graph.export(tmp_path / "Plans.md", "plans")
    assert "Sail home" in (tmp_path / "Plans.md").read_text(encoding="utf-8")
    graph.export(tmp_path / "all")
    assert (tmp_path / "all" / "pages" / "Ideas.md").is_file()
    with pytest.raises(kastalia.NotFoundError):
        graph.export(tmp_path / "missing.pdf", "Troy")


def test_a_website_holds_only_public_pages(graph: kastalia.Graph, tmp_path: Path) -> None:
    plans = graph.create_page("Plans", "Sail home")
    ideas = graph.create_page("Ideas", "A wooden horse")
    site = tmp_path / "site"
    plans.properties["public"] = True
    ideas.properties["public"] = True
    graph.export(site, format="website", title="Voyage")
    assert "Voyage" in (site / "index.html").read_text(encoding="utf-8")
    assert (site / "ideas.html").is_file()
    (site / "CNAME").write_text("example.org")
    ideas.properties["public"] = False
    graph.export(site, format="website")
    assert (site / "plans.html").is_file() and (site / "CNAME").is_file()
    assert not (site / "ideas.html").exists(), "a page made private is deleted from the folder"
    assert "wooden" not in (site / "search.js").read_text(encoding="utf-8")
