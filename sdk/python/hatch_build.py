# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Puts the ``kastalia`` program into the wheel, so that a script needs nothing else on the machine.

``tools/scripts/package.py`` builds one wheel per platform this way. Without ``KASTALIA_WHEEL_PROGRAM``, as
when installing from the repository, the wheel is the Python code alone.
"""

# === Imports === #

from __future__ import annotations

import os
from pathlib import Path
from typing import Any

from hatchling.builders.hooks.plugin.interface import BuildHookInterface

# === Classes === #


class ProgramHook(BuildHookInterface):
    """Adds the program and its notices, and names the platform it runs on."""

    def initialize(self, version: str, build_data: dict[str, Any]) -> None:
        program = os.environ.get("KASTALIA_WHEEL_PROGRAM")
        if self.target_name != "wheel" or not program:
            return
        build_data["pure_python"] = False
        build_data["tag"] = f"py3-none-{os.environ['KASTALIA_WHEEL_PLATFORM']}"
        # Beside `python` Itself, as a Command of the Environment.
        build_data["shared_scripts"][program] = f"kastalia{Path(program).suffix}"
        build_data["force_include"][os.environ["KASTALIA_WHEEL_NOTICES"]] = "kastalia/notices"
