# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Seeds the showcase graph, runs the dev app on it and photographs it for the README.

The showcase graph's source is the outline folder `assets/showcase`. Seeding copies it with every
date moved so its newest journal is today, then imports the copy into a fresh graph with the app's
own `--import-outline` flag. Everything lives under `target/showcase`, with its own config and data
folders, so the graphs and settings of an installed Kastalia are never touched.

    python tools/scripts/showcase.py seed [--reset]
    python tools/scripts/showcase.py dev [--reset]
    python tools/scripts/showcase.py screenshots [--only <scene>] [--themes light,dark]

Screenshots drive the debug app through gpui-kit's driver (the `driver` feature). The driver saves
screenshots itself on macOS and Linux; on Windows the window is captured with `PrintWindow`, and on
Linux without a display the app runs in Xvfb and falls back to ImageMagick's `import` when the
driver cannot render offscreen.
"""

# === Imports === #

from __future__ import annotations

import argparse
import datetime
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from dataclasses import dataclass
from pathlib import Path

# === Constants === #

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "assets" / "showcase"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
WORK = TARGET / "showcase"
IMAGES = ROOT / "docs" / "images"

# The day the showcase's dates are written for; seeding moves them all by today minus this.
ANCHOR = datetime.date(2026, 12, 17)

GRAPH = "showcase"
SIZE = (1440, 900)
THEMES = {"light": "Light", "dark": "Dark"}

# What the dev watcher watches, as before the showcase.
WATCH = ["crates", "assets", "proto", "Cargo.toml", "Cargo.lock"]
EXTENSIONS = "rs,toml,proto,json,svg,png,ttf"

DATE = re.compile(r"(\d{4})-(\d{2})-(\d{2})(?: (Mon|Tue|Wed|Thu|Fri|Sat|Sun))?")
JOURNAL = re.compile(r"^(\d{4})_(\d{2})_(\d{2})\.md$")


@dataclass(frozen=True)
class Scene:
    """One screenshot: its file name and the driver lines that bring the view up."""

    name: str
    steps: tuple[str, ...]


def page(title: str) -> tuple[str, ...]:
    """Opens the page `title` through the page search."""
    return ("key escape", "key secondary-k", "wait 400", f"type {title}", "wait 600", "key enter")


SCENES = (
    Scene("journals", ("key escape", "key alt-1")),
    Scene("project", page("Parnassus Stations")),
    Scene("math", page("Fourier Transform")),
    Scene("formatting", page("Formatting")),
    Scene("drawing", page("Delphi Trip")),
    Scene("telemetry", page("Telemetry")),
    Scene("tag", page("book")),
    Scene("tasks", ("key escape", "key alt-6")),
    Scene("pages", ("key escape", "key alt-2")),
    Scene("graph", ("key escape", "key alt-5")),
    Scene("settings", ("key escape", "key alt-1", "wait 500", "key secondary-,")),
)

# === Seeding === #


def shift(text: str, days: int) -> str:
    """`text` with every `YYYY-MM-DD` date, and the weekday after it, moved by `days`."""

    def moved(match: re.Match[str]) -> str:
        try:
            day = datetime.date(int(match[1]), int(match[2]), int(match[3])) + datetime.timedelta(days=days)
        except ValueError:
            return match[0]
        weekday = f" {day.strftime('%a')}" if match[4] else ""
        return f"{day.isoformat()}{weekday}"

    return DATE.sub(moved, text)


def prepare(into: Path) -> Path:
    """Copies the showcase source into `into` with its dates moved to today, and returns the copy."""
    days = (datetime.date.today() - ANCHOR).days
    copy = into / "source"
    shutil.rmtree(copy, ignore_errors=True)
    for path in sorted(SOURCE.rglob("*")):
        relative = path.relative_to(SOURCE)
        if path.is_dir() or relative.name == "README.md":
            continue
        name = relative.name
        if match := JOURNAL.match(name):
            day = datetime.date(int(match[1]), int(match[2]), int(match[3])) + datetime.timedelta(days=days)
            name = day.strftime("%Y_%m_%d.md")
        destination = copy / relative.parent / name
        destination.parent.mkdir(parents=True, exist_ok=True)
        if path.suffix == ".md":
            destination.write_text(shift(path.read_text(encoding="utf-8"), days), encoding="utf-8", newline="\n")
        else:
            shutil.copyfile(path, destination)
    return copy


def build(features: list[str]) -> Path:
    """Builds the app and returns its executable."""
    command = ["cargo", "build", "--locked", "-p", "kastalia-gui", "--message-format=json-render-diagnostics"]
    if features:
        command += ["--features", ",".join(features)]
    process = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True)
    executable = None
    for line in process.stdout.splitlines():
        message = json.loads(line) if line.startswith("{") else {}
        if message.get("reason") == "compiler-artifact" and message.get("target", {}).get("name") == "kastalia":
            executable = message.get("executable") or executable
    if not executable:
        sys.exit("showcase: cargo built no kastalia executable")
    return Path(executable)


@dataclass(frozen=True)
class Profile:
    """A config and data folder of the app's own, holding the showcase graph."""

    folder: Path

    @property
    def graph(self) -> Path:
        return self.folder / "graphs" / GRAPH / "graph.db"

    def environment(self) -> dict[str, str]:
        environment = dict(os.environ)
        environment.update(
            {
                "KASTALIA_CONFIG": str(self.folder),
                "KASTALIA_DATA": str(self.folder),
                "KASTALIA_DB": str(self.graph),
                "KASTALIA_UPDATES": "off",
            }
        )
        return environment

    def settings(self, theme: str | None) -> None:
        """Writes settings that skip the welcome guide and pick `theme`, or follow the system."""
        self.folder.mkdir(parents=True, exist_ok=True)
        choice = f'{{ named = "{theme}" }}' if theme else '"system"'
        (self.folder / "settings.toml").write_text(
            f"theme = {choice}\nwelcomed = true\n\n[updates]\nautomatic = false\n", encoding="utf-8"
        )

    def seed(self, executable: Path, reset: bool) -> None:
        """Imports the showcase into this profile's graph when it has none, or afresh with `reset`."""
        if reset:
            shutil.rmtree(self.folder / "graphs", ignore_errors=True)
        if self.graph.exists():
            return
        with tempfile.TemporaryDirectory() as scratch:
            source = prepare(Path(scratch))
            subprocess.run(
                [str(executable), "--import-outline", str(self.graph), str(source)],
                env=self.environment(),
                check=True,
            )
        print(f"showcase: seeded {self.graph}")


# === Commands === #


def seed(arguments: argparse.Namespace) -> None:
    profile = Profile(WORK / "dev")
    if not (profile.folder / "settings.toml").exists():
        profile.settings(None)
    profile.seed(build([]), arguments.reset)


def dev(arguments: argparse.Namespace) -> None:
    """Seeds the dev profile, then runs the app on it and restarts it when sources change."""
    seed(arguments)
    profile = Profile(WORK / "dev")
    command = ["watchexec", "--restart", "--stop-timeout", "10s", "--debounce", "2s"]
    for path in WATCH:
        command += ["--watch", path]
    command += ["--exts", EXTENSIONS, "--", "cargo", "run", "--locked", "-p", "kastalia-gui"]
    sys.exit(subprocess.call(command, cwd=ROOT, env=profile.environment()))


def screenshots(arguments: argparse.Namespace) -> None:
    executable = build(["driver"])
    scenes = [scene for scene in SCENES if not arguments.only or scene.name in arguments.only.split(",")]
    if not scenes:
        sys.exit(f"showcase: no scene named {arguments.only}; scenes: {', '.join(scene.name for scene in SCENES)}")
    output = Path(arguments.output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    with display():
        for theme in arguments.themes.split(","):
            if theme not in THEMES:
                sys.exit(f"showcase: unknown theme {theme}; themes: {', '.join(THEMES)}")
            profile = Profile(WORK / "screenshots" / theme)
            shutil.rmtree(profile.folder, ignore_errors=True)
            profile.settings(THEMES[theme])
            profile.seed(executable, reset=True)
            photograph(executable, profile, scenes, theme, output)


# === Driving the App === #


class Driver:
    """The running app, driven over its standard input and output."""

    def __init__(self, executable: Path, profile: Profile) -> None:
        environment = profile.environment()
        environment["GPUI_KIT_DRIVER"] = "stdin"
        environment["GPUI_KIT_DRIVER_SIZE"] = f"{SIZE[0]}x{SIZE[1]}"
        self.process = subprocess.Popen(
            [str(executable)],
            cwd=ROOT,
            env=environment,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            encoding="utf-8",
        )

    def send(self, line: str) -> dict:
        assert self.process.stdin and self.process.stdout
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()
        reply = self.process.stdout.readline()
        if not reply:
            sys.exit(f"showcase: the app quit at {line!r}")
        return json.loads(reply)

    def close(self) -> None:
        try:
            self.send("quit")
        except (OSError, SystemExit):
            pass
        try:
            self.process.wait(timeout=20)
        except subprocess.TimeoutExpired:
            self.process.kill()


def photograph(executable: Path, profile: Profile, scenes: list[Scene], theme: str, output: Path) -> None:
    driver = Driver(executable, profile)
    try:
        driver.send("wait 3000")
        for scene in scenes:
            for step in scene.steps:
                reply = driver.send(step)
                if not reply.get("ok"):
                    print(f"showcase: {scene.name}: {step!r} failed: {reply}", file=sys.stderr)
            # Diagrams, math and Typst snippets render in the background.
            driver.send("wait 2500")
            path = output / f"{scene.name}-{theme}.png"
            capture(driver, path)
            print(f"showcase: wrote {path.relative_to(ROOT) if path.is_relative_to(ROOT) else path}")
    finally:
        driver.close()


def capture(driver: Driver, path: Path) -> None:
    """Saves the app's window as a PNG at `path`."""
    if sys.platform == "win32":
        window_png(driver.process.pid, path)
        return
    reply = driver.send(f"screenshot {path}")
    if reply.get("ok"):
        return
    if sys.platform.startswith("linux") and shutil.which("import"):
        subprocess.run(["import", "-window", "root", str(path)], check=True)
        return
    sys.exit(f"showcase: cannot take a screenshot: {reply}")


class display:
    """Starts Xvfb sized to the window when Linux has no display, for as long as the block runs."""

    def __enter__(self) -> display:
        self.server = None
        if sys.platform.startswith("linux") and not os.environ.get("DISPLAY") and not os.environ.get("WAYLAND_DISPLAY"):
            if not shutil.which("Xvfb"):
                sys.exit("showcase: no display; install Xvfb or run under a desktop session")
            os.environ["DISPLAY"] = ":99"
            self.server = subprocess.Popen(
                ["Xvfb", ":99", "-screen", "0", f"{SIZE[0]}x{SIZE[1]}x24"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
            )
            time.sleep(1)
        return self

    def __exit__(self, *_: object) -> None:
        if self.server:
            self.server.terminate()
            self.server.wait()


# === Windows Capture === #


def window_png(pid: int, path: Path) -> None:
    """Captures the visible window of process `pid` with `PrintWindow`, even when it is covered."""
    import ctypes
    from ctypes import wintypes

    user32 = ctypes.WinDLL("user32", use_last_error=True)
    gdi32 = ctypes.WinDLL("gdi32", use_last_error=True)
    # Physical Pixels, So High-DPI Screens Give Sharp Images.
    user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))

    found: list[int] = []

    @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    def visit(hwnd: int, _: int) -> bool:
        owner = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(hwnd):
            found.append(hwnd)
        return True

    for _ in range(50):
        user32.EnumWindows(visit, 0)
        if found:
            break
        time.sleep(0.2)
    if not found:
        sys.exit("showcase: cannot find the app's window")
    hwnd = found[0]
    rect = wintypes.RECT()
    user32.GetClientRect(hwnd, ctypes.byref(rect))
    width, height = rect.right - rect.left, rect.bottom - rect.top

    screen = user32.GetDC(None)
    memory = gdi32.CreateCompatibleDC(screen)
    bitmap = gdi32.CreateCompatibleBitmap(screen, width, height)
    gdi32.SelectObject(memory, bitmap)
    # PW_CLIENTONLY | PW_RENDERFULLCONTENT, Which Also Captures DirectX Content.
    user32.PrintWindow(hwnd, memory, 3)

    class Header(ctypes.Structure):
        _fields_ = [
            ("biSize", wintypes.DWORD),
            ("biWidth", wintypes.LONG),
            ("biHeight", wintypes.LONG),
            ("biPlanes", wintypes.WORD),
            ("biBitCount", wintypes.WORD),
            ("biCompression", wintypes.DWORD),
            ("biSizeImage", wintypes.DWORD),
            ("biXPelsPerMeter", wintypes.LONG),
            ("biYPelsPerMeter", wintypes.LONG),
            ("biClrUsed", wintypes.DWORD),
            ("biClrImportant", wintypes.DWORD),
        ]

    header = Header(ctypes.sizeof(Header), width, -height, 1, 32, 0, 0, 0, 0, 0, 0)
    pixels = ctypes.create_string_buffer(width * height * 4)
    gdi32.GetDIBits(memory, bitmap, 0, height, pixels, ctypes.byref(header), 0)
    gdi32.DeleteObject(bitmap)
    gdi32.DeleteDC(memory)
    user32.ReleaseDC(None, screen)
    write_png(path, width, height, pixels.raw)


def write_png(path: Path, width: int, height: int, bgra: bytes) -> None:
    """Writes 32-bit BGRA rows, top first, as an RGB PNG."""
    rows = bytearray()
    stride = width * 4
    for y in range(height):
        row = bgra[y * stride : (y + 1) * stride]
        rgb = bytearray(width * 3)
        rgb[0::3], rgb[1::3], rgb[2::3] = row[2::4], row[1::4], row[0::4]
        rows += b"\x00" + rgb

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b""))


# === Entry Point === #


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    for name, help in [("seed", "Seed the dev profile's showcase graph"), ("dev", "Run the dev app on the showcase graph")]:
        command = commands.add_parser(name, help=help)
        command.add_argument("--reset", action="store_true", help="Rebuild the showcase graph from its source")
    shots = commands.add_parser("screenshots", help="Photograph the showcase graph for the README")
    shots.add_argument("--only", help="Comma-separated scenes to take")
    shots.add_argument("--themes", default="light,dark", help="Comma-separated themes: light, dark")
    shots.add_argument("--output", default=str(IMAGES), help="Folder for the PNGs")
    arguments = parser.parse_args()
    {"seed": seed, "dev": dev, "screenshots": screenshots}[arguments.command](arguments)


if __name__ == "__main__":
    main()
