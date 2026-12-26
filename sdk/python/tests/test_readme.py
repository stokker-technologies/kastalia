# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Runs the READMEs' Python examples against a served graph, so they stay true."""

# === Imports === #

from __future__ import annotations

import re
from pathlib import Path

import pytest

# === Constants === #

SDK = Path(__file__).resolve().parents[1]
READMES = {"sdk": SDK / "README.md", "repository": SDK.parents[1] / "README.md"}

# === Tests === #


@pytest.mark.parametrize("readme", READMES.values(), ids=READMES)
def test_example_runs(served: Path, readme: Path) -> None:
    (code,) = re.findall(r"```python\n(.*?)```", readme.read_text(encoding="utf-8"), re.DOTALL)
    exec(code.replace("connect()", f"connect({str(served)!r})"), {})
