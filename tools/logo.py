# /// script
# requires-python = ">=3.12"
# dependencies = ["pillow==12.3.0", "resvg-py==0.6.0"]
# ///
"""Make Every Logo File From branding/logo.svg

The source holds two layers: `base` is the simplified logo, and `detail` on top of it completes the detailed one. Ink is
drawn in #161616, cuts in #EFECDF and the optional accent in #8F4128, all as filled shapes rather than strokes. The output is
every combination of drawing, frame, color and edge, plus the app icon.
"""

# === Imports === #

# Standard Library Imports
import io
from itertools import product
from pathlib import Path
from xml.etree import ElementTree

# Third Party Imports
import resvg_py
from PIL import Image

# === Constants === #

FOLDER = Path(__file__).resolve().parent.parent / "branding"
INK, PAPER, ACCENT = "#161616", "#EFECDF", "#8F4128"
# Ink, The Ground Behind It And The Accent
COLORS = {"light": (INK, PAPER, ACCENT), "dark": ("#DDD9C8", "#1A1A1A", "#C9714F")}
# How Much Of The 512 Canvas The Mark Fills
FRAMES = {"free": 484, "tile": 288, "circle": 330}
EDGE = 7
ICON_SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)

# === Public Functions === #


def draw(drawing: str, frame: str, color: str, edge: float) -> str:
    """One Logo As SVG, With An Edge That Many Units Wide"""
    ink, ground, accent = COLORS[color]
    source = ElementTree.parse(FOLDER / "logo.svg").getroot()
    wanted = ("base", "detail") if drawing == "detailed" else ("base",)
    layers = [layer for layer in source if layer.get("id") in wanted]
    left, top, width, height = map(float, source.attrib["viewBox"].split())
    scale = FRAMES[frame] / max(width, height)
    place = f"translate({256 - (left + width / 2) * scale:.2f} {256 - (top + height / 2) * scale:.2f}) scale({scale:.4f})"

    back = ""
    if frame == "tile":
        back = f'<rect x="50" y="50" width="412" height="412" rx="92" fill="{ink}"/>' if edge else ""
        back += (
            f'<rect x="{50 + edge}" y="{50 + edge}" width="{412 - 2 * edge}" height="{412 - 2 * edge}" rx="{92 - edge}" fill="{ground}"/>'
        )
    elif frame == "circle":
        back = f'<circle cx="256" cy="256" r="256" fill="{ink}"/>' if edge else ""
        back += f'<circle cx="256" cy="256" r="{256 - edge}" fill="{ground}"/>'
    elif edge:
        outline = "".join(markup(layer, cuts=False) for layer in layers).replace(INK, ground).replace(ACCENT, ground)
        back = f'<g transform="{place}" stroke="{ground}" stroke-width="{2 * edge / scale:.2f}" stroke-linejoin="round">{outline}</g>'

    # One Mask Per Color: White Shows And Black Hides, So A Cut Is Transparent On Any Ground
    shapes = "".join(map(markup, layers))
    paint = ""
    for name, token, fill in (("ink", INK, ink), ("accent", ACCENT, accent)):
        if token in shapes:
            mask = shapes.replace(token, "#FFF")
            for other in (INK, PAPER, ACCENT):
                mask = mask.replace(other, "#000")
            paint += f'<mask id="{name}"><g transform="{place}">{mask}</g></mask>\n'
            paint += f'<rect width="512" height="512" fill="{fill}" mask="url(#{name})"/>\n'
    return f'<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 512 512">\n{back}\n{paint}</svg>\n'


def markup(layer: ElementTree.Element, cuts: bool = True) -> str:
    """A Layer's Shapes, Optionally Without The Cuts"""
    fill = layer.get("fill")
    shapes = "".join(ElementTree.tostring(shape, encoding="unicode").strip() for shape in layer if cuts or shape.get("fill", fill) != PAPER)
    return f'<g fill="{fill}" transform="{layer.get("transform", "")}">{shapes}</g>'


def raster(svg: str, size: int) -> Image.Image:
    return Image.open(io.BytesIO(bytes(resvg_py.svg_to_bytes(svg_string=svg, width=size, height=size))))


def icon(size: int) -> Image.Image:
    """The Dark Tile Without Its Margins, With An Edge Of At Least One Pixel"""
    svg = draw("simplified", "tile", "dark", max(EDGE, 412 / size))
    return raster(svg.replace('viewBox="0 0 512 512"', 'viewBox="50 50 412 412"'), size)


# === Entrypoint === #


def main() -> None:
    ElementTree.register_namespace("", "http://www.w3.org/2000/svg")
    for drawing, frame, color, edge in product(("detailed", "simplified"), FRAMES, COLORS, ("edge", "plain")):
        path = FOLDER / f"{drawing}-{frame}-{color}-{edge}"
        svg = draw(drawing, frame, color, EDGE if edge == "edge" else 0)
        path.with_suffix(".svg").write_text(svg, encoding="utf-8", newline="\n")
        raster(svg, 1024).save(path.with_suffix(".png"), optimize=True)
    icons = [icon(size) for size in ICON_SIZES]
    icons[-1].save(FOLDER / "icon.ico", sizes=[(size, size) for size in ICON_SIZES], append_images=icons[:-1])


if __name__ == "__main__":
    main()
