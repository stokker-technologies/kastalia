# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

# /// script
# requires-python = ">=3.12"
# dependencies = ["pillow>=11", "pypdfium2>=5"]
# ///
"""Seeds the showcase graph, runs the dev app on it and photographs it for the README.

The showcase graph's source is the outline folder `assets/showcase`. Seeding copies it with every
date moved so its newest journal is today, then imports the copy into a fresh graph with the app's
own `import` command. Everything lives under `target/showcase`, with its own config and data
folders, so the graphs and settings of an installed Kastalia are never touched.

    python tools/scripts/showcase.py seed [--reset]
    python tools/scripts/showcase.py dev [--reset]
    python tools/scripts/showcase.py screenshots [--only <scene>] [--themes light,dark] [--check]

`docs/screenshots` holds the pictures of the latest release: every scene in every theme, and
`manifest.json`, which says what each shows and when and from which revision it was taken. A whole run
replaces the set once every picture is there; a run of some scenes or themes leaves its pictures in
`target/showcase/pictures`, to look at. `--check` compares the committed set with its manifest.

Screenshots drive the debug app through gpui-kit's driver (the `driver` feature). The driver saves
screenshots itself on macOS; on Windows the window is captured with `PrintWindow`, and on Linux with
ImageMagick's `import`, in Xvfb when there is no display.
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
import tomllib
import zlib
from dataclasses import dataclass
from pathlib import Path

# === Constants === #

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "assets" / "showcase"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
WORK = TARGET / "showcase"
SCREENSHOTS = ROOT / "docs" / "screenshots"
MANIFEST = "manifest.json"

# The day the showcase's dates are written for; seeding moves them all by today minus this.
ANCHOR = datetime.date(2026, 12, 17)

GRAPH = "showcase"
SIZE = (1440, 900)
# Pixels per logical pixel in Xvfb; a real display has its own.
SCALE = 1.5
THEMES = {"light": "Light", "dark": "Dark"}

# What the dev watcher watches, as before the showcase.
WATCH = ["crates", "assets", "proto", "Cargo.toml", "Cargo.lock"]
EXTENSIONS = "rs,toml,proto,json,svg,png,ttf"

DATE = re.compile(r"(\d{4})-(\d{2})-(\d{2})(?: (Mon|Tue|Wed|Thu|Fri|Sat|Sun))?")
JOURNAL = re.compile(r"^(\d{4})_(\d{2})_(\d{2})\.md$")


# The agent that edits the journal in the `agents` scene, through `kastalia mcp`.
AGENT = "agent:claude-code"
AGENT_BLOCKS = [
    {
        "content": "Weekly station report, drafted from the telemetry",
        "children": [
            {
                "content": "Swap the panel at station 4 before the next storm",
                "properties": {"status": "todo", "priority": "high"},
            },
            {
                "content": "All six stations reported 99.2 % of their frames; station 4 is down to #highlight[30 %] panel output."
            },
            {"content": "The 40 s gust period at station 3 holds across the week."},
        ],
    }
]


@dataclass(frozen=True)
class Scene:
    """One screenshot: its file name and the driver lines that bring the view up.

    Besides driver commands, a step can be `@agent`, which has the agent append to today's journal
    through `kastalia mcp`, or `@pdf`, which presses Export in the open Export Pages dialog and
    renders the PDF's first page as the picture `pdf-page`. Clicks at coordinates are window-local logical
    pixels for the window size in `SIZE` and the showcase content as written.
    """

    name: str
    steps: tuple[str, ...]
    # Steps after the screenshot, which put the view back for the next scene.
    after: tuple[str, ...] = ()
    # The part of the window kept, as left, top, right and bottom in logical pixels; all of it by default.
    crop: tuple[int, int, int, int] | None = None


def version() -> str:
    """The workspace version, which What's New counts as seen."""
    match = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(encoding="utf-8"), re.MULTILINE)
    return match.group(1) if match else "0.0.0"


def page(title: str) -> tuple[str, ...]:
    """Opens the page `title` through the page search."""
    return ("key escape", "key secondary-k", "wait 400", f"type {title}", "wait 600", "key enter", "wait 1000")


# The first page of the PDF the `export` scene writes, a picture besides the scenes'.
PRINTED = "pdf-page"

# A drawing board at the window's size instead of the screen's, its content fitted.
BOARD = ("wait 1500", f"resize {SIZE[0]} {SIZE[1]}", "wait 800", "click id:fit", "wait 500")

SCENES = (
    Scene("journals", ("key escape", "key alt-1"), crop=(335, 95, 1340, 827)),
    Scene("project", page("Parnassus Stations")),
    Scene("math", page("Fourier Transform"), crop=(335, 220, 1340, 800)),
    Scene("callouts", page("Field Guide"), crop=(335, 219, 1340, 512)),
    # The drawing block sits at the middle of the Delphi Trip page; clicking it opens its tools. A board
    # fills the screen, so it goes back to the window's size to look the same on every display.
    Scene(
        "whiteboard",
        (*page("Delphi Trip"), "click 860 400", "wait 800", "click id:expand", *BOARD),
        ("key escape", "key escape"),
        crop=(0, 0, 1440, 770),
    ),
    # Clicking the D2 diagram on the project page edits it: its source above, the drawing below.
    Scene("d2", (*page("Parnassus Stations"), "click 880 520"), ("key escape",), crop=(385, 339, 1330, 834)),
    Scene(
        "export",
        (
            *page("Parnassus Stations"),
            "key secondary-shift-p",
            "wait 400",
            "type Pages as PDF",
            "wait 500",
            "key enter",
            "wait 800",
            "type Parnassus",
            "wait 400",
            "click label:PDF",
        ),
        ("@pdf",),
        crop=(500, 90, 940, 648),
    ),
    # The table query edited: its source above, live results below.
    Scene(
        "query-editing",
        (*page("Open Work"), "move 700 280", "wait 400", "click id:edit-source nth=0", "wait 800"),
        ("key escape",),
        crop=(335, 190, 1340, 691),
    ),
    Scene("tasks", ("key escape", "key alt-6"), crop=(335, 95, 1340, 726)),
    Scene("pages", ("key escape", "key alt-2")),
    Scene("graph", ("key escape", "key alt-5")),
    # From here on the scenes change the graph. The image's Annotate button shows under the pointer.
    Scene(
        "annotate",
        (
            *page("Station Map"),
            "move 860 400",
            "wait 400",
            "click id:annotate",
            *BOARD,
            "click id:circle",
            "drag 936 274 to 1070 370",
            "click id:move-up-right",
            "drag 790 172 to 938 279",
            "click id:text-size",
            "wait 300",
            "click label:Large",
            "click id:type",
            "click 600 135",
            "wait 400",
            "type Swap this panel",
            "click id:mouse-pointer-2",
            "click 300 860",
        ),
        ("key escape", "key escape"),
        crop=(287, 0, 1360, 575),
    ),
    # The panel opens first: with it closed, the first edit shows a notice.
    Scene(
        "agents",
        ("key escape", "key alt-1", "key secondary-alt-b", "wait 500", "@agent"),
        ("key secondary-alt-b",),
        crop=(270, 25, 1440, 640),
    ),
    Scene(
        "server",
        ("key escape", "key alt-1", "wait 500", "key secondary-,", "wait 800", "click label:Server"),
        ("key escape",),
        crop=(510, 150, 1130, 684),
    ),
    Scene(
        "commands",
        (*page("Parnassus Stations"), "key secondary-shift-p", "wait 500", "type go", "wait 500"),
        ("key escape",),
    ),
    # Two highlights in the PDF: each is a selection, then a color from the menu at its end. Go to Note opens
    # the page they were filed on, where a block goes under the second. Last, as the
    # PDF stays open.
    Scene(
        "reader",
        (
            *page("Rime on Anemometers"),
            "click id:file-0",
            "wait 2000",
            "drag 883 213 to 1198 213 steps=20",
            "wait 600",
            "click 1213 241",
            "wait 600",
            "drag 926 769 to 1150 769 steps=20",
            "wait 600",
            "click 1188 797",
            "wait 800",
            "click 1000 769",
            "wait 600",
            "click 1158 797",
            "wait 1200",
            "key enter",
            "wait 300",
            "key enter",
            "wait 300",
            "key tab",
            "type Flag it in the importer: calm here, 8 m/s next door.",
            "wait 300",
            "key escape",
            "wait 300",
            "key escape",
        ),
    ),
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


def build(features: list[str], package: str = "kastalia-gui", name: str = "kastalia") -> Path:
    """Builds `package` and returns its executable `name`, the app by default."""
    command = ["cargo", "build", "--locked", "-p", package, "--message-format=json-render-diagnostics"]
    if features:
        command += ["--features", ",".join(features)]
    process = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True)
    executable = None
    for line in process.stdout.splitlines():
        message = json.loads(line) if line.startswith("{") else {}
        if message.get("reason") == "compiler-artifact" and message.get("target", {}).get("name") == name:
            executable = message.get("executable") or executable
    if not executable:
        sys.exit(f"showcase: cargo built no {name} executable")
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
        # It Would Open That Graph on Every Start, Not the Last One Opened in This Profile.
        environment.pop("KASTALIA_DB", None)
        environment.update(
            {
                "KASTALIA_CONFIG": str(self.folder),
                "KASTALIA_DATA": str(self.folder),
                "KASTALIA_UPDATES": "off",
            }
        )
        return environment

    def settings(self, theme: str | None, agents: tuple[str, ...] = ()) -> None:
        """Writes settings that skip the welcome guide and What's New and pick `theme`, or follow the system. The
        right sidebar shows Agent Edits, and `agents` may edit the graph without asking."""
        self.folder.mkdir(parents=True, exist_ok=True)
        choice = f'{{ named = "{theme}" }}' if theme else '"system"'
        allowed = ", ".join(f'"{agent}"' for agent in agents)
        (self.folder / "settings.toml").write_text(
            f'theme = {choice}\nwelcomed = true\nwhats_new = "{version()}"\npanel = "agent-edits"\n\n[agents]\n{GRAPH} = [{allowed}]\n\n'
            "[updates]\nautomatic = false\n",
            encoding="utf-8",
        )

    def register(self) -> None:
        """Lists the showcase in this profile's graphs: a new profile opens it, and later ones can switch back to it."""
        registry = self.folder / "graphs.toml"
        listed = registry.read_text(encoding="utf-8") if registry.exists() else ""
        if any(Path(graph["path"]) == self.graph for graph in tomllib.loads(listed).get("graph", [])):
            return
        self.folder.mkdir(parents=True, exist_ok=True)
        entry = f"[[graph]]\nname = {json.dumps(GRAPH)}\npath = {json.dumps(str(self.graph), ensure_ascii=False)}\n"
        registry.write_text(f"{listed.rstrip()}\n\n{entry}".lstrip(), encoding="utf-8")

    def seed(self, executable: Path, reset: bool) -> None:
        """Imports the showcase into this profile's graph when it has none, or afresh with `reset`."""
        if reset:
            shutil.rmtree(self.graph.parent, ignore_errors=True)
        self.register()
        if self.graph.exists():
            return
        with tempfile.TemporaryDirectory() as scratch:
            source = prepare(Path(scratch))
            subprocess.run(
                [str(executable), "import", str(source), str(self.graph), "--from", "outline", "--create"],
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
    """Takes the pictures, or checks the committed ones, and replaces the set when all of them worked."""
    if arguments.check:
        problems = differences()
        if problems:
            sys.exit("\n".join(["showcase: docs/screenshots and its manifest disagree:", *problems]))
        return
    names = arguments.only.split(",") if arguments.only else [scene.name for scene in SCENES]
    themes = arguments.themes.split(",") if arguments.themes else list(THEMES)
    if unknown := set(names) - {scene.name for scene in SCENES}:
        sys.exit(f"showcase: no scene {', '.join(unknown)}; scenes: {', '.join(scene.name for scene in SCENES)}")
    if unknown := set(themes) - set(THEMES):
        sys.exit(f"showcase: no theme {', '.join(unknown)}; themes: {', '.join(THEMES)}")
    executable = build(["driver"])
    scenes = [scene for scene in SCENES if scene.name in names]
    output = WORK / "pictures"
    shutil.rmtree(output, ignore_errors=True)
    output.mkdir(parents=True)
    pictures: list[dict] = []
    with display():
        for theme in themes:
            profile = Profile(WORK / "screenshots" / theme)
            shutil.rmtree(profile.folder, ignore_errors=True)
            profile.settings(THEMES[theme], agents=(AGENT,))
            profile.seed(executable, reset=True)
            pictures += photograph(executable, profile, scenes, theme, output)
    if arguments.only or arguments.themes:
        return
    (output / MANIFEST).write_text(json.dumps(pictures, indent=2) + "\n", encoding="utf-8", newline="\n")
    shutil.rmtree(SCREENSHOTS, ignore_errors=True)
    shutil.copytree(output, SCREENSHOTS)
    print(f"showcase: replaced {shown(SCREENSHOTS)}")


def differences() -> list[str]:
    """Where the committed pictures and their manifest disagree, one line each."""
    try:
        manifest = json.loads((SCREENSHOTS / MANIFEST).read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        return [f"{MANIFEST}: {error}"]
    problems = []
    listed = {picture["image"]: picture for picture in manifest}
    present = {path.name for path in SCREENSHOTS.iterdir()} - {MANIFEST}
    themed = {f"{picture['scene']}-{theme}.png" for picture in manifest for theme in THEMES}
    for image in sorted(themed | listed.keys() | present):
        if image not in present:
            problems.append(f"{image}: missing")
        elif image not in listed:
            problems.append(f"{image}: not in {MANIFEST}")
        else:
            picture = listed[image]
            if image != f"{picture['scene']}-{picture['theme']}.png":
                problems.append(f"{image}: listed as another scene or theme")
            if picture["size"] != png_size(SCREENSHOTS / image):
                problems.append(f"{image}: not the size listed")
            if not re.fullmatch(r"[0-9a-f]{40}", picture["revision"]):
                problems.append(f"{image}: no full revision")
            if datetime.datetime.fromisoformat(picture["captured_at"]).tzinfo is None:
                problems.append(f"{image}: no time zone")
    return problems


# === Driving the App === #


class Driver:
    """The running app, driven over its standard input and output."""

    def __init__(self, executable: Path, profile: Profile) -> None:
        environment = profile.environment()
        # The Driven App Saves Exports Here Instead of Asking Where.
        environment["KASTALIA_DRIVER_SAVE"] = str(profile.folder / "export.pdf")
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


def photograph(executable: Path, profile: Profile, scenes: list[Scene], theme: str, output: Path) -> list[dict]:
    """Takes `scenes` in `theme` and returns their manifest entries. A step that fails ends the run."""
    revision = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True)
    pictures = []

    def record(name: str, path: Path) -> None:
        pictures.append(
            {
                "scene": name,
                "theme": theme,
                "image": path.name,
                "size": png_size(path),
                "revision": revision.stdout.strip(),
                "captured_at": datetime.datetime.now().astimezone().isoformat(timespec="seconds"),
            }
        )
        print(f"showcase: wrote {shown(path)}")

    driver = Driver(executable, profile)

    def run(scene: Scene, step: str) -> None:
        if step == "@agent":
            agent(executable, profile)
        elif step == "@pdf":
            path = output / f"{PRINTED}-{theme}.png"
            export_pdf(driver, profile, path)
            record(PRINTED, path)
        else:
            reply = driver.send(step)
            if not reply.get("ok"):
                sys.exit(f"showcase: {scene.name}: {step!r} failed: {reply}")

    try:
        driver.send("wait 3000")
        for scene in scenes:
            for step in scene.steps:
                run(scene, step)
            # Diagrams, math and Typst snippets render in the background.
            driver.send("wait 2500")
            # The Pointer Rests on Nothing, So No Tooltip or Hover Shows.
            driver.send(f"move {SIZE[0] - 1} {SIZE[1] - 1}")
            driver.send("wait 400")
            path = output / f"{scene.name}-{theme}.png"
            capture(driver, path)
            if scene.crop:
                crop(path, scene.crop)
            record(scene.name, path)
            for step in scene.after:
                run(scene, step)
    finally:
        driver.close()
    return pictures


def shown(path: Path) -> Path:
    return path.relative_to(ROOT) if path.is_relative_to(ROOT) else path


def agent(executable: Path, profile: Profile) -> None:
    """Has `AGENT` append `AGENT_BLOCKS` to today's journal through `kastalia mcp`, which reaches
    the running app's graph service, as an agent would."""
    process = subprocess.Popen(
        [str(executable), "mcp", str(profile.graph.parent), "--principal", AGENT],
        env=profile.environment(),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        encoding="utf-8",
    )
    assert process.stdin and process.stdout

    def send(message: dict, reply: bool = True) -> dict:
        process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        process.stdin.flush()
        return json.loads(process.stdout.readline()) if reply else {}

    client = {"name": "showcase", "version": "1"}
    send(
        {
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": client},
        }
    )
    send({"method": "notifications/initialized"}, reply=False)
    answer = send(
        {"id": 2, "method": "tools/call", "params": {"name": "append_blocks", "arguments": {"blocks": AGENT_BLOCKS}}}
    )
    if answer.get("error") or answer.get("result", {}).get("isError"):
        sys.exit(f"showcase: the agent's edit failed: {answer}")
    process.stdin.close()
    process.wait(timeout=20)


def export_pdf(driver: Driver, profile: Profile, image: Path) -> None:
    """Presses Export in the open dialog, waits for the PDF and renders its first page as `image`."""
    import pypdfium2

    pdf = profile.folder / "export.pdf"
    pdf.unlink(missing_ok=True)
    driver.send("key enter")
    for _ in range(120):
        if pdf.exists() and pdf.stat().st_size > 0:
            break
        driver.send("wait 500")
    else:
        sys.exit("showcase: the export wrote no PDF")
    driver.send("wait 1000")
    pypdfium2.PdfDocument(pdf)[0].render(scale=110 / 72).to_pil().save(image, optimize=True)


def capture(driver: Driver, path: Path) -> None:
    """Saves the app's window as a PNG at `path`."""
    if sys.platform == "win32":
        window_png(driver.process.pid, path)
    elif sys.platform == "darwin":
        reply = driver.send(f"screenshot {path}")
        if not reply.get("ok"):
            sys.exit(f"showcase: cannot take a screenshot: {reply}")
    else:
        subprocess.run(["import", "-window", "Kastalia", str(path)], check=True)


def crop(path: Path, box: tuple[int, int, int, int]) -> None:
    """Keeps `box`, in logical pixels, of the window's PNG at `path`, whatever the screen's scale."""
    from PIL import Image

    with Image.open(path) as image:
        scale = image.width / SIZE[0]
        part = image.convert("RGB").crop(tuple(round(edge * scale) for edge in box))
    part.save(path, optimize=True)


def png_size(path: Path) -> dict[str, int]:
    """The size in the header of the PNG at `path`."""
    width, height = struct.unpack(">II", path.read_bytes()[16:24])
    return {"width": width, "height": height}


class display:
    """Starts Xvfb sized to the window when Linux has no display, for as long as the block runs."""

    def __enter__(self) -> display:
        self.server = None
        if sys.platform.startswith("linux") and not os.environ.get("DISPLAY") and not os.environ.get("WAYLAND_DISPLAY"):
            if not shutil.which("Xvfb"):
                sys.exit("showcase: no display; install Xvfb or run under a desktop session")
            os.environ["DISPLAY"] = ":99"
            os.environ["GPUI_X11_SCALE_FACTOR"] = str(SCALE)
            # Larger Than the Window, Which GPUI Does Not Open at the Very Edge.
            self.server = subprocess.Popen(
                ["Xvfb", ":99", "-screen", "0", f"{round(SIZE[0] * SCALE) + 100}x{round(SIZE[1] * SCALE) + 100}x24"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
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
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(bytes(rows), 9))
        + chunk(b"IEND", b"")
    )


# === Entry Point === #


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    for name, help in [
        ("seed", "Seed the dev profile's showcase graph"),
        ("dev", "Run the dev app on the showcase graph"),
    ]:
        command = commands.add_parser(name, help=help)
        command.add_argument("--reset", action="store_true", help="Rebuild the showcase graph from its source")
    shots = commands.add_parser("screenshots", help="Photograph the showcase graph into docs/screenshots")
    shots.add_argument("--only", help="Comma-separated scenes to try, without replacing the set")
    shots.add_argument("--themes", help="Comma-separated themes to try, light or dark, without replacing the set")
    shots.add_argument("--check", action="store_true", help="Check the committed set instead")
    arguments = parser.parse_args()
    {"seed": seed, "dev": dev, "screenshots": screenshots}[arguments.command](arguments)


if __name__ == "__main__":
    main()
