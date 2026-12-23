# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Serves a fresh graph with `kastalia serve` for each test."""

# === Imports === #

from __future__ import annotations

import os
import subprocess
import sys
from collections.abc import Iterator
from pathlib import Path

import pytest

import kastalia

# === Constants === #

ROOT = Path(__file__).resolve().parents[3]
BINARY = "kastalia-cli.exe" if sys.platform == "win32" else "kastalia-cli"

# === Fixtures === #


@pytest.fixture
def binary() -> Path:
    """The `kastalia` command built from this checkout."""
    binary = Path(os.environ.get("KASTALIA_CLI", ROOT / "target" / "debug" / BINARY))
    if not binary.is_file():
        pytest.fail(f"{binary} is missing; run `cargo build -p kastalia-cli` first")
    return binary


@pytest.fixture
def served(tmp_path: Path, binary: Path) -> Iterator[Path]:
    """A new graph folder served by `kastalia serve` until the test ends."""
    folder = tmp_path / "graph"
    process = subprocess.Popen(
        [str(binary), "serve", str(folder), "--create"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        env={**os.environ, "KASTALIA_SERVE_STDIN": "1"},
    )
    assert process.stdin is not None and process.stdout is not None
    try:
        # The Server Prints Its Address Once It Serves and Has Written the Endpoint File.
        if not process.stdout.readline():
            pytest.fail(f"kastalia serve exited with {process.wait()} before serving")
        yield folder
    finally:
        # Closing Standard Input Stops the Server Cleanly on Every Platform.
        process.stdin.close()
        try:
            process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


@pytest.fixture
def graph(served: Path) -> Iterator[kastalia.Graph]:
    """A client of the served graph as agent:test."""
    with kastalia.connect(served, principal="agent:test") as client:
        yield client
