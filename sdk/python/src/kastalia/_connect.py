# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Finding the server of a graph on this machine and connecting to it."""

# === Imports === #

from __future__ import annotations

import os
import tomllib
import weakref
from pathlib import Path

from kastalia._errors import AuthenticationError, Error, NotServedError, UnavailableError
from kastalia._graph import Graph
from kastalia._serve import Server

# === Public Exports === #

__all__ = ["connect"]

# === Public Functions === #


def connect(
    graph: str | os.PathLike[str] | None = None,
    *,
    principal: str = "agent:sdk",
    url: str | None = None,
    token: str | None = None,
    start: bool = True,
) -> Graph:
    """Connect to a graph, through the app when it has the graph open.

    ``graph`` is the graph's name in the app or the path of its folder; without it, the graph open in
    the app, or else the default graph. A graph that is only on a server this device is signed in to is
    named the same way, and downloaded first. Edits are made as ``principal``, such as ``agent:notes``,
    which has its own name in the graph's history and its own undo. Give ``url`` and ``token`` instead to
    reach a server directly.

    When neither the app nor ``kastalia serve`` serves the graph, this starts ``kastalia serve`` until the
    graph is closed or the script ends. With ``start=False`` that is a :class:`NotServedError` instead.
    """
    if url is not None:
        if graph is not None:
            raise TypeError("give a graph or a url, not both")
        return Graph(url, token, principal)
    try:
        return _open_graph(principal) if graph is None else _connect_to(_locate(graph), principal)
    except NotServedError:
        if not start:
            raise
    return _serve(graph, principal)


# === Private Functions === #


def _connect_to(path: Path, principal: str) -> Graph:
    """Connect through the endpoint file the server of the graph at ``path`` keeps beside it."""
    missing = f"nothing serves the graph at {path}; open it in the app or run `kastalia serve` on it"
    try:
        endpoint = tomllib.loads(_endpoint(path).read_text(encoding="utf-8"))
    except FileNotFoundError:
        raise NotServedError(missing) from None
    try:
        return Graph(endpoint["url"], endpoint["token"], principal)
    except (UnavailableError, AuthenticationError):
        # A Server That Crashed Leaves Its File Behind, and Another May Have Taken Its Port.
        raise NotServedError(missing) from None


def _serve(graph: str | os.PathLike[str] | None, principal: str) -> Graph:
    """Start a server for the graph and connect to it."""
    if graph is not None:
        path = _locate(graph)
        graph = path if path.exists() else graph
    server = Server(None if graph is None else os.fspath(graph))
    try:
        # A Downloaded Graph Is in the App's List Only Now, so the Server's Address Says Which One It Is.
        paths = [*_registered().values(), *([] if graph is None else [Path(graph)])]
        served = next((path for path in paths if _address(path) == server.url), None)
        if served is None:
            raise NotServedError("kastalia serve started, but wrote no endpoint file beside the graph")
        connected = _connect_to(served, principal)
    except BaseException:
        server.stop()
        raise
    # Also Stops It When the Graph Is Never Closed.
    connected._closing = weakref.finalize(connected, server.stop)
    return connected


def _address(path: Path) -> str | None:
    """The address in the endpoint file beside the graph at ``path``."""
    try:
        return tomllib.loads(_endpoint(path).read_text(encoding="utf-8")).get("url")
    except (OSError, tomllib.TOMLDecodeError):
        return None


def _endpoint(path: Path) -> Path:
    """Where the server of the graph at ``path`` writes how to reach it."""
    database = path / "graph.db" if path.is_dir() else path
    return database.with_name(database.name + ".endpoint")


def _open_graph(principal: str) -> Graph:
    """Connect to the one graph of the app's list that is being served."""
    found: list[tuple[str, Graph]] = []
    for name, path in _registered().items():
        try:
            found.append((name, _connect_to(path, principal)))
        except NotServedError:
            continue
    if len(found) == 1:
        return found[0][1]
    for _, graph in found:
        graph.close()
    if found:
        raise Error(f"several graphs are open: {', '.join(name for name, _ in found)}; name one to connect to")
    raise NotServedError("no graph is open in the app; open one, or give the folder of a graph `kastalia serve` serves")


def _locate(graph: str | os.PathLike[str]) -> Path:
    """The path of a graph given by path or, when nothing is there, by its name in the app."""
    path = Path(graph).expanduser()
    if path.exists() or not isinstance(graph, str):
        return path
    named = {name.casefold(): path for name, path in _registered().items()}
    return named.get(graph.casefold(), path)


def _registered() -> dict[str, Path]:
    """The graphs in the app's list, by name."""
    try:
        registry = tomllib.loads((_config_folder() / "graphs.toml").read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {}
    return {entry["name"]: Path(entry["path"]) for entry in registry.get("graph", [])}


def _config_folder() -> Path:
    """The app's settings folder, chosen as the app chooses it."""
    if folder := os.environ.get("KASTALIA_CONFIG"):
        return Path(folder)
    if folder := os.environ.get("APPDATA"):
        return Path(folder) / "Kastalia"
    return Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "kastalia"
