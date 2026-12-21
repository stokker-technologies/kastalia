# /// script
# requires-python = ">=3.12"
# dependencies = ["pillow>=11"]
# ///
"""Regenerate the operating system's app icons from the organization pack's icon.

The organization pack's `icons/icon.png` (a 1024 px export of `icons/icon.svg`) is the single source.
This writes `assets/icons/`, which the installers bake in: the PNG sizes for Linux, `icon.ico`
for the Windows executable, its shortcuts and the setup, and `icon.icns` for the macOS bundle.
The macOS icon keeps Apple's grid margin (824 of 1024 px), so it sits at the size of other Dock
icons; the other platforms draw the icon edge to edge.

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


def write(path: Path, output: Path) -> None:
    source = Image.open(path).convert("RGBA")
    if source.size != (1024, 1024):
        raise SystemExit(f"{path} must be 1024x1024, not {source.width}x{source.height}")
    output.mkdir(parents=True, exist_ok=True)
    for name, size in PNGS.items():
        scaled(source, size).save(output / name)
    # Each ICO size is resampled from the source rather than from the next larger size.
    largest = scaled(source, ICO_SIZES[-1])
    largest.save(
        output / "icon.ico",
        sizes=[(size, size) for size in ICO_SIZES],
        append_images=[scaled(source, size) for size in ICO_SIZES[:-1]],
    )
    padded(source, MACOS_CONTENT).save(output / "icon.icns")
    for written in sorted(output.iterdir()):
        print(f"wrote {written}")


if __name__ == "__main__":
    main()
