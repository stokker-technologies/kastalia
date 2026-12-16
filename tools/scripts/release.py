# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Drives a release the way dokime and harmos do: a release review, then a tag from CI.

mode     Decide what a green dev validation (or a manual run) should do: open or refresh the
         release review, tag a merged review, or nothing.
prepare  Move every version carrier to the next version, write CHANGELOG.md, and open or refresh
         the release/v<version> pull request into dev.
tag      Tag the merged release review, fast-forward main to it and delete the review branch.

The next version is the current one until it is tagged, then git-cliff's bumped version, which
tools/config/cliff.toml keeps to patch bumps while the project is in early development.
"""

# === Imports === #

# Standard Library Imports
import argparse
import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

# Third Party Imports

# Local Imports

# Type Checking Imports


# === Public Exports === #

# === Constants === #

BRANCH = "release/"
CLIFF = "tools/config/cliff.toml"
VALIDATION = "ci.yml"
# Files that carry the version besides Cargo.toml, each with the pattern its version line follows.
CARRIERS = {
    "sdk/python/pyproject.toml": r'(?m)^(version = ")[^"]+(")',
    "sdk/python/uv.lock": r'(name = "kastalia"\nversion = ")[^"]+(")',
}


# === Types === #

# === Classes === #

class Refusal(Exception):
    """A release step that must not proceed, with the reason to show."""


# === Public Functions === #

def main() -> int:
    """Run one release step."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("step", choices=["mode", "prepare", "tag"])
    parser.add_argument("--sha", help="The revision to tag; the merged release review")
    args = parser.parse_args()
    try:
        if args.step == "mode":
            outputs = mode()
            print(json.dumps(outputs))
            write_outputs(outputs)
        elif args.step == "prepare":
            prepare()
        else:
            tag(args.sha or git("rev-parse", "HEAD"))
    except Refusal as refusal:
        # An annotation shows only its first line, so print the full refusal as well.
        print(refusal, file=sys.stderr, flush=True)
        print(f"::error::{str(refusal).replace(chr(10), ' | ')}", flush=True)
        return 1
    return 0


def mode() -> dict[str, str]:
    """Choose the release step for the validated dev revision checked out."""
    head = git("rev-parse", "HEAD")
    version = workspace_version()
    name = f"v{version}"
    skip = {"mode": "skip", "sha": "", "version": version}
    if os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and not validated(head):
        print(f"{head[:7]} has no green dev validation yet; run again once CI passes", flush=True)
        return skip
    # A review prepared from an older revision would undo whatever dev gained since, such as a merged
    # release review, so only the newest dev revision may prepare one. Tagging stays open to any run.
    stale = git("ls-remote", "origin", "refs/heads/dev").split()[:1] != [head]
    if remote_tag(name):
        # Released: refresh the review of the next version when commits since warrant one.
        if bumped_version() == version:
            print(f"{name} is released and nothing since warrants a new version", flush=True)
            return skip
    else:
        review = merged_review(name, head)
        if review is not None:
            return {"mode": "tag", "sha": review["merge_commit_sha"], "version": version}
    if stale:
        print(f"{head[:7]} is no longer the tip of dev; the newest revision prepares the review", flush=True)
        return skip
    return {"mode": "prepare", "sha": head, "version": version}


def prepare() -> None:
    """Bump the version carriers, write the changelog and open or refresh the release review."""
    # Installing the toolchain can rewrite mise.lock and leave caches on a runner; neither is a release change.
    git("checkout", "--", "mise.lock")
    dirty = git("status", "--porcelain", "--untracked-files=no")
    if dirty:
        raise Refusal(f"Prepare Release: the checkout has uncommitted changes:\n{dirty}")
    current = workspace_version()
    planned = current if not remote_tag(f"v{current}") else bumped_version()
    if planned == current and remote_tag(f"v{current}"):
        raise Refusal(f"Prepare Release: v{current} is released and nothing since warrants a new version")
    name = f"v{planned}"
    set_version(current, planned)
    run(["cargo", "update", "--workspace"])
    run(["git-cliff", "--config", CLIFF, "--tag", name, "--output", "CHANGELOG.md"])
    branch = BRANCH + name
    git("checkout", "-B", branch)
    # Only tracked carriers change; tool caches a runner leaves behind stay out of the review.
    git("add", "--update")
    if git("diff", "--cached", "--name-only"):
        git("-c", "user.name=github-actions[bot]", "-c", "user.email=41898282+github-actions[bot]@users.noreply.github.com",
            "commit", "-m", f"chore(release): prepare {name}")
    else:
        print(f"{name}: nothing to change; the review is current", flush=True)
    git("push", "--force", "origin", f"HEAD:refs/heads/{branch}")
    repository = os.environ["GITHUB_REPOSITORY"]
    owner = repository.split("/")[0]
    existing = api(f"repos/{repository}/pulls?state=open&base=dev&head={owner}:{branch}")
    body = release_body(name)
    if existing:
        number = existing[0]["number"]
        api(f"repos/{repository}/pulls/{number}", method="PATCH", fields={"body": body})
        print(f"{name}: refreshed release review #{number}", flush=True)
    else:
        review = api(f"repos/{repository}/pulls", method="POST", fields={
            "title": f"chore(release): prepare {name}", "head": branch, "base": "dev", "body": body,
        })
        print(f"{name}: opened release review #{review['number']}", flush=True)


def tag(sha: str) -> None:
    """Tag the merged release review at `sha`, fast-forward main and delete the review branch."""
    git("fetch", "--quiet", "--tags", "origin", "+refs/heads/main:refs/remotes/origin/main")
    version = tomllib.loads(git("show", f"{sha}:Cargo.toml"))["workspace"]["package"]["version"]
    name = f"v{version}"
    existing = remote_tag(name)
    if existing and existing != sha:
        raise Refusal(f"Tag Release: {name} already names {existing[:7]}; a release tag never moves")
    if subprocess.run(["git", "merge-base", "--is-ancestor", "origin/main", sha], check=False).returncode:
        raise Refusal(f"Tag Release: main is not an ancestor of {name}; main only fast-forwards to release tags")
    if not existing:
        git("-c", "user.name=github-actions[bot]", "-c", "user.email=41898282+github-actions[bot]@users.noreply.github.com",
            "tag", "-a", name, "-m", f"{os.environ.get('PRODUCT', 'Release')} {name}", sha)
        git("push", "origin", f"refs/tags/{name}")
    git("push", "origin", f"{sha}:refs/heads/main")
    print(f"{name}: tagged at {sha[:7]}; main fast-forwarded", flush=True)
    branch = BRANCH + name
    if subprocess.run(["git", "push", "origin", "--delete", branch], check=False).returncode == 0:
        print(f"{branch}: deleted", flush=True)


def workspace_version() -> str:
    """The workspace version in the checked-out Cargo.toml."""
    return tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]


def bumped_version() -> str:
    """git-cliff's next version from the Conventional Commits since the last tag."""
    return run(["git-cliff", "--config", CLIFF, "--bumped-version"], capture=True).strip().removeprefix("v")


def set_version(current: str, planned: str) -> None:
    """Move the workspace version, the exact local dependency pins and the other carriers."""
    if current == planned:
        return
    path = Path("Cargo.toml")
    text = path.read_text(encoding="utf-8")
    text = re.sub(r'(?m)^(version = ")' + re.escape(current) + '(")', rf"\g<1>{planned}\g<2>", text, count=1)
    text = text.replace(f'version = "={current}" }}', f'version = "={planned}" }}')
    path.write_text(text, encoding="utf-8")
    for carrier, pattern in CARRIERS.items():
        file = Path(carrier)
        if file.is_file():
            file.write_text(re.sub(pattern, rf"\g<1>{planned}\g<2>", file.read_text(encoding="utf-8"), count=1), encoding="utf-8")


def merged_review(name: str, head: str) -> dict | None:
    """The merged release/<name> pull request into dev whose merge commit `head` contains."""
    repository = os.environ["GITHUB_REPOSITORY"]
    owner = repository.split("/")[0]
    reviews = api(f"repos/{repository}/pulls?state=closed&base=dev&head={owner}:{BRANCH}{name}&per_page=100")
    merged = [review for review in reviews if review.get("merged_at") and review.get("merge_commit_sha")]
    for review in sorted(merged, key=lambda review: review["merged_at"], reverse=True):
        target = review["merge_commit_sha"]
        if subprocess.run(["git", "merge-base", "--is-ancestor", target, head], check=False).returncode:
            continue
        version = tomllib.loads(git("show", f"{target}:Cargo.toml"))["workspace"]["package"]["version"]
        if f"v{version}" == name:
            return review
    return None


def validated(sha: str) -> bool:
    """Whether dev's validation succeeded on `sha`."""
    repository = os.environ["GITHUB_REPOSITORY"]
    runs = api(f"repos/{repository}/actions/workflows/{VALIDATION}/runs?branch=dev&event=push&head_sha={sha}")["workflow_runs"]
    return any(run.get("conclusion") == "success" for run in runs)


def release_body(name: str) -> str:
    """The release review's description: what merging it does, then the notes."""
    notes = run(["git-cliff", "--config", CLIFF, "--unreleased", "--tag", name, "--strip", "header"], capture=True)
    return (
        f"Merging this pull request releases **{name}**. Once dev's validation passes on the merge, "
        f"Release tags it, fast-forwards main and publishes the installers.\n\n{notes}"
    )


def remote_tag(name: str) -> str:
    """The revision a remote tag names, or an empty string."""
    listed = git("ls-remote", "--tags", "origin", f"refs/tags/{name}^{{}}", f"refs/tags/{name}")
    lines = dict(reversed(line.split("\t")) for line in listed.splitlines() if "\t" in line)
    return lines.get(f"refs/tags/{name}^{{}}") or lines.get(f"refs/tags/{name}", "")


def api(path: str, method: str = "GET", fields: dict | None = None):
    """Call the GitHub REST API through gh."""
    command = ["gh", "api", "-X", method, path]
    for key, value in (fields or {}).items():
        command += ["-f", f"{key}={value}"]
    return json.loads(run(command, capture=True) or "null")


def git(*arguments: str) -> str:
    """Run git and return its trimmed output."""
    return run(["git", *arguments], capture=True).strip()


def run(command: list[str], capture: bool = False) -> str:
    """Run a command and stop on failure."""
    if not capture:
        print("+", " ".join(command), flush=True)
    result = subprocess.run(command, check=False, text=True, capture_output=capture)
    if result.returncode:
        detail = (result.stderr or result.stdout or "").strip() if capture else ""
        if "not permitted to create or approve pull requests" in detail:
            raise Refusal("Prepare Release: GitHub Actions may not open pull requests here; allow it under "
                          "Settings > Actions > General, or add a RELEASE_TOKEN secret")
        raise Refusal(f"{command[0]} {command[1]} failed ({result.returncode}): {detail}")
    return result.stdout if capture else ""


def write_outputs(outputs: dict[str, str]) -> None:
    """Hand the outputs to the next GitHub Actions jobs."""
    path = os.environ.get("GITHUB_OUTPUT")
    if path:
        with open(path, "a", encoding="utf-8") as output:
            output.write("".join(f"{key}={value}\n" for key, value in outputs.items()))


# === Private Functions === #


# === Entry Point === #

if __name__ == "__main__":
    sys.exit(main())
