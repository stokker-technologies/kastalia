# SPDX-License-Identifier: Apache-2.0
"""Exercise Cargo path discovery without building a Wasm guest."""

import os
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from tools.scripts import package_anki


class PackageAnkiTest(unittest.TestCase):
    def test_custom_target_directory(self) -> None:
        with TemporaryDirectory() as folder, patch.object(package_anki, "subprocess") as commands:
            root = Path(folder)
            target = root / "custom target"
            (root / "libstd-test.rlib").touch()

            def query(args, **options):
                if args[0] == "rustc":
                    return folder
                return subprocess.check_output(args, **options)

            def build(args, *, check):
                if args[1] == "run":
                    self.assertEqual(
                        args[-2], target / package_anki.TARGET / "release/kastalia_plugin_anki.wasm"
                    )
                    args[-1].write_bytes(b"component")

            commands.check_output.side_effect = query
            commands.run.side_effect = build
            with patch.dict(os.environ, CARGO_TARGET_DIR=str(target)):
                package_anki.main()
            self.assertTrue((target / "plugins/anki-bridge.kastalia-plugin").is_file())
