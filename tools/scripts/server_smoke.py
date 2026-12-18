# ***
#
# kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***


"""Smoke-tests a kastalia-server image: starts it, waits for its health check, and checks that a
fresh server prints a setup code, answers on its well-known route and mints invites.

Usage: python3 tools/scripts/server_smoke.py <image>
"""

# === Imports === #

# Standard Library Imports
import json
import os
import re
import subprocess
import sys
import time
import urllib.request

# === Constants === #

PORT = 18080

# How long one docker call may take, and how long the server may take to become healthy.
CALL_TIMEOUT = 60
READY_TIMEOUT = 60

# A setup code in the logs, which works as the owner's sign-in and must not reach CI output.
SETUP_CODE = re.compile(r"(Setup code:\s*)\S+")

# === Functions === #


def docker(*arguments: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    """Runs docker with `arguments`, for at most CALL_TIMEOUT seconds, and returns its output."""
    return subprocess.run(["docker", *arguments], check=check, capture_output=True, text=True, timeout=CALL_TIMEOUT)


def redacted(text: str) -> str:
    """`text` with any setup code blanked out."""
    return SETUP_CODE.sub(r"\1<redacted>", text)


def healthy(server: list[str]) -> bool:
    """Whether the server's own health check passes within READY_TIMEOUT seconds."""
    deadline = time.monotonic() + READY_TIMEOUT
    while time.monotonic() < deadline:
        if docker(*server, "health", check=False).returncode == 0:
            return True
        time.sleep(1)
    return False


def main() -> int:
    """Runs the smoke test and returns the exit code."""
    if len(sys.argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    image = sys.argv[1]
    name = f"kastalia-smoke-{os.getpid()}"
    server = ["exec", name, "/usr/local/bin/kastalia-server"]
    try:
        docker("run", "-d", "--name", name, "-p", f"127.0.0.1:{PORT}:8080", "-e", "KASTALIA_SERVER_NAME=Smoke Test", image)
        if not healthy(server):
            print(redacted(docker("logs", name, check=False).stderr), file=sys.stderr)
            print("the server never became healthy", file=sys.stderr)
            return 1
        logs = docker("logs", name)
        if "Setup code:" not in logs.stdout + logs.stderr:
            print(redacted(logs.stderr), file=sys.stderr)
            print("no setup code in the logs", file=sys.stderr)
            return 1
        with urllib.request.urlopen(f"http://127.0.0.1:{PORT}/.well-known/kastalia", timeout=5) as response:
            info = json.load(response)
        if info.get("name") != "Smoke Test":
            print(f"unexpected server info {info}", file=sys.stderr)
            return 1
        invite = docker(*server, "invite", "--name", "Ana").stdout.strip()
        if not re.fullmatch(r"[A-Z0-9]{5}-[A-Z0-9]{5}", invite):
            print(f"unexpected invite {invite!r}", file=sys.stderr)
            return 1
        print("server image ok")
        return 0
    finally:
        docker("rm", "-f", name, check=False)


if __name__ == "__main__":
    sys.exit(main())
