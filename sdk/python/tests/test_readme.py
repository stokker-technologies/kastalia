# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Runs the README's quick start against a served graph, so it stays true."""

# === Imports === #

from __future__ import annotations

import re
from pathlib import Path

# === Constants === #

README = Path(__file__).resolve().parents[1] / "README.md"

# === Tests === #


def test_quick_start_runs(served: Path) -> None:
    (code,) = re.findall(r"```python\n(.*?)```", README.read_text(encoding="utf-8"), re.DOTALL)
    exec(code.replace("connect()", f"connect({str(served)!r})"), {})
