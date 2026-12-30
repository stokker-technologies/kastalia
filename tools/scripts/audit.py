# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Checks the dependencies against the RustSec advisories, through cargo-deny.

Every advisory fails the check unless tools/config/exceptions.toml accepts it with a reason, an owner
and an end date. An exception past its end date fails too, and so does one that no longer applies.
--output writes the result, which a release publishes in its compliance package.
"""

# === Imports === #

# Standard Library Imports
import argparse
import datetime
import json
import subprocess
import sys
import tomllib
from pathlib import Path

# Third Party Imports

# Local Imports

# Type Checking Imports


# === Public Exports === #

# === Constants === #

DENY = "tools/config/deny.toml"
EXCEPTIONS = Path("tools/config/exceptions.toml")
# What every exception must say, by the type TOML gives it.
FIELDS = {"advisory": str, "reason": str, "until": str, "owner": str, "reviewed": datetime.date, "ends": datetime.date}


# === Types === #

# === Classes === #

# === Public Functions === #

def main() -> int:
    """Audit the dependencies and report what must change."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--output", type=Path, help="Write the result as JSON")
    args = parser.parse_args()
    today = datetime.datetime.now(datetime.timezone.utc).date()
    accepted = exceptions(EXCEPTIONS.read_text(encoding="utf-8"))
    checked = subprocess.run(
        ["cargo", "deny", "--format", "json", "--config", DENY, "check", "advisories"],
        check=False, capture_output=True, text=True, encoding="utf-8",
    )
    found = findings(checked.stderr, checked.returncode)
    problems = judge(found, accepted, today)
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        result = {"date": today.isoformat(), "result": "failed" if problems else "passed", "advisories": found}
        args.output.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    for problem in problems:
        print(f"error: {problem}", file=sys.stderr)
    if not problems:
        print(f"nothing new; {len(found)} accepted, listed in {EXCEPTIONS}" if found else "no known vulnerability")
    return 1 if problems else 0


def exceptions(text: str) -> dict[str, dict]:
    """The accepted advisories in exceptions.toml, by their name."""
    accepted = {}
    for entry in tomllib.loads(text).get("exceptions", []):
        name = entry.get("advisory", "an exception without an advisory")
        wrong = [field for field, kind in FIELDS.items() if not isinstance(entry.get(field), kind) or not entry[field]]
        if wrong or entry.keys() - FIELDS.keys():
            raise SystemExit(f"error: {EXCEPTIONS}: {name} needs exactly {', '.join(FIELDS)}")
        if name in accepted:
            raise SystemExit(f"error: {EXCEPTIONS}: {name} is listed twice")
        accepted[name] = entry
    return accepted


def findings(report: str, code: int) -> list[dict]:
    """The advisories in cargo-deny's JSON lines, each once with every affected version."""
    found: dict[str, dict] = {}
    lines = [json.loads(line) for line in report.splitlines() if line.startswith("{")]
    failed = [line["fields"] for line in lines if line["type"] == "diagnostic" and line["fields"]["severity"] == "error"]
    for fields in failed:
        advisory = fields.get("advisory")
        if not advisory:
            raise SystemExit(f"error: cargo-deny: {fields['message']}")
        entry = found.setdefault(advisory["id"], {
            "advisory": advisory["id"],
            "kind": fields["code"],
            "title": advisory["title"],
            "url": f"https://rustsec.org/advisories/{advisory['id']}",
            "aliases": advisory["aliases"],
            "published": advisory["date"],
            "package": advisory["package"],
            "versions": [],
        })
        # A span is the package's name, version and source.
        entry["versions"] += [label["span"].split()[1] for label in fields["labels"]]
    # Without this, a run that could not fetch the advisories would pass.
    if not any(line["type"] == "summary" for line in lines) or bool(code) != bool(failed):
        raise SystemExit(f"error: cargo-deny did not finish:\n{report}")
    return [found[name] for name in sorted(found)]


def judge(found: list[dict], accepted: dict[str, dict], today: datetime.date) -> list[str]:
    """Note on each advisory how it is accepted, and return what the audit refuses."""
    problems = []
    for advisory in found:
        name = advisory["advisory"]
        exception = accepted.get(name)
        advisory["accepted"] = {field: str(exception[field]) for field in FIELDS if field != "advisory"} if exception else None
        if not exception:
            affected = f"{advisory['package']} {', '.join(advisory['versions'])}"
            problems.append(f"{name}: {affected}: {advisory['title']} ({advisory['url']})")
        elif exception["ends"] < today:
            problems.append(f"{name}: its exception ended on {exception['ends']}; update {advisory['package']} or review it again")
    for name in sorted(accepted.keys() - {advisory["advisory"] for advisory in found}):
        problems.append(f"{name}: no longer applies; remove it from {EXCEPTIONS}")
    return problems


# === Private Functions === #

# === Entry Point === #

if __name__ == "__main__":
    sys.exit(main())
