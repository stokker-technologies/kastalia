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
from pathlib import Path

from kastalia._errors import AuthenticationError, Error, NotServedError, UnavailableError
from kastalia._graph import Graph

# === Public Exports === #

__all__ = ["connect"]

# === Public Functions === #


def connect(
    graph: str | os.PathLike[str] | None = None,
    *,
    principal: str = "agent:sdk",
    url: str | None = None,
    token: str | None = None,
) -> Graph:
    """Connect to a graph that the app has open, or that ``kastalia serve`` serves.

    ``graph`` is the graph's name in the app or the path of its folder; without it, the graph open in
    the app. Edits are made as ``principal``, such as ``agent:notes``, which has its own name in the
    graph's history and its own undo. Give ``url`` and ``token`` instead to reach a server directly.
    """
    if url is not None:
        if graph is not None:
            raise TypeError("give a graph or a url, not both")
        return Graph(url, token, principal)
    if graph is None:
        return _open_graph(principal)
    return _connect_to(_locate(graph), principal)


# === Private Functions === #


def _connect_to(path: Path, principal: str) -> Graph:
    """Connect through the endpoint file the server of the graph at ``path`` keeps beside it."""
    database = path / "graph.db" if path.is_dir() else path
    missing = f"nothing serves the graph at {path}; open it in the app or run `kastalia serve` on it"
    try:
        endpoint = tomllib.loads(database.with_name(database.name + ".endpoint").read_text(encoding="utf-8"))
    except FileNotFoundError:
        raise NotServedError(missing) from None
    try:
        return Graph(endpoint["url"], endpoint["token"], principal)
    except (UnavailableError, AuthenticationError):
        # A Server That Crashed Leaves Its File Behind, and Another May Have Taken Its Port.
        raise NotServedError(missing) from None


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
