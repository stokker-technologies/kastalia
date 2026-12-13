# ***
#
# syllogos
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Builds the release application and archives it with its licenses."""

# === Imports === #

# Standard Library Imports
import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

# Third Party Imports

# Local Imports

# Type Checking Imports


# === Public Exports === #

# === Constants === #

PACKAGE = Path("target/package")
NAME = "syllogos"


# === Types === #

# === Classes === #

# === Public Functions === #

def main() -> int:
    """Build the release binary, stage it with the licenses, and archive the stage."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", default=f"{NAME}.tar.gz", help="Archive file name, ending in .zip or .tar.gz")
    archive = parser.parse_args().archive
    if subprocess.run(["cargo", "build", "--locked", "--release", "-p", "syllogos-gui"]).returncode != 0:
        return 1
    stage = PACKAGE / NAME
    shutil.rmtree(stage, ignore_errors=True)
    stage.mkdir(parents=True)
    binary = Path("target/release") / (f"{NAME}.exe" if os.name == "nt" else NAME)
    for path in [binary, Path("README.md"), Path("LICENSE"), *Path("assets/fonts").glob("*LICENSE*"), *Path("assets/licenses").glob("*LICENSE*")]:
        shutil.copy2(path, stage)
    base = PACKAGE / archive.removesuffix(".zip").removesuffix(".tar.gz")
    shutil.make_archive(str(base), "zip" if archive.endswith(".zip") else "gztar", PACKAGE, NAME)
    print(f"packaged {PACKAGE / archive}")
    return 0


# === Private Functions === #


# === Entry Point === #

if __name__ == "__main__":
    sys.exit(main())

