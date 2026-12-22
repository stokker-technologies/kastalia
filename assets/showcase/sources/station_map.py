# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Draws the showcase's station map, `assets/station-map.png`: made-up terrain, trail and stations.

uv run --with matplotlib==3.10.8 python assets/showcase/sources/station_map.py
"""

# === Imports === #

from __future__ import annotations

from pathlib import Path

import matplotlib

matplotlib.use("Agg")

import matplotlib.pyplot as plt
import numpy as np
from matplotlib import font_manager
from PIL import Image

# === Constants === #

SHOWCASE = Path(__file__).resolve().parents[1]
FONT = SHOWCASE.parent / "fonts" / "roboto.ttf"
OUTPUT = SHOWCASE / "assets" / "station-map.png"

# Height in metres above the plain, as peaks of (x, y, height, width, depth) on a 16 by 10 sheet.
PEAKS = [
    (11.6, 7.0, 1500, 2.5, 1.7),
    (8.4, 6.0, 900, 2.0, 1.6),
    (13.8, 4.4, 800, 2.2, 1.5),
    (5.2, 7.6, 750, 2.2, 1.5),
    (4.0, 3.6, 420, 2.4, 1.4),
]
BANDS = ["#dfe3c4", "#d3dab4", "#cfd0a5", "#d9cda2", "#dcc39a", "#d3b48f", "#c9a68a", "#cdb9a8", "#dcd3cb", "#f1eeea"]
STATIONS = [(2.6, 1.9), (4.6, 3.5), (6.9, 4.9), (11.5, 6.9), (9.3, 5.6), (13.6, 4.6)]
TRAIL = [0, 1, 2, 4, 3, 5]
INK, RUST = "#2b2a27", "#a63d2a"

# === Drawing === #


def terrain() -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    x, y = np.meshgrid(np.linspace(0, 16, 800), np.linspace(0, 10, 500))
    height = 480 + 25 * x
    for px, py, top, wide, deep in PEAKS:
        height += top * np.exp(-(((x - px) / wide) ** 2) - ((y - py) / deep) ** 2)
    random = np.random.default_rng(7)
    for octave in range(1, 5):
        for _ in range(6):
            angle, phase = random.uniform(0, 2 * np.pi, 2)
            wave = np.cos(octave * 0.8 * (x * np.cos(angle) + y * np.sin(angle)) + phase)
            height += 34 / octave * wave
    return x, y, height


def trail() -> tuple[np.ndarray, np.ndarray]:
    """A walkable line through the stations, bent a little between each two."""
    points = np.array([STATIONS[index] for index in TRAIL])
    steps = []
    for number, (start, end) in enumerate(zip(points, points[1:], strict=False)):
        t = np.linspace(0, 1, 60)[:, None]
        across = np.array([start[1] - end[1], end[0] - start[0]])
        bend = 0.13 * np.sin(np.pi * t) * (-1) ** number + 0.03 * np.sin(4 * np.pi * t)
        steps.append(start + (end - start) * t + across * bend)
    line = np.concatenate(steps)
    return line[:, 0], line[:, 1]


def main() -> None:
    font_manager.fontManager.addfont(FONT)
    plt.rcParams["font.family"] = font_manager.FontProperties(fname=FONT).get_name()
    x, y, height = terrain()
    figure = plt.figure(figsize=(16, 10), dpi=100)
    axes = figure.add_axes((0, 0, 1, 1))
    levels = np.linspace(height.min(), height.max(), len(BANDS) + 1)
    axes.contourf(x, y, height, levels=levels, colors=BANDS)
    lines = np.arange(400, 3000, 100)
    axes.contour(x, y, height, levels=lines, colors="#8d7355", linewidths=0.6, alpha=0.65)
    bold = axes.contour(x, y, height, levels=lines[::3], colors="#7a5f42", linewidths=1.4, alpha=0.8)
    axes.clabel(bold, fmt="%d", fontsize=11)
    axes.plot(*trail(), color=RUST, linewidth=3, dashes=(3, 1.6), solid_capstyle="round")
    for number, (px, py) in enumerate(STATIONS, 1):
        axes.scatter([px], [py], s=620, color="#fbf9f3", edgecolors=INK, linewidths=2.2, zorder=3)
        axes.text(px, py - 0.015, str(number), fontsize=17, ha="center", va="center", color=INK, zorder=4)
    axes.text(2.6, 1.28, "Delphi", fontsize=20, ha="center", color=INK)
    axes.text(11.5, 7.55, "Lykeri ridge", fontsize=20, ha="center", color=INK)
    axes.set(xlim=(0, 16), ylim=(0, 10))
    axes.axis("off")
    figure.savefig(OUTPUT, dpi=100)
    with Image.open(OUTPUT) as drawn:
        drawn.convert("RGB").quantize(256, Image.Quantize.FASTOCTREE).save(OUTPUT, optimize=True)


if __name__ == "__main__":
    main()
