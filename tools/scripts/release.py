# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Drives a release: a release review, whose merge CI packages, then tags and publishes.

mode     Decide what a green dev validation (or a manual run) should do: open or refresh the
         release review, publish a merged one that dev's validation packaged, or nothing.
prepare  Move every version carrier to the next version, write CHANGELOG.md, and open or refresh
         the release/v<version> pull request into dev.
sign     Sign the packaged SHA256SUMS with minisign, or rehearse it with a throwaway key. Without a
         declared public key the release ships unsigned.
tag      Tag the merged release review and fast-forward main to it.
verify   Check the signature and digests of the published release.
crates   Upload the public crates to crates.io, or try it without uploading.
screenshots  Commit the pictures just taken to the open release review.

The next version is the current one until it is tagged, then git-cliff's bumped version, which
tools/config/cliff.toml keeps to patch bumps while the project is in early development.
"""

# === Imports === #

# Standard Library Imports
import argparse
import base64
import datetime
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import tomllib
import urllib.error
import urllib.request
from pathlib import Path

# Third Party Imports

# Local Imports

# Type Checking Imports


# === Public Exports === #

# === Constants === #

BRANCH = "release/"
SCREENSHOTS = "docs/screenshots"
CLIFF = "tools/config/cliff.toml"
VALIDATION = "ci.yml"
CRATES_INDEX = "https://index.crates.io"
PACKAGE = "target/package"
SUMS = "SHA256SUMS"
SIGNATURE = f"{SUMS}.minisig"
# The key line of a minisign public key file, without its comment.
PUBLIC_KEY = r"RW[A-Za-z0-9+/]{54}"
# Files that carry the version besides Cargo.toml, each with the pattern its version line follows.
CARRIERS = {
    "sdk/python/pyproject.toml": r'(?m)^(version = ")[^"]+(")',
    "sdk/python/uv.lock": r'(name = "kastalia"\nversion = ")[^"]+(")',
    "integrations/claude/.claude-plugin/plugin.json": r'(?m)^(  "version": ")[^"]+(")',
}


# === Types === #

# === Classes === #

class Refusal(Exception):
    """A release step that must not proceed, with the reason to show."""


# === Public Functions === #

def main() -> int:
    """Run one release step."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("step", choices=["mode", "prepare", "sign", "tag", "verify", "crates", "screenshots"])
    parser.add_argument("--sha", help="The revision to tag; the merged release review")
    parser.add_argument("--tag", default="", help="The release's tag, which its signature names")
    parser.add_argument("--rehearse", action="store_true", help="Sign a throwaway file with a throwaway key")
    parser.add_argument("--dry-run", action="store_true", help="Package and build the crates without uploading them")
    args = parser.parse_args()
    try:
        if args.step == "mode":
            outputs = mode()
            print(json.dumps(outputs))
            write_outputs(outputs)
        elif args.step == "prepare":
            prepare()
        elif args.step == "sign" and args.rehearse:
            rehearse_signing()
        elif args.step == "sign":
            public_key, secret = declared_key(), os.environ.get("STKR_SIGNING_KEY", "").strip()
            uploaded = uploaded_signature(args.tag) if public_key else ""
            signed = sign(Path(PACKAGE), args.tag, public_key, secret, uploaded)
            write_outputs({"signed": str(signed).lower()})
        elif args.step == "verify":
            verify(args.tag, declared_key())
        elif args.step == "crates":
            crates(args.dry_run)
        elif args.step == "screenshots":
            screenshots()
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
    skip = {"mode": "skip", "sha": "", "version": version, "run": ""}
    if os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and not validated(head):
        print(f"{head[:7]} has no green dev validation yet; run again once CI passes", flush=True)
        return skip
    tagged = remote_tag(name)
    if tagged and published(name):
        # Released: refresh the review of the next version when commits since warrant one.
        if bumped_version() == version:
            print(f"{name} is released and nothing since warrants a new version", flush=True)
            return skip
    else:
        merge = tagged or merged_review(name, head)
        validation = latest_validation(merge) if merge else None
        if validation and validation["status"] != "completed":
            print(f"dev's validation is still packaging {name} at {merge[:7]}; its end decides", flush=True)
            return skip
        if validation and validation["conclusion"] == "success":
            return {"mode": "release", "sha": merge, "version": version, "run": str(validation["id"])}
        if tagged:
            raise Refusal(f"Release Mode: {name} is tagged but not published, and dev's validation of it is not green")
        # No merged review, or one whose validation failed: the same version gets a review again.
    # A review prepared from an older revision would undo whatever dev gained since, such as a merged
    # release review, so only the newest dev revision may prepare one. Releasing stays open to any run.
    if not at_dev_tip(head):
        print(f"{head[:7]} is no longer the tip of dev; the newest revision prepares the review", flush=True)
        return skip
    return {"mode": "prepare", "sha": head, "version": version, "run": ""}


def prepare() -> None:
    """Bump the version carriers, write the changelog and open or refresh the release review."""
    # Installing the toolchain can rewrite mise.lock and leave caches on a runner; neither is a release change.
    git("checkout", "--", "mise.lock")
    dirty = git("status", "--porcelain", "--untracked-files=no")
    if dirty:
        raise Refusal(f"Prepare Release: the checkout has uncommitted changes:\n{dirty}")
    base = git("rev-parse", "HEAD")
    current = workspace_version()
    released = bool(remote_tag(f"v{current}"))
    planned = bumped_version() if released else current
    if released and planned == current:
        raise Refusal(f"Prepare Release: v{current} is released and nothing since warrants a new version")
    name = f"v{planned}"
    set_version(current, planned)
    run(["cargo", "update", "--workspace"])
    run(["git-cliff", "--config", CLIFF, "--tag", name, "--output", "CHANGELOG.md"])
    branch = BRANCH + name
    # Only tracked carriers change; tool caches a runner leaves behind stay out of the review.
    git("add", "--update")
    keep_pictures()
    # The checks above can take minutes; a review from a revision dev has since left behind would undo it.
    if not at_dev_tip(base):
        raise Refusal(f"Prepare Release: dev moved while {name} was prepared; the newer revision prepares the review")
    if not git("diff", "--cached", "--name-only"):
        raise Refusal(f"Prepare Release: {name} changes no version carrier and no changelog")
    title = f"chore(release): prepare {name}"
    replace_branch(branch, base, title)
    review(branch, title, release_body(name))
    close_older_reviews(branch)


def screenshots() -> None:
    """Commit the pictures just taken to the open release review."""
    reviews = open_reviews()
    if not reviews:
        print("no release review is open, so there is nothing to show these pictures in", flush=True)
        return
    branch = reviews[0]["head"]["ref"]
    git("fetch", "--quiet", "origin", f"refs/heads/{branch}")
    base = git("rev-parse", "FETCH_HEAD")
    # Only the index moves to the review; the pictures stay in the working tree and are the only change.
    git("read-tree", base)
    git("add", "--all", SCREENSHOTS)
    # A refresh in the meantime moves the branch, and GitHub then refuses the commit instead of undoing it.
    commit(branch, base, f"chore(release): show {branch.removeprefix(BRANCH)} in the screenshots")
    print(f"{branch}: committed the new pictures", flush=True)


def keep_pictures() -> None:
    """Stage the open release review's pictures when they are newer than dev's; a refresh starts from dev."""
    for older in open_reviews():
        git("fetch", "--quiet", "origin", f"refs/heads/{older['head']['ref']}")
        if taken("FETCH_HEAD") > taken("HEAD"):
            git("rm", "-r", "--quiet", SCREENSHOTS)
            git("checkout", "FETCH_HEAD", "--", SCREENSHOTS)
            return


def taken(revision: str) -> datetime.datetime:
    """When the newest picture of `revision` was taken."""
    pictures = json.loads(git("show", f"{revision}:{SCREENSHOTS}/manifest.json"))
    return max(datetime.datetime.fromisoformat(picture["captured_at"]) for picture in pictures)


def open_reviews() -> list[dict]:
    """The open release reviews of this repository, the newest first."""
    repository = os.environ["GITHUB_REPOSITORY"]
    pulls = api(f"repos/{repository}/pulls?state=open&base=dev&per_page=100")
    return [pull for pull in pulls if pull["head"]["ref"].startswith(f"{BRANCH}v")
            and (pull["head"]["repo"] or {}).get("full_name") == repository]


def review(branch: str, title: str, body: str) -> None:
    """Open the pull request from `branch` into dev, or refresh the text of the open one."""
    repository = os.environ["GITHUB_REPOSITORY"]
    owner = repository.split("/")[0]
    existing = api(f"repos/{repository}/pulls?state=open&base=dev&head={owner}:{branch}")
    if existing:
        number = existing[0]["number"]
        api(f"repos/{repository}/pulls/{number}", method="PATCH", fields={"body": body})
        print(f"{title}: refreshed #{number}", flush=True)
    else:
        opened = api(f"repos/{repository}/pulls", method="POST", fields={
            "title": title, "head": branch, "base": "dev", "body": body,
        })
        print(f"{title}: opened #{opened['number']}", flush=True)


def close_older_reviews(branch: str) -> None:
    """Close the open release reviews of other versions, with their branches."""
    repository = os.environ["GITHUB_REPOSITORY"]
    for older in open_reviews():
        name = older["head"]["ref"]
        if name != branch:
            api(f"repos/{repository}/pulls/{older['number']}", method="PATCH", fields={"state": "closed"})
            api(f"repos/{repository}/git/refs/heads/{name}", method="DELETE")
            print(f"{name}: closed #{older['number']}", flush=True)


def replace_branch(branch: str, base: str, title: str) -> None:
    """Point `branch` at a commit of the staged changes on `base`."""
    repository = os.environ["GITHUB_REPOSITORY"]
    # The commit is made on a scratch branch: resetting the review's branch to dev first would close the review.
    scratch = f"{branch}-prepare"
    set_branch(scratch, base)
    try:
        set_branch(branch, commit(scratch, base, title))
    finally:
        api(f"repos/{repository}/git/refs/heads/{scratch}", method="DELETE")


def commit(branch: str, base: str, title: str) -> str:
    """Commit the staged changes to `branch`, whose tip is `base`, through GitHub, which signs the commit."""
    paths = [Path(path) for path in git("diff", "--cached", "--no-renames", "--name-only", "-z", base).split("\0") if path]
    additions = [{"path": path.as_posix(), "contents": base64.b64encode(path.read_bytes()).decode("ascii")}
                 for path in paths if path.exists()]
    deletions = [{"path": path.as_posix()} for path in paths if not path.exists()]
    response = api("graphql", method="POST", fields={
        "query": "mutation($input: CreateCommitOnBranchInput!) "
                 "{ createCommitOnBranch(input: $input) { commit { oid signature { isValid } } } }",
        "variables": {"input": {
            "branch": {"repositoryNameWithOwner": os.environ["GITHUB_REPOSITORY"], "branchName": branch},
            "expectedHeadOid": base,
            "message": {"headline": title},
            "fileChanges": {"additions": additions, "deletions": deletions},
        }},
    })
    created = response["data"]["createCommitOnBranch"]["commit"]
    if not (created["signature"] or {}).get("isValid"):
        raise Refusal(f"Commit: GitHub did not sign {created['oid'][:7]}")
    return created["oid"]


def set_branch(branch: str, sha: str) -> None:
    """Point `branch` at `sha` on the remote, creating the branch when it is missing."""
    repository = os.environ["GITHUB_REPOSITORY"]
    if git("ls-remote", "origin", f"refs/heads/{branch}"):
        api(f"repos/{repository}/git/refs/heads/{branch}", method="PATCH", fields={"sha": sha, "force": True})
    else:
        api(f"repos/{repository}/git/refs", method="POST", fields={"ref": f"refs/heads/{branch}", "sha": sha})


def tag(sha: str) -> None:
    """Tag the merged release review at `sha` and fast-forward main to it; running it again changes nothing."""
    git("fetch", "--quiet", "origin", "+refs/heads/main:refs/remotes/origin/main")
    version = tomllib.loads(git("show", f"{sha}:Cargo.toml"))["workspace"]["package"]["version"]
    name = f"v{version}"
    existing = remote_tag(name)
    if existing and existing != sha:
        raise Refusal(f"Tag Release: {name} already names {existing[:7]}; a release tag never moves")
    if not ancestor("origin/main", sha):
        raise Refusal(f"Tag Release: main is not an ancestor of {name}; main only fast-forwards to release tags")
    repository = os.environ["GITHUB_REPOSITORY"]
    if not existing:
        created = api(f"repos/{repository}/git/tags", method="POST", fields={
            "tag": name, "message": f"{os.environ.get('PRODUCT', 'Release')} {name}", "object": sha, "type": "commit",
        })
        api(f"repos/{repository}/git/refs", method="POST", fields={"ref": f"refs/tags/{name}", "sha": created["sha"]})
    api(f"repos/{repository}/git/refs/heads/main", method="PATCH", fields={"sha": sha, "force": False})
    print(f"{name}: tagged at {sha[:7]}; main fast-forwarded", flush=True)


def sign(package: Path, name: str, public_key: str, secret: str, uploaded: str = "") -> bool:
    """Sign the SHA256SUMS in `package` and check the result; False when no public key asks for it.

    minisign writes a different signature each time, so one already uploaded stays while it still fits.
    """
    if not public_key:
        print("no public key is declared, so this release ships unsigned", flush=True)
        return False
    if not name:
        raise Refusal("Sign Release: name the release with --tag")
    if not secret:
        raise Refusal("Sign Release: a public key is declared, but the signing environment has no STKR_SIGNING_KEY")
    for file, digest in checksums(package).items():
        with (package / file).open("rb") as content:
            if hashlib.file_digest(content, "sha256").hexdigest() != digest:
                raise Refusal(f"Sign Release: {file} differs from its line in {SUMS}")
    if uploaded:
        (package / SIGNATURE).write_text(uploaded, encoding="utf-8")
        try:
            check_signature(package, public_key)
        except Refusal:
            print(f"{name}: the uploaded signature is of other files", flush=True)
        else:
            print(f"{name}: kept the uploaded signature", flush=True)
            return True
    with tempfile.TemporaryDirectory() as folder:
        key = Path(folder, "release.key")
        key.touch(mode=0o600)
        key.write_text(f"untrusted comment: minisign secret key\n{secret}\n", encoding="utf-8")
        run(["minisign", "-S", "-W", "-s", str(key), "-m", str(package / SUMS), "-x", str(package / SIGNATURE),
             "-t", f"kastalia {name}"], capture=True)
    check_signature(package, public_key)
    print(f"{name}: signed {SUMS}", flush=True)
    return True


def uploaded_signature(name: str) -> str:
    """The signature an earlier run uploaded to the release `name`, a draft included, or an empty string."""
    repository = os.environ["GITHUB_REPOSITORY"]
    for release in api(f"repos/{repository}/releases?per_page=100"):
        for asset in release["assets"] if release["tag_name"] == name else []:
            if asset["name"] == SIGNATURE:
                return run(["gh", "api", "-H", "Accept: application/octet-stream",
                            f"repos/{repository}/releases/assets/{asset['id']}"], capture=True)
    return ""


def rehearse_signing() -> None:
    """Sign and check a throwaway file with a throwaway key, and make sure a changed list is refused."""
    with tempfile.TemporaryDirectory() as folder:
        package, key, public = Path(folder, "package"), Path(folder, "secret"), Path(folder, "public")
        package.mkdir()
        (package / "file").write_bytes(b"rehearsal")
        (package / SUMS).write_text(f"{hashlib.sha256(b'rehearsal').hexdigest()}  file\n", encoding="utf-8")
        run(["minisign", "-G", "-E", "-W", "-s", str(key), "-p", str(public)], capture=True)
        public_key, secret = (file.read_text(encoding="utf-8").splitlines()[1] for file in (public, key))
        sign(package, "rehearsal", public_key, secret)
        (package / SUMS).write_text(f"{'0' * 64}  file\n", encoding="utf-8")
        try:
            check_signature(package, public_key)
        except Refusal:
            return
        raise Refusal(f"Rehearse Signing: minisign accepted a changed {SUMS}")


def verify(name: str, public_key: str) -> None:
    """Check the published release `name`: the signature of its SHA256SUMS, and GitHub's digest of every file."""
    if not public_key:
        raise Refusal("Verify Release: no public key is declared")
    repository = os.environ["GITHUB_REPOSITORY"]
    with tempfile.TemporaryDirectory() as folder:
        for attempt in range(5):
            try:
                run(["gh", "release", "download", name, "--repo", repository, "--dir", folder, "--clobber",
                     "--pattern", SUMS, "--pattern", SIGNATURE], capture=True)
                break
            except Refusal:
                # GitHub can take a moment to serve what was just published.
                if attempt == 4:
                    raise
                time.sleep(15)
        check_signature(Path(folder), public_key)
        listed = checksums(Path(folder))
    assets = api(f"repos/{repository}/releases/tags/{name}")["assets"]
    served = {asset["name"]: (asset["digest"] or "").removeprefix("sha256:") for asset in assets
              if asset["name"] not in (SUMS, SIGNATURE)}
    differing = sorted(file for file in listed.keys() | served.keys() if listed.get(file) != served.get(file))
    if differing:
        raise Refusal(f"Verify Release: {name} serves files that differ from its {SUMS}: {', '.join(differing)}")
    print(f"{name}: {SUMS} is signed and matches the {len(served)} published files", flush=True)


def check_signature(package: Path, public_key: str) -> None:
    """Refuse a SHA256SUMS in `package` that its signature does not cover."""
    run(["minisign", "-V", "-q", "-P", public_key, "-m", str(package / SUMS), "-x", str(package / SIGNATURE)], capture=True)


def declared_key() -> str:
    """The public key publish.yml declares, or an empty string."""
    key = os.environ.get("SIGNING_PUBLIC_KEY", "").strip()
    if key and not re.fullmatch(PUBLIC_KEY, key):
        raise Refusal("Signing Key: SIGNING_PUBLIC_KEY is not the key line of a minisign public key file")
    return key


def checksums(package: Path) -> dict[str, str]:
    """The digest of each file the SHA256SUMS in `package` lists."""
    lines = (package / SUMS).read_text(encoding="utf-8").splitlines()
    # After the digest come a space and one more character, a space or `*`.
    return {line[66:]: line[:64] for line in lines}


def crates(dry_run: bool) -> None:
    """Upload the crates the workspace makes public, in the order cargo finds, or try it without uploading."""
    if dry_run:
        run(["cargo", "publish", "--workspace", "--locked", "--dry-run"])
        return
    metadata = json.loads(run(["cargo", "metadata", "--no-deps", "--locked", "--format-version", "1"], capture=True))
    # cargo lists no registries for a private crate. It refuses a version that is already there, so a rerun
    # after a partial upload names only the crates still missing.
    missing = [package["name"] for package in metadata["packages"]
               if package["publish"] != [] and not on_crates_io(package["name"], package["version"])]
    if not missing:
        print("every public crate is already on crates.io", flush=True)
        return
    # dev's validation built these crates from their packages, so no build script runs beside the token.
    selected = [argument for name in missing for argument in ("--package", name)]
    run(["cargo", "publish", "--locked", "--no-verify", *selected])


def on_crates_io(name: str, version: str) -> bool:
    """Whether crates.io lists this version of a crate, whose name has at least four letters."""
    try:
        with urllib.request.urlopen(f"{CRATES_INDEX}/{name[:2]}/{name[2:4]}/{name}", timeout=60) as response:
            return any(json.loads(line)["vers"] == version for line in response.read().splitlines())
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return False
        raise Refusal(f"Publish Crates: the crates.io index answered HTTP {error.code} for {name}") from error
    except urllib.error.URLError as error:
        raise Refusal(f"Publish Crates: the crates.io index did not answer for {name}: {error.reason}") from error


def workspace_version() -> str:
    """The workspace version in the checked-out Cargo.toml."""
    return tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]


def bumped_version() -> str:
    """git-cliff's next version from the Conventional Commits since the last tag."""
    return run(["git-cliff", "--config", CLIFF, "--bumped-version"], capture=True).strip().removeprefix("v")


def set_version(current: str, planned: str) -> None:
    """Move the workspace version and the other carriers."""
    if current == planned:
        return
    pinned = re.escape(current)
    carriers = [
        ("Cargo.toml", rf'(?m)^(version = "){pinned}(")'),
        ("Cargo.toml", rf'(?m)^(kastalia-protocol = {{ version = "=){pinned}(")'),
        *CARRIERS.items(),
    ]
    for carrier, pattern in carriers:
        file = Path(carrier)
        file.write_text(substitute(file, file.read_text(encoding="utf-8"), pattern, planned), encoding="utf-8")


def substitute(path: Path, text: str, pattern: str, version: str) -> str:
    """Put `version` into the one version line `pattern` finds, refusing when it finds none."""
    text, count = re.subn(pattern, rf"\g<1>{version}\g<2>", text, count=1)
    if not count:
        raise Refusal(f"Prepare Release: {path} has no version line where {pattern!r} expects one")
    return text


def merged_review(name: str, head: str) -> str:
    """The newest merge of a release/<name> pull request that `head` contains, or an empty string."""
    repository = os.environ["GITHUB_REPOSITORY"]
    owner = repository.split("/")[0]
    reviews = api(f"repos/{repository}/pulls?state=closed&base=dev&head={owner}:{BRANCH}{name}&per_page=100")
    merged = [review for review in reviews if review["merged_at"] and ancestor(review["merge_commit_sha"], head)]
    return max(merged, key=lambda review: review["merged_at"])["merge_commit_sha"] if merged else ""


def latest_validation(sha: str) -> dict | None:
    """The newest run of dev's validation on `sha`."""
    repository = os.environ["GITHUB_REPOSITORY"]
    runs = api(f"repos/{repository}/actions/workflows/{VALIDATION}/runs?branch=dev&event=push&head_sha={sha}")["workflow_runs"]
    return max(runs, key=lambda run: run["id"], default=None)


def published(name: str) -> bool:
    """Whether GitHub has a published release for the tag `name`; a draft does not count."""
    releases = api(f"repos/{os.environ['GITHUB_REPOSITORY']}/releases?per_page=100")
    return any(release["tag_name"] == name and not release["draft"] for release in releases)


def at_dev_tip(sha: str) -> bool:
    """Whether `sha` is still the tip of dev on the remote."""
    return git("ls-remote", "origin", "refs/heads/dev").split()[:1] == [sha]


def ancestor(older: str, newer: str) -> bool:
    """Whether `older` is an ancestor of (or the same revision as) `newer`."""
    return subprocess.run(["git", "merge-base", "--is-ancestor", older, newer], check=False).returncode == 0


def validated(sha: str) -> bool:
    """Whether dev's validation succeeded on `sha`."""
    validation = latest_validation(sha)
    return validation is not None and validation["conclusion"] == "success"


def release_body(name: str) -> str:
    """The release review's description: what merging it does, then the notes."""
    notes = run(["git-cliff", "--config", CLIFF, "--unreleased", "--tag", name, "--strip", "header"], capture=True)
    return (
        f"Merging this pull request releases **{name}**. dev's validation of the merge builds, tests and "
        f"packages it, and once that is green Release tags the merge, fast-forwards main and publishes it.\n\n{notes}"
    )


def remote_tag(name: str) -> str:
    """The revision a remote tag names, or an empty string."""
    listed = git("ls-remote", "--tags", "origin", f"refs/tags/{name}^{{}}", f"refs/tags/{name}")
    lines = dict(reversed(line.split("\t")) for line in listed.splitlines() if "\t" in line)
    return lines.get(f"refs/tags/{name}^{{}}") or lines.get(f"refs/tags/{name}", "")


def api(path: str, method: str = "GET", fields: dict | None = None):
    """Call the GitHub REST API through gh."""
    command = ["gh", "api", "-X", method, path]
    if fields is None:
        return json.loads(run(command, capture=True) or "null")
    return json.loads(run([*command, "--input", "-"], capture=True, stdin=json.dumps(fields)) or "null")


def git(*arguments: str) -> str:
    """Run git and return its trimmed output."""
    return run(["git", *arguments], capture=True).strip()


def run(command: list[str], capture: bool = False, stdin: str | None = None) -> str:
    """Run a command and stop on failure."""
    if not capture:
        print("+", " ".join(command), flush=True)
    result = subprocess.run(command, check=False, text=True, capture_output=capture, input=stdin)
    if result.returncode:
        detail = (result.stderr or result.stdout or "").strip() if capture else ""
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
