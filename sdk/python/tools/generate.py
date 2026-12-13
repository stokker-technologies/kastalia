# ***
#
# Syllogos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Generate the checked-in protobuf and gRPC modules from proto/; --check fails when they drift."""

# === Imports === #

from __future__ import annotations

import argparse
import filecmp
import shutil
import sys
import tempfile
from pathlib import Path

from grpc_tools import protoc

# === Constants === #

ROOT = Path(__file__).resolve().parents[1]
PROTO = ROOT.parents[1] / "proto"
PACKAGE = ROOT / "src"
FILES = ["syllogos/model/v1/property.proto", "syllogos/graph/v1/graph.proto"]
OUTPUTS = [
    "syllogos/model/v1/property_pb2.py",
    "syllogos/model/v1/property_pb2.pyi",
    "syllogos/graph/v1/graph_pb2.py",
    "syllogos/graph/v1/graph_pb2.pyi",
    "syllogos/graph/v1/graph_pb2_grpc.py",
]

# === Public Functions === #


def main() -> int:
    """Generate into a temporary folder, then copy or compare."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Fail when the checked-in modules are out of date")
    check = parser.parse_args().check
    with tempfile.TemporaryDirectory() as output:
        arguments = [
            "protoc",
            f"-I{PROTO}",
            f"--python_out={output}",
            f"--pyi_out={output}",
            f"--grpc_python_out={output}",
        ]
        if protoc.main([*arguments, *FILES]) != 0:
            return 1
        stale = []
        for name in OUTPUTS:
            generated, current = Path(output) / name, PACKAGE / name
            if check:
                if not current.is_file() or not filecmp.cmp(generated, current, shallow=False):
                    stale.append(name)
                continue
            current.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(generated, current)
        for folder in ("syllogos/model", "syllogos/model/v1", "syllogos/graph", "syllogos/graph/v1"):
            marker = PACKAGE / folder / "__init__.py"
            if not check and not marker.exists():
                marker.write_text('"""Generated protobuf modules; see tools/generate.py."""\n')
        if stale:
            print(f"out of date: {', '.join(stale)}; run `mise run sdk:python:generate`", file=sys.stderr)
            return 1
    return 0


# === Entry Point === #

if __name__ == "__main__":
    sys.exit(main())
