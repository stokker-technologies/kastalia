# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Builds a release's compliance package, <binary>-compliance-<version>.zip.

It holds what an IT department asks for: the licenses, a component list (CycloneDX) for each program and
system, the dependency audit with its accepted exceptions, and how many tests ran and passed on each
system. Its README.md says what each file is and what is left out. Every Stokker product publishes the
same folders.
"""

# === Imports === #

# Standard Library Imports
import argparse
import json
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path
from xml.etree import ElementTree

# Third Party Imports

# Local Imports
from package import MAC_TARGETS, PACKAGE, UNIVERSAL, stage_notices
from release_text import SYSTEMS

# Type Checking Imports


# === Public Exports === #

# === Constants === #

# The programs a release ships, by the crate each is built from.
PROGRAMS = {"kastalia": "kastalia-gui", "kastalia-cli": "kastalia-cli"}
EXCEPTIONS = "tools/config/exceptions.toml"
README = """\
# {product} {version}: Compliance

What {product} {version} is made of, how it was checked and under which licenses it ships. It was built from
revision `{revision}`.

| File | What It Is |
| --- | --- |
| `licenses/LICENSE`, `licenses/NOTICE` | {product}'s own license and notice |
| `licenses/THIRD-PARTY-NOTICES.txt` | The licenses of the libraries it uses |
| `licenses/*-LICENSE.txt` | The licenses of the fonts, dictionaries and other files it includes |
| `components/kastalia-<system>.cdx.json` | The parts of the app on that system (SBOM, CycloneDX 1.5) |
| `components/kastalia-cli-<system>.cdx.json` | The parts of the command line, which the Python package includes too |
| `security/audit.json` | The known faults in those parts on the release day, from the RustSec database |
| `security/exceptions.toml` | The faults accepted for now, each with its reason, owner and end date |
| `security/SECURITY.md` | How to report a problem, and which versions are supported |
| `tests/summary.json` | How many tests ran and passed on each system |

## Left Out

- **Changelog, checksums and signature:** they are on the release page, beside this file.
- **Proof of where each file was built:** GitHub keeps it. `gh attestation verify <file> --repo {repository}` checks it.
- **Test logs:** they stay in the pipeline that built the release.
- **Server image:** its registry keeps its own proof of build. Its parts are not listed here yet.
"""


# === Types === #

# === Classes === #

# === Public Functions === #

def main() -> int:
    """Collect the files and pack them."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--tag", required=True, help="The release's tag, such as v0.1.13")
    parser.add_argument("--product", default="Kastalia", help="The product's name")
    parser.add_argument("--binary", default="kastalia", help="The binary name the package starts with")
    parser.add_argument("--repository", required=True, help="owner/name on GitHub")
    parser.add_argument("--audit", type=Path, required=True, help="The audit's result, from tools/scripts/audit.py")
    parser.add_argument("--tests", type=Path, required=True, help="A folder with tests-<Rust target>/junit.xml of each build")
    parser.add_argument("--directory", type=Path, default=PACKAGE, help="Where the release's files are, and this one goes")
    args = parser.parse_args()
    version = args.tag.removeprefix("v")
    revision = subprocess.run(["git", "rev-parse", "HEAD"], check=True, capture_output=True, text=True).stdout.strip()
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        stage_notices(root / "licenses")
        components(root / "components")
        (root / "security").mkdir()
        shutil.copy2(args.audit, root / "security/audit.json")
        shutil.copy2(EXCEPTIONS, root / "security/exceptions.toml")
        shutil.copy2("SECURITY.md", root / "security/SECURITY.md")
        (root / "tests").mkdir()
        summary = json.dumps({"version": version, "systems": tests(args.tests)}, indent=2)
        (root / "tests/summary.json").write_text(summary + "\n", encoding="utf-8")
        readme = README.format(product=args.product, version=version, revision=revision, repository=args.repository)
        (root / "README.md").write_text(readme, encoding="utf-8")
        output = args.directory / f"{args.binary}-compliance-{version}.zip"
        with zipfile.ZipFile(output, "w", zipfile.ZIP_DEFLATED) as archive:
            for path in sorted(path for path in root.rglob("*") if path.is_file()):
                archive.write(path, path.relative_to(root).as_posix())
    print(f"packaged {output}")
    return 0


def components(folder: Path) -> None:
    """List the parts of each program on each system; the macOS app is one build per processor, joined."""
    folder.mkdir()
    for name, crate in PROGRAMS.items():
        for target in SYSTEMS:
            for triple in MAC_TARGETS if target == UNIVERSAL else [target]:
                # The tool writes a list beside every crate of the workspace, under a name of our choice.
                written = f"{name}-{triple}.cdx"
                subprocess.run([
                    "cargo", "cyclonedx", "--quiet", "--manifest-path", f"crates/{crate}/Cargo.toml", "--format", "json",
                    "--spec-version", "1.5", "--target", triple, "--override-filename", written,
                ], check=True)
                shutil.move(f"crates/{crate}/{written}.json", folder)
                for other in Path().glob(f"*/*/{written}.json"):
                    other.unlink()


def tests(folder: Path) -> list[dict]:
    """What each build's test report counts; a system without one stops the release."""
    systems = []
    for target, label in SYSTEMS.items():
        report = folder / f"tests-{target}" / "junit.xml"
        if not report.is_file():
            raise SystemExit(f"error: {label} has no test report {report}")
        total = ElementTree.parse(report).getroot()
        run, failed = int(total.get("tests", 0)), int(total.get("failures", 0)) + int(total.get("errors", 0))
        if not run:
            raise SystemExit(f"error: {label} ran no tests")
        systems.append({"system": label, "target": target, "run": run, "passed": run - failed, "failed": failed})
    return systems


# === Private Functions === #

# === Entry Point === #

if __name__ == "__main__":
    sys.exit(main())
