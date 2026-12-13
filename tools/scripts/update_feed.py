# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Writes the update feed (latest.json) for a release from its signed update files.

Every <name>.sig beside an update file adds that file under its <os>-<arch>-<kind> key: the
Windows setup as "setup", the macOS archive as "app" and the AppImage as "appimage". The feed
points at the release's download URLs, so it is valid once the release is published; apps find
it at <repository>/releases/latest/download/latest.json. See docs/updates.md.
"""

# === Imports === #

# Standard Library Imports
import argparse
import datetime
import json
import re
import sys
from pathlib import Path

# Third Party Imports

# Local Imports

# Type Checking Imports


# === Public Exports === #

# === Constants === #

PACKAGE = Path("target/package")
# Update kinds by file ending, after <binary>-<version>-<os>-<arch>.
KINDS = {"-setup.exe": "setup", ".tar.gz": "app", ".AppImage": "appimage"}
# Notes longer than this are cut; the release page has them all.
NOTES_LIMIT = 8000


# === Types === #

# === Classes === #

# === Public Functions === #

def main() -> int:
    """Collect the signed files and write the feed."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--tag", required=True, help="The release tag, such as v0.1.1")
    parser.add_argument("--repository", required=True, help="owner/name on GitHub")
    parser.add_argument("--binary", default="kastalia", help="The binary name every asset starts with")
    parser.add_argument("--directory", type=Path, default=PACKAGE, help="Where the release assets are")
    parser.add_argument("--notes", type=Path, help="Markdown release notes")
    parser.add_argument("--output", type=Path, help="The feed to write; latest.json in the directory by default")
    args = parser.parse_args()

    version = args.tag.removeprefix("v")
    base = f"https://github.com/{args.repository}/releases"
    feed = {
        "version": version,
        "notes": notes(args.notes),
        "pub_date": datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z"),
        "page": f"{base}/tag/{args.tag}",
        "platforms": platforms(args.directory, args.binary, version, f"{base}/download/{args.tag}"),
    }
    if not feed["platforms"]:
        print("error: no signed update files found", file=sys.stderr)
        return 1
    output = args.output or args.directory / "latest.json"
    output.write_text(json.dumps(feed, indent=2) + "\n")
    for key, asset in feed["platforms"].items():
        print(f"{key}: {asset['url']}")
    return 0


def platforms(directory: Path, binary: str, version: str, download: str) -> dict:
    """The feed entries for every signed update file in the directory."""
    pattern = re.compile(rf"^{re.escape(binary)}-{re.escape(version)}-(?P<os>[a-z]+)-(?P<arch>[a-z0-9_]+)(?P<end>.+)$")
    entries = {}
    for signature in sorted(directory.glob(f"{binary}-*.sig")):
        asset = signature.with_suffix("")
        match = pattern.match(asset.name)
        kind = KINDS.get(match["end"]) if match else None
        if not match or not kind or not asset.is_file():
            print(f"skipping {signature.name}: not an update file", file=sys.stderr)
            continue
        if kind == "app" and match["os"] != "macos":
            continue
        entries[f"{match['os']}-{match['arch']}-{kind}"] = {
            "url": f"{download}/{asset.name}",
            "signature": signature.read_text().strip(),
            "size": asset.stat().st_size,
        }
    return entries


def notes(path: Path | None) -> str:
    """The release notes, cut to a length an update dialog can show."""
    if not path or not path.is_file():
        return ""
    text = path.read_text().strip()
    return text if len(text) <= NOTES_LIMIT else text[:NOTES_LIMIT].rstrip() + "\n\n…"


# === Private Functions === #

# === Entry Point === #

if __name__ == "__main__":
    sys.exit(main())
