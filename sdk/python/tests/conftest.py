# ***
#
# Syllogos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Serves a fresh graph with syllogos-serve for each test."""

# === Imports === #

from __future__ import annotations

import os
import subprocess
import sys
import time
from collections.abc import Iterator
from pathlib import Path

import pytest

import syllogos

# === Constants === #

ROOT = Path(__file__).resolve().parents[3]
BINARY = "syllogos-serve.exe" if sys.platform == "win32" else "syllogos-serve"

# === Fixtures === #


@pytest.fixture
def served(tmp_path: Path) -> Iterator[Path]:
    """A new graph folder served by syllogos-serve until the test ends."""
    binary = Path(os.environ.get("SYLLOGOS_SERVE", ROOT / "target" / "debug" / BINARY))
    if not binary.is_file():
        pytest.fail(f"{binary} is missing; run `cargo build -p syllogos-engine --bin syllogos-serve` first")
    folder = tmp_path / "graph"
    process = subprocess.Popen(
        [str(binary), str(folder), "--create"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        env={**os.environ, "SYLLOGOS_SERVE_STDIN": "1"},
    )
    try:
        deadline = time.monotonic() + 30
        while not syllogos.Endpoint.path_for(folder).is_file():
            if process.poll() is not None or time.monotonic() > deadline:
                pytest.fail("syllogos-serve did not start")
            time.sleep(0.05)
        yield folder
    finally:
        # Closing Standard Input Stops the Server Cleanly on Every Platform.
        assert process.stdin is not None
        process.stdin.close()
        try:
            process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            process.kill()


@pytest.fixture
def graph(served: Path) -> Iterator[syllogos.Graph]:
    """A client of the served graph as agent:test."""
    with syllogos.connect(served, principal="agent:test") as client:
        yield client
