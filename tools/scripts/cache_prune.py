# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Prune superseded GitHub Actions caches so fresh saves stay within the storage budget.

Keeps only the newest cache of each family on each ref, where a family is the key without its
trailing revision segments (lockfile hashes, run ids), and every cache of a closed pull request.
GitHub itself removes entries unused for seven days and evicts the least recently used ones once
the repository is over its limit.
"""

# === Imports === #

# Standard Library Imports
import json
import os
import re
import sys
import urllib.parse
import urllib.request
from collections.abc import Iterable, Mapping
from pathlib import Path
from typing import Any

# Third Party Imports

# Local Imports

# Type Checking Imports

# === Constants === #

# Trailing Key Segments That Only Identify a Revision: Lockfile Hashes, Commit Hashes, Run Ids and Attempts.
REVISION = re.compile(r"[0-9a-f]{7,}|[0-9]+")

# === Public Functions === #


def family(key: str) -> str:
    """Name the cache a key revises by dropping its trailing revision segments."""
    segments = key.split("-")
    while len(segments) > 1 and REVISION.fullmatch(segments[-1]):
        segments.pop()
    return "-".join(segments)


def superseded(caches: Iterable[Mapping[str, Any]], closed: str | None = None) -> list[Mapping[str, Any]]:
    """Select every cache but the newest of each family on each ref, and every cache of a closed pull request ref."""
    newest: set[tuple[str, str]] = set()
    selected = []
    for cache in sorted(caches, key=lambda cache: (cache["created_at"], cache["id"]), reverse=True):
        scope = (cache["ref"], family(cache["key"]))
        if cache["ref"] == closed or scope in newest:
            selected.append(cache)
        else:
            newest.add(scope)
    return selected


def main() -> int:
    repository = os.environ["GITHUB_REPOSITORY"]
    closed = None
    if os.environ.get("GITHUB_EVENT_NAME") == "pull_request":
        event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text(encoding="utf-8"))
        if event.get("action") == "closed":
            closed = f"refs/pull/{event['number']}/merge"
    caches = []
    page = 1
    while True:
        entries = (_request("GET", f"repos/{repository}/actions/caches?per_page=100&page={page}") or {}).get("actions_caches", [])
        caches.extend(entries)
        if len(entries) < 100:
            break
        page += 1
    released = 0
    for cache in superseded(caches, closed):
        _request("DELETE", f"repos/{repository}/actions/caches/{cache['id']}")
        released += cache.get("size_in_bytes", 0)
        print(f"Prune Cache: {cache['ref']} {cache['key']}", flush=True)
    print(f"Prune Caches: Released {released / 2**30:.1f} GiB", flush=True)
    return 0


# === Private Functions === #


def _request(method: str, path: str) -> dict[str, Any] | None:
    base = os.environ.get("GITHUB_API_URL", "https://api.github.com")
    request = urllib.request.Request(
        urllib.parse.urljoin(base + "/", path),
        method=method,
        headers={
            "Accept": "application/vnd.github+json",
            "Authorization": "Bearer " + os.environ["GITHUB_TOKEN"],
            "X-GitHub-Api-Version": "2022-11-28",
        },
    )
    with urllib.request.urlopen(request, timeout=60) as response:
        body = response.read()
    return json.loads(body) if body else None


# === Entry Point === #

if __name__ == "__main__":
    sys.exit(main())
