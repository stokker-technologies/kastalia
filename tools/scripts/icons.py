# /// script
# requires-python = ">=3.12"
# dependencies = ["pillow==12.3.0", "resvg-py==0.6.0"]
# ///
"""Regenerate the operating system's app icons, and the logos the app and its site carry.

`branding/logo.svg` is the single source and `mise run logo` makes the logo files beside it. This
puts them where the app needs them: the default organization pack's logos and icon, `assets/icons/`,
which the installers bake in (PNG sizes for Linux, `icon.ico` for the Windows executable, its
shortcuts and the setup, `icon.icns` for the macOS bundle), the Welcome page's picture, the Claude
integration's icon and the documentation site's favicon.
The macOS icon keeps Apple's grid margin (824 of 1024 px), so it sits at the size of other Dock
icons; the other platforms draw the icon edge to edge.

Run `mise run logo` and then `mise run icons` after changing `branding/logo.svg`, and commit the
result. `--source` and `--output` make the app icons alone from another pack's 1024 px PNG, as
`mise run package --organization` does. Such a pack may put a simpler `icon-small.png`, also
1024 px, beside its icon: sizes up to 64 px are then made from that one.
"""

from __future__ import annotations

import argparse
import shutil
import sys
from collections.abc import Callable
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
BRANDING = ROOT / "branding"
PACK = ROOT / "assets" / "organization"
OUTPUT = ROOT / "assets" / "icons"
WELCOME = ROOT / "assets" / "welcome" / "assets" / "kastalia.png"
CLAUDE = ROOT / "integrations" / "claude" / "icon.png"
FAVICON = ROOT / "sites" / "docs" / "public" / "favicon.svg"

sys.path.insert(0, str(ROOT / "tools"))

import logo

PNGS = {"32x32.png": 32, "128x128.png": 128, "128x128@2x.png": 256, "icon.png": 1024}
ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
# The bundle's sizes below 1024 px.
ICNS_SIZES = [32, 64, 128, 256, 512]
# The largest size made from the small drawing.
SMALL_LIMIT = 64
# Apple's app icon grid: the artwork fills 824 of the 1024 px canvas.
MACOS_CONTENT = 824 / 1024


def scaled(image: Image.Image, size: int) -> Image.Image:
    return image.resize((size, size), Image.Resampling.LANCZOS)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--source", type=Path, help="Another pack's 1024 px PNG master")
    parser.add_argument("--output", type=Path, default=OUTPUT, help="The folder to write the icons to")
    args = parser.parse_args()
    output = args.output.resolve()
    if args.source:
        write(from_master(args.source.resolve()), output)
        return
    write(logo.icon, output)
    # The Shared Script's Own File, So Every Product's Windows Icon Is Made the Same Way.
    shutil.copyfile(BRANDING / "icon.ico", output / "icon.ico")
    place()


def place() -> None:
    """Puts the logo files into the default pack, the Welcome page, the Claude integration and the documentation site."""
    for drawing in ("detailed", "simplified"):
        for color in ("light", "dark"):
            name = f"{drawing}-free-{color}-plain.svg"
            (PACK / "logos").mkdir(exist_ok=True)
            shutil.copyfile(BRANDING / name, PACK / "logos" / name)
    text(PACK / "icons" / "icon.svg", cropped((BRANDING / "simplified-tile-dark-edge.svg").read_text(encoding="utf-8")))
    logo.icon(1024).save(PACK / "icons" / "icon.png", optimize=True)
    logo.raster(cropped((BRANDING / "detailed-tile-dark-edge.svg").read_text(encoding="utf-8")), 128).save(WELCOME, optimize=True)
    logo.icon(512).save(CLAUDE, optimize=True)
    text(FAVICON, adaptive((BRANDING / "simplified-free-light-plain.svg").read_text(encoding="utf-8")))


def text(path: Path, content: str) -> None:
    path.write_text(content, encoding="utf-8", newline="\n")


def cropped(svg: str) -> str:
    """A tile without its margins."""
    return svg.replace('viewBox="0 0 512 512"', 'viewBox="50 50 412 412"')


def adaptive(svg: str) -> str:
    """The light logo that takes the dark one's colors where the browser is dark."""
    ink, _, accent = logo.COLORS["dark"]
    rules = f'[mask="url(#ink)"] {{ fill: {ink} }} [mask="url(#accent)"] {{ fill: {accent} }}'
    head, body = svg.split("\n", 1)
    return f"{head}\n<style>@media (prefers-color-scheme: dark) {{ {rules} }}</style>{body}"


def master(path: Path) -> Image.Image:
    image = Image.open(path).convert("RGBA")
    if image.size != (1024, 1024):
        raise SystemExit(f"{path} must be 1024x1024, not {image.width}x{image.height}")
    return image


def from_master(path: Path) -> Callable[[int], Image.Image]:
    """Draws a size from a pack's PNG, or from its small one within the limit."""
    source = master(path)
    small_path = path.with_name("icon-small.png")
    small = master(small_path) if small_path.is_file() else source
    return lambda size: (small if size <= SMALL_LIMIT else source).resize((size, size), Image.Resampling.LANCZOS)


def padded(sized: Callable[[int], Image.Image], size: int) -> Image.Image:
    """A macOS size: the icon inside Apple's margin."""
    canvas = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    inner = sized(round(size * MACOS_CONTENT)).convert("RGBA")
    offset = (size - inner.width) // 2
    canvas.paste(inner, (offset, offset), inner)
    return canvas


def write(sized: Callable[[int], Image.Image], output: Path) -> None:
    output.mkdir(parents=True, exist_ok=True)
    for name, size in PNGS.items():
        sized(size).save(output / name)
    # Each size is drawn for itself rather than resampled from the next larger one.
    sized(ICO_SIZES[-1]).save(
        output / "icon.ico",
        sizes=[(size, size) for size in ICO_SIZES],
        append_images=[sized(size) for size in ICO_SIZES[:-1]],
    )
    padded(sized, 1024).save(output / "icon.icns", append_images=[padded(sized, size) for size in ICNS_SIZES])


if __name__ == "__main__":
    main()
