# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Builds, previews and packs the documentation site in sites/docs.

    python tools/scripts/docs.py build   # the site, into target/docs/site
    python tools/scripts/docs.py serve   # a preview that follows changes
    python tools/scripts/docs.py image   # the built site as a Docker image, started once as a test

DOCS_BASE sets the path the site is served under, `/` unless set, and DOCS_SITE the address of the
host, for the sitemap and canonical links. The site says in docs.json what it was built from.
"""

# === Imports === #

# Standard Library Imports
import argparse
import json
import os
import shutil
import subprocess
import sys
import time
import tomllib
import urllib.error
import urllib.request
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urljoin, urlsplit

# === Constants === #

ROOT = Path(__file__).resolve().parents[2]
SITE = ROOT / "sites" / "docs"
OUTPUT = ROOT / "target" / "docs" / "site"
CONTEXT = ROOT / "target" / "docs" / "image"
STAMP = OUTPUT / "docs.json"

# How long the image may take to answer its health address.
READY_TIMEOUT = 30

# === Types === #


class Page(HTMLParser):
    """The ids a page has and the addresses it points at."""

    def __init__(self, path: Path) -> None:
        super().__init__()
        self.ids: set[str] = set()
        self.references: list[str] = []
        self.feed(path.read_text(encoding="utf-8"))

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        for name, value in attrs:
            if name == "id" and value:
                self.ids.add(value)
            elif value and (name == "src" or (name == "href" and tag in {"a", "link"})):
                self.references.append(value)


# === Functions === #


def base() -> str:
    """DOCS_BASE with a slash at both ends."""
    path = os.environ.get("DOCS_BASE", "").strip("/")
    return f"/{path}/" if path else "/"


def revision() -> str:
    """The commit checked out here, which links to the repository name."""
    return subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, check=True, capture_output=True, text=True).stdout.strip()


def pnpm(*arguments: str) -> None:
    """Runs pnpm in the site's folder."""
    program = shutil.which("pnpm")
    if program is None:
        sys.exit("pnpm is not installed; run mise install")
    environment = {"ASTRO_TELEMETRY_DISABLED": "1", **os.environ, "DOCS_BASE": base(), "DOCS_REVISION": revision()}
    subprocess.run([program, *arguments], cwd=SITE, env=environment, check=True)


def broken_links(output: Path, prefix: str) -> list[str]:
    """Every link within the site whose page, file or heading does not exist."""
    pages = {path: Page(path) for path in sorted(output.rglob("*.html"))}
    broken = []
    for path, page in pages.items():
        name = path.relative_to(output).as_posix()
        for reference in page.references:
            parts = urlsplit(urljoin(prefix + name.removesuffix("index.html"), reference))
            if parts.scheme or parts.netloc:
                continue
            target = output / unquote(parts.path).removeprefix(prefix)
            if parts.path.endswith("/"):
                target /= "index.html"
            missing = not parts.path.startswith(prefix) or not target.is_file()
            if missing or (parts.fragment and target in pages and unquote(parts.fragment) not in pages[target].ids):
                broken.append(f"{name}: {reference}")
    return broken


def build() -> None:
    """Builds the site and checks its links."""
    shutil.rmtree(OUTPUT, ignore_errors=True)
    pnpm("install", "--frozen-lockfile")
    pnpm("run", "typecheck")
    pnpm("run", "build")
    if broken := broken_links(OUTPUT, base()):
        sys.exit("Broken links:\n" + "\n".join(broken))
    version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    stamp = {"version": version, "revision": revision(), "base": base()}
    STAMP.write_text(json.dumps(stamp, indent=2) + "\n", encoding="utf-8")
    print(f"Built {OUTPUT} for {base()}")


def answer(url: str) -> tuple[int, bytes]:
    """The status and body `url` answers with."""
    try:
        with urllib.request.urlopen(url, timeout=5) as response:
            return response.status, response.read()
    except urllib.error.HTTPError as error:
        return error.code, error.read()


def smoke(tag: str, prefix: str) -> None:
    """Starts the image and checks its health address, first page and answer to a wrong address."""
    run = ["docker", "run", "--detach", "--rm", "--read-only", "--publish", "127.0.0.1::8080", tag]
    container = subprocess.run(run, check=True, capture_output=True, text=True).stdout.strip()
    try:
        port = subprocess.run(["docker", "port", container, "8080"], check=True, capture_output=True, text=True).stdout.split()[0]
        deadline = time.monotonic() + READY_TIMEOUT
        while True:
            try:
                health = answer(f"http://{port}/healthz")[0]
                break
            except OSError:
                if time.monotonic() > deadline:
                    sys.exit(f"{tag} never answered on /healthz")
                time.sleep(0.2)
        first = answer(f"http://{port}/")
        wrong = answer(f"http://{port}{prefix}no-such-page/")
        if health != 200 or first[0] != 200 or b"Kastalia" not in first[1] or wrong[0] != 404 or b"Kastalia" not in wrong[1]:
            sys.exit(f"{tag} answered {health} on /healthz, {first[0]} on its first page and {wrong[0]} on a wrong address")
    finally:
        subprocess.run(["docker", "stop", "--time", "1", container], check=False, capture_output=True)


def image(tag: str) -> None:
    """Lays the built site out under its base path, builds the image from it and tries it."""
    if not STAMP.is_file():
        sys.exit("The site is not built; run mise run docs:build")
    prefix = json.loads(STAMP.read_text(encoding="utf-8"))["base"]
    shutil.rmtree(CONTEXT, ignore_errors=True)
    shutil.copytree(OUTPUT, CONTEXT / "site" / prefix.strip("/"), dirs_exist_ok=True)
    # The Server Looks for the Error Page at the Root, Whatever the Base Path.
    shutil.copyfile(OUTPUT / "404.html", CONTEXT / "site" / "404.html")
    shutil.copyfile(SITE / "Caddyfile", CONTEXT / "Caddyfile")
    shutil.copyfile(SITE / "Dockerfile", CONTEXT / "Dockerfile")
    subprocess.run(["docker", "build", "--build-arg", f"DOCS_BASE={prefix}", "--tag", tag, str(CONTEXT)], check=True)
    smoke(tag, prefix)
    print(f"Built {tag} for {prefix}")


def main() -> None:
    """Runs the command the arguments name."""
    parser = argparse.ArgumentParser(description="Build, preview and pack the documentation site")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("build")
    commands.add_parser("serve")
    commands.add_parser("image").add_argument("--tag", default="kastalia-docs")
    options = parser.parse_args()
    if options.command == "image":
        image(options.tag)
    elif options.command == "serve":
        pnpm("install", "--frozen-lockfile")
        pnpm("run", "dev")
    else:
        build()


# === Entry Point === #

if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
