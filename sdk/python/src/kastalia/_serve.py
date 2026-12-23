# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Starting ``kastalia serve`` for a graph that nothing serves, for as long as the script uses it."""

# === Imports === #

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from kastalia._errors import NotServedError

# === Classes === #


class Server:
    """A ``kastalia serve`` of this script's own. It stops when :meth:`stop` is called or the script ends."""

    def __init__(self, graph: str | None) -> None:
        program = find_program()
        if program is None:
            raise NotServedError(
                "nothing serves the graph, and the `kastalia` command is not installed or not on the PATH; "
                "open the graph in the app, or set KASTALIA_PROGRAM to the command's path"
            )
        # Its Own Process Group, so Ctrl+C Reaches the Script First and It Can Still Finish.
        options: dict[str, object] = (
            {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP | subprocess.CREATE_NO_WINDOW}
            if sys.platform == "win32"
            else {"start_new_session": True}
        )
        with tempfile.TemporaryFile() as log:
            # The Server Stops When Its Standard Input Closes, Which the System Does However the Script Ends.
            try:
                self._process = subprocess.Popen(
                    [str(program), "serve", *([] if graph is None else ["--", graph])],
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    stderr=log,
                    env={**os.environ, "KASTALIA_SERVE_STDIN": "1", "NO_COLOR": "1"},
                    **options,  # type: ignore[call-overload]
                )
            except OSError as error:
                raise NotServedError(f"cannot start {program}: {error}") from None
            assert self._process.stdout is not None
            # It Prints Its Address Once It Serves and Has Written the Endpoint File.
            self.url = self._process.stdout.readline().decode().strip()
            if not self.url:
                self.stop()
                log.seek(0)
                raise NotServedError(_reason(log.read().decode(errors="replace")))

    def stop(self) -> None:
        """Stop the server and wait until it has closed the graph."""
        assert self._process.stdin is not None and self._process.stdout is not None
        self._process.stdin.close()
        try:
            self._process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            self._process.kill()
            self._process.wait()
        self._process.stdout.close()


# === Public Functions === #


def find_program() -> Path | None:
    """The ``kastalia`` command: ``KASTALIA_PROGRAM``, the one on the PATH, or an installed app's."""
    if named := os.environ.get("KASTALIA_PROGRAM"):
        return Path(named)
    if found := shutil.which("kastalia"):
        return Path(found)
    places: list[Path] = []
    if sys.platform == "win32":
        folders = [os.environ.get("LOCALAPPDATA"), os.environ.get("PROGRAMFILES")]
        places = [Path(folder) / "Kastalia" / "bin" / "kastalia.exe" for folder in folders if folder]
    elif sys.platform == "darwin":
        app = Path("Applications/Kastalia.app/Contents/MacOS/kastalia")
        places = [Path("/") / app, Path.home() / app]
    return next((place for place in places if place.is_file()), None)


# === Private Functions === #


def _reason(log: str) -> str:
    """What the command said went wrong: its last ``kastalia:`` line, and what follows it."""
    _, found, message = log.rpartition("kastalia: ")
    return message.strip() if found else "kastalia serve stopped before it served the graph"
