# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Signs a release's update files and writes its update feed (latest.json).

Every platform the release has a portable archive for (<binary>-<version>-<Rust target>.zip or
.tar.gz) must have its update files: on Windows the zip of the install folder ("files"), which the
update helper swaps in, plus the setup ("setup") for copies from before the helper; the macOS
archive ("app"); or the AppImage ("appimage"). Each is signed with `cargo packager signer sign`, which reads the key
from CARGO_PACKAGER_SIGN_PRIVATE_KEY, and checked against the public key that installed copies trust,
assets/update/public-key.txt. Without that public key there is no feed, and a missing or different
private key stops the release. Installed copies look for a file and its signature under
<os>-<arch>-<kind>, whatever the file is called, so those keys never change. The feed points at the
release's download URLs, so it is valid once the release is published; apps find it at
<repository>/releases/latest/download/latest.json. See docs/updates.md.
"""

# === Imports === #

# Standard Library Imports
import argparse
import base64
import datetime
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

# Third Party Imports

# Local Imports
from package import arch_name, os_name

# Type Checking Imports


# === Public Exports === #

# === Constants === #

PACKAGE = Path("target/package")
PUBLIC_KEY = Path("assets/update/public-key.txt")
# Each operating system's update files, by their ending after <binary>-<version>-<Rust target>, and kind.
# Windows "setup" stays for copies of 0.1.4 and earlier, which run the setup to update.
UPDATES = {
    "windows": [(".zip", "files"), ("-setup.exe", "setup")],
    "macos": [(".tar.gz", "app")],
    "linux": [(".AppImage", "appimage")],
}
# Notes longer than this are cut; the release page has them all.
NOTES_LIMIT = 8000


# === Types === #

# === Classes === #

# === Public Functions === #

def main() -> int:
    """Sign the update files and write the feed."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--tag", required=True, help="The release tag, such as v0.1.1")
    parser.add_argument("--repository", required=True, help="owner/name on GitHub")
    parser.add_argument("--binary", default="kastalia", help="The binary name every asset starts with")
    parser.add_argument("--directory", type=Path, default=PACKAGE, help="Where the release assets are")
    parser.add_argument("--notes", type=Path, help="Markdown release notes")
    parser.add_argument("--output", type=Path, help="The feed to write; latest.json in the directory by default")
    args = parser.parse_args()

    trusted = PUBLIC_KEY.read_text().strip()
    if not trusted:
        print(f"{PUBLIC_KEY} is empty, so this release has no update feed")
        return 0
    if not os.environ.get("CARGO_PACKAGER_SIGN_PRIVATE_KEY"):
        raise SystemExit(f"error: {PUBLIC_KEY} holds a key, but this job has no UPDATE_SIGNING_KEY")

    version = args.tag.removeprefix("v")
    base = f"https://github.com/{args.repository}/releases"
    feed = {
        "version": version,
        "notes": notes(args.notes),
        "pub_date": datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z"),
        "page": f"{base}/tag/{args.tag}",
        "platforms": platforms(args.directory, args.binary, version, f"{base}/download/{args.tag}", trusted),
    }
    output = args.output or args.directory / "latest.json"
    output.write_text(json.dumps(feed, indent=2) + "\n")
    for key, asset in feed["platforms"].items():
        print(f"{key}: {asset['url']}")
    return 0


def platforms(directory: Path, binary: str, version: str, download: str, trusted: str) -> dict:
    """Sign and check every platform's update file and return the feed entries; refuse a missing one."""
    pattern = re.compile(rf"^{re.escape(binary)}-{re.escape(version)}-(?P<target>[a-z0-9_]+(-[a-z0-9_]+){{2,3}})\.(zip|tar\.gz)$")
    portables = [match for path in sorted(directory.iterdir()) if (match := pattern.match(path.name))]
    if not portables:
        raise SystemExit(f"error: no {binary} {version} portable archives in {directory}")
    entries = {}
    for match in portables:
        target = match["target"]
        system = os_name(target)
        for ending, kind in UPDATES[system]:
            asset = directory / f"{binary}-{version}-{target}{ending}"
            if not asset.is_file():
                raise SystemExit(f"error: {match[0]} has no update file {asset.name}")
            subprocess.run(["cargo", "packager", "signer", "sign", str(asset)], check=True)
            signature = Path(f"{asset}.sig")
            check(asset, signature.read_text(), trusted)
            entries[f"{system}-{arch_name(target)}-{kind}"] = {
                "url": f"{download}/{asset.name}",
                "signature": signature.read_text().strip(),
                "size": asset.stat().st_size,
            }
            # The feed carries it, so the release needs no copy.
            signature.unlink()
    return entries


def check(asset: Path, signature: str, trusted: str) -> None:
    """Refuse a signature that installed copies would refuse. Both texts are minisign files in base64."""
    key = base64.b64decode(trusted).decode().splitlines()[1]
    with tempfile.NamedTemporaryFile("wb", suffix=".minisig") as file:
        file.write(base64.b64decode(signature))
        file.flush()
        if subprocess.run(["minisign", "-V", "-q", "-P", key, "-m", str(asset), "-x", file.name], check=False).returncode:
            raise SystemExit(f"error: {asset.name} is signed with a key that installed copies don't trust")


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
