# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Writes the text of a release: a table of its downloads, then its changelog.

changelog  Write the changes since the last published release, from the Conventional Commits. Security
           comes first and is always there: the vulnerabilities fixed, and the ones the audit accepted
           for now. The update window shows this part on its own, through latest.json.
text       Put the table in front of the changelog. The table is made from the files being published,
           and a file it has no place for stops the release.
"""

# === Imports === #

# Standard Library Imports
import argparse
import datetime
import html
import json
import subprocess
import sys
from pathlib import Path

# Third Party Imports

# Local Imports

# Type Checking Imports


# === Public Exports === #

# === Constants === #

CLIFF = "tools/config/cliff.toml"
PACKAGE = Path("target/package")
SECTIONS = ["Security", "Added", "Changed", "Fixed"]
# The table's columns, by the Rust target in the file names.
SYSTEMS = {
    "x86_64-pc-windows-msvc": "Windows x64",
    "universal-apple-darwin": "macOS Universal",
    "x86_64-unknown-linux-gnu": "Linux x64",
    "aarch64-unknown-linux-gnu": "Linux arm64",
}
# The rows with a file per system: what a file is called there, by its ending after the target.
ROWS = {
    "Install": {"-setup.exe": "Setup", ".msi": ".msi", ".dmg": ".dmg", ".AppImage": ".AppImage", ".deb": ".deb", ".rpm": ".rpm"},
    "Portable": {".zip": ".zip", ".tar.gz": ".tar.gz"},
}
# pip asks for its own file names, so a wheel names its system differently.
WHEELS = "Python Package"
WHEEL_SYSTEMS = {
    "win_amd64": ("x86_64-pc-windows-msvc", ".whl"),
    "macosx_11_0_arm64": ("universal-apple-darwin", ".whl (Apple Silicon)"),
    "macosx_11_0_x86_64": ("universal-apple-darwin", ".whl (Intel)"),
    "manylinux_2_35_x86_64": ("x86_64-unknown-linux-gnu", ".whl"),
    "manylinux_2_35_aarch64": ("aarch64-unknown-linux-gnu", ".whl"),
}
# The rows with files for every system, by file name.
SHARED = {
    "Checksums": {"SHA256SUMS": "SHA256SUMS", "SHA256SUMS.minisig": ".minisig"},
    "Update Feed": {"latest.json": ".json"},
    "Compliance": {"{binary}-compliance-{version}.zip": ".zip"},
}


# === Types === #

# === Classes === #

# === Public Functions === #

def main() -> int:
    """Write one part of the release text."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("step", choices=["changelog", "text"])
    parser.add_argument("--tag", required=True, help="The release's tag, such as v0.1.13")
    parser.add_argument("--since", help="Cover every release after this tag; the last tag by default")
    parser.add_argument("--audit", type=Path, help="The audit's result, from tools/scripts/audit.py")
    parser.add_argument("--changelog", type=Path, help="The changelog an earlier step wrote")
    parser.add_argument("--repository", help="owner/name on GitHub")
    parser.add_argument("--binary", default="kastalia", help="The binary name the files start with")
    parser.add_argument("--directory", type=Path, default=PACKAGE, help="Where the release's files are")
    parser.add_argument("--output", type=Path, required=True, help="The Markdown file to write")
    args = parser.parse_args()
    if args.step == "changelog":
        audited = json.loads(args.audit.read_text(encoding="utf-8"))["advisories"] if args.audit else []
        text = changelog(commits(args.tag, args.since), audited)
    else:
        if not args.changelog or not args.repository:
            parser.error("text needs --changelog and --repository")
        names = [path.name for path in args.directory.iterdir()]
        address = f"https://github.com/{args.repository}/releases/download/{args.tag}"
        table = downloads(names, args.binary, args.tag.removeprefix("v"), address)
        text = f"## Downloads\n\n{table}\n\n## Changelog\n\n{args.changelog.read_text(encoding='utf-8')}"
    args.output.write_text(text, encoding="utf-8")
    return 0


def commits(tag: str, since: str | None) -> str:
    """git-cliff's changelog of what `tag` releases, a part for each tag in between."""
    reach = f"{since}.." if since else "--unreleased"
    command = ["git-cliff", "--config", CLIFF, "--tag", tag, reach, "--strip", "header"]
    return subprocess.run(command, check=True, stdout=subprocess.PIPE, text=True, encoding="utf-8").stdout


def changelog(text: str, audited: list[dict]) -> str:
    """The changes in `text` as one list per section, with what the audit accepted under Security."""
    sections: dict[str, list[str]] = {name: [] for name in SECTIONS}
    lines: list[str] | None = None
    for line in text.splitlines():
        if line.startswith("### "):
            lines = sections.setdefault(line.removeprefix("### ").strip(), [])
        elif line.startswith("## "):
            lines = None
        elif lines is not None and line.strip():
            lines.append(line)
    sections["Security"] += still_open(audited)
    sections["Security"] = sections["Security"] or ["None to report."]
    return "\n\n".join(f"### {name}\n\n" + "\n".join(lines) for name, lines in sections.items() if lines) + "\n"


def still_open(audited: list[dict]) -> list[str]:
    """A line on the vulnerabilities this release still has, for each package and reason."""
    groups: dict[tuple[str, str, str], list[str]] = {}
    for advisory in audited:
        if advisory["kind"] != "unmaintained":
            key = (advisory["package"], advisory["accepted"]["reason"], advisory["accepted"]["ends"])
            groups.setdefault(key, []).append(f"{advisory['title']} ([{advisory['advisory']}]({advisory['url']}))")
    lines = []
    for (package, reason, day), titles in groups.items():
        ends = datetime.date.fromisoformat(day)
        lines.append(f"- Still open in {package}: {'; '.join(titles)}. {reason} Accepted until {ends:%B} {ends.day}, {ends.year}.")
    return lines


def downloads(names: list[str], binary: str, version: str, address: str) -> str:
    """The table of the files in `names`, as HTML, because a Markdown table has no cell across columns."""
    left = set(names)

    def link(name: str, label: str) -> list[str]:
        if name not in left:
            return []
        left.remove(name)
        return [f'<a href="{address}/{html.escape(name)}">{html.escape(label)}</a>']

    rows: dict[str, dict[str, list[str]]] = {
        row: {target: [entry for ending, label in labels.items() for entry in link(f"{binary}-{version}-{target}{ending}", label)] for target in SYSTEMS}
        for row, labels in ROWS.items()
    }
    rows[WHEELS] = {target: [] for target in SYSTEMS}
    for platform, (target, label) in WHEEL_SYSTEMS.items():
        rows[WHEELS][target] += link(f"{binary}-{version}-py3-none-{platform}.whl", label)
    shared = {
        row: [entry for name, label in labels.items() for entry in link(name.format(binary=binary, version=version), label)]
        for row, labels in SHARED.items()
    }
    if left:
        raise SystemExit(f"error: the downloads table has no place for {', '.join(sorted(left))}")
    systems = [target for target in SYSTEMS if any(cells[target] for cells in rows.values())]
    lines = ["<table>", "<tr><th></th>" + "".join(f"<th>{SYSTEMS[target]}</th>" for target in systems) + "</tr>"]
    for row, cells in rows.items():
        if any(cells.values()):
            lines.append(f"<tr><th>{row}</th>" + "".join(f"<td>{'<br>'.join(cells[target])}</td>" for target in systems) + "</tr>")
    for row, entries in shared.items():
        if entries:
            lines.append(f'<tr><th>{row}</th><td colspan="{len(systems)}">{"<br>".join(entries)}</td></tr>')
    return "\n".join([*lines, "</table>"])


# === Private Functions === #

# === Entry Point === #

if __name__ == "__main__":
    sys.exit(main())
