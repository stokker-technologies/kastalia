# /// script
# requires-python = ">=3.12"
# dependencies = ["pillow>=11"]
# ///
"""Regenerate the operating system's app icons from the organization pack's icon.

The organization pack's `icons/icon.png` (a 1024 px export of `icons/icon.svg`) is the single source.
This writes `assets/icons/`, which the installers bake in: the PNG sizes for Linux, `icon.ico`
for the Windows executable, its shortcuts and the setup, and `icon.icns` for the macOS bundle.
A pack may put a simpler `icon-small.png`, also 1024 px, beside it: sizes up to 32 px are then made
from that one, because the full drawing's lines blur there.
The macOS icon comes from `icon-macos.png` when the pack has one, drawn on a tile in Apple's grid
(824 of 1024 px). Without it the icon itself is shrunk to that grid, so it sits at the size of other
Dock icons; the other platforms draw the icon edge to edge.

Run it with `mise run icons` after changing the organization pack's icon, and commit the result.
`--source` and `--output` make the same set for another pack's icon, as `mise run package
--organization` does.
"""

from __future__ import annotations

import argparse
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "assets" / "organization" / "icons" / "icon.png"
OUTPUT = ROOT / "assets" / "icons"

PNGS = {"32x32.png": 32, "128x128.png": 128, "128x128@2x.png": 256, "icon.png": 1024}
ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
# The largest size made from the small drawing.
SMALL_LIMIT = 32
# Apple's app icon grid: the artwork fills 824 of the 1024 px canvas.
MACOS_CONTENT = 824 / 1024


def scaled(image: Image.Image, size: int) -> Image.Image:
    return image.resize((size, size), Image.Resampling.LANCZOS)


def padded(image: Image.Image, fraction: float) -> Image.Image:
    canvas = Image.new("RGBA", image.size, (0, 0, 0, 0))
    inner = scaled(image, round(image.width * fraction))
    offset = (image.width - inner.width) // 2
    canvas.paste(inner, (offset, offset), inner)
    return canvas


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--source", type=Path, default=SOURCE, help="The 1024 px PNG master")
    parser.add_argument("--output", type=Path, default=OUTPUT, help="The folder to write the icons to")
    args = parser.parse_args()
    write(args.source.resolve(), args.output.resolve())


def master(path: Path) -> Image.Image:
    image = Image.open(path).convert("RGBA")
    if image.size != (1024, 1024):
        raise SystemExit(f"{path} must be 1024x1024, not {image.width}x{image.height}")
    return image


def write(path: Path, output: Path) -> None:
    source = master(path)
    small_path = path.with_name("icon-small.png")
    small = master(small_path) if small_path.is_file() else source

    def sized(size: int) -> Image.Image:
        return scaled(small if size <= SMALL_LIMIT else source, size)

    output.mkdir(parents=True, exist_ok=True)
    for name, size in PNGS.items():
        sized(size).save(output / name)
    # Each ICO size is resampled from its drawing rather than from the next larger size.
    sized(ICO_SIZES[-1]).save(
        output / "icon.ico",
        sizes=[(size, size) for size in ICO_SIZES],
        append_images=[sized(size) for size in ICO_SIZES[:-1]],
    )
    macos_path = path.with_name("icon-macos.png")
    if macos_path.is_file():
        master(macos_path).save(output / "icon.icns")
    else:
        # The bundle's one size under the limit is 32 px, the 16 pt icon on a Retina display.
        padded(source, MACOS_CONTENT).save(output / "icon.icns", append_images=[scaled(padded(small, MACOS_CONTENT), 32)])
    for written in sorted(output.iterdir()):
        print(f"wrote {written}")


if __name__ == "__main__":
    main()
