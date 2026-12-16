"""Draws the Tapedeck cassette icons with the standard library only.

Outputs:
  src-tauri/icons/tray.png    44x44 black-on-transparent template for the menu bar
  src-tauri/icons/source.png  1024x1024 app icon (cream cassette on orange);
                              feed it to `tauri icon` for the bundle set

Run from the repo root: python3 scripts/make_icons.py
"""

import math
import struct
import zlib
from pathlib import Path

ICONS = Path(__file__).resolve().parent.parent / "src-tauri" / "icons"


def write_png(path: Path, size: int, pixels: list[tuple[int, int, int, int]]) -> None:
    raw = bytearray()
    for y in range(size):
        raw.append(0)
        for x in range(size):
            raw.extend(pixels[y * size + x])

    def chunk(tag: bytes, data: bytes) -> bytes:
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data))
        )

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(bytes(raw), 9))
    png += chunk(b"IEND", b"")
    path.write_bytes(png)


def rounded_rect(
    px: float, py: float, cx: float, cy: float, hw: float, hh: float, r: float
) -> float:
    """Signed distance to a rounded rectangle (negative inside)."""
    qx = abs(px - cx) - hw + r
    qy = abs(py - cy) - hh + r
    outside = math.hypot(max(qx, 0.0), max(qy, 0.0))
    return outside + min(max(qx, qy), 0.0) - r


def circle(px: float, py: float, cx: float, cy: float, r: float) -> float:
    return math.hypot(px - cx, py - cy) - r


def coverage(d: float, aa: float) -> float:
    return min(max(0.5 - d / aa, 0.0), 1.0)


def hexrgb(h: str) -> tuple[int, int, int]:
    return tuple(int(h[i : i + 2], 16) for i in (1, 3, 5))


ORANGE_TOP, ORANGE_BOTTOM = hexrgb("#f2893a"), hexrgb("#c9531a")
SHADOW = hexrgb("#9c3f12")
BROWN = hexrgb("#6b2e12")
CREAM = hexrgb("#f6ead2")
CREAM_DARK = hexrgb("#e6d5b3")
LABEL = hexrgb("#fff7e6")
ORANGE = hexrgb("#e86a1f")
AMBER = hexrgb("#f2a03d")
WINDOW = hexrgb("#3a2a20")
TAPE = hexrgb("#5a3a26")

# Cassette geometry in the 1024 canvas.
CX, CY, HW, HH = 512.0, 520.0, 340.0, 222.0
REELS = ((420.0, 500.0), (604.0, 500.0))


def rect(px, py, cx, cy, hw, hh, r=0.0):
    return rounded_rect(px, py, cx, cy, hw, hh, r)


def cassette_layers(px: float, py: float) -> list[tuple[float, tuple[int, int, int]]]:
    """(signed distance, colour) for each layer, bottom to top."""
    body = rect(px, py, CX, CY, HW, HH, 46)
    window = rect(px, py, 512, 500, 168, 58, 30)
    layers = [
        (body - 14, BROWN),  # outline: the cream body is drawn over it
        (body, CREAM),
        (rect(px, py, 512, 462, 286, 160, 22), LABEL),
    ]
    for y, colour in ((378, BROWN), (398, ORANGE), (418, AMBER)):
        layers.append((max(rect(px, py, 512, y, 286, 10), body), colour))
    layers.append((window - 10, BROWN))
    layers.append((window, WINDOW))
    layers.append((max(circle(px, py, *REELS[0], 92), window), TAPE))
    layers.append((max(circle(px, py, *REELS[1], 66), window), TAPE))
    for rx, ry in REELS:
        layers.append((circle(px, py, rx, ry, 40), BROWN))
        layers.append((circle(px, py, rx, ry, 32), CREAM))
        layers.append((circle(px, py, rx, ry, 14), WINDOW))
    bridge = max(rect(px, py, 512, 700, 200, 60, 16), body)
    layers.append((bridge - 10, BROWN))
    layers.append((bridge, CREAM_DARK))
    for hx in (440, 584):
        layers.append((circle(px, py, hx, 708, 14), BROWN))
    for sx in (CX - HW + 36, CX + HW - 36):
        for sy in (CY - HH + 36, CY + HH - 36):
            layers.append((circle(px, py, sx, sy, 13), BROWN))
            layers.append((circle(px, py, sx, sy, 7), CREAM_DARK))
    return layers


def blend(base, colour, a):
    return tuple(base[i] * (1 - a) + colour[i] * a for i in range(3))


def cassette(px: float, py: float, s: float, stroke: float) -> float:
    """Coverage of a cassette outline in a unit box scaled by s (0..1 coords * s)."""
    body = rounded_rect(px, py, 0.5 * s, 0.5 * s, 0.46 * s, 0.32 * s, 0.07 * s)
    ring = abs(body) - stroke / 2
    window = (
        abs(rounded_rect(px, py, 0.5 * s, 0.44 * s, 0.27 * s, 0.11 * s, 0.05 * s))
        - stroke / 2
    )
    reel_l = circle(px, py, 0.36 * s, 0.44 * s, 0.055 * s)
    reel_r = circle(px, py, 0.64 * s, 0.44 * s, 0.055 * s)
    base = (
        abs(rounded_rect(px, py, 0.5 * s, 0.75 * s, 0.24 * s, 0.07 * s, 0.03 * s))
        - stroke / 2
    )
    base = max(base, body)
    return min(ring, window, reel_l, reel_r, base)


def tray() -> None:
    size = 44
    pixels = []
    for y in range(size):
        for x in range(size):
            d = cassette(x + 0.5, y + 0.5, size, 3.2)
            a = round(coverage(d, 1.2) * 255)
            pixels.append((0, 0, 0, a))
    write_png(ICONS / "tray.png", size, pixels)


def app_icon() -> None:
    """Retro cream cassette on an orange plate, macOS icon proportions."""
    size = 1024
    pixels = []
    for y in range(size):
        t = y / (size - 1)
        bg = tuple(ORANGE_TOP[i] * (1 - t) + ORANGE_BOTTOM[i] * t for i in range(3))
        for x in range(size):
            px, py = x + 0.5, y + 0.5
            plate = coverage(rect(px, py, 512, 512, 412, 412, 185), 1.5)
            colour = bg
            if plate > 0:
                # Thin 70s sunset stripes across the lower third of the plate.
                for i, sy in enumerate((800, 836, 872)):
                    a = coverage(abs(py - sy) - (12 - i * 3), 1.5) * 0.35
                    colour = blend(colour, ORANGE_BOTTOM, a)
                shadow = rect(px, py, CX + 14, CY + 22, HW, HH, 46)
                colour = blend(colour, SHADOW, coverage(shadow, 24) * 0.55)
                if abs(px - CX) < HW + 20 and abs(py - CY) < HH + 20:
                    for d, c in cassette_layers(px, py):
                        a = coverage(d, 1.5)
                        if a > 0:
                            colour = blend(colour, c, a)
            r, g, b = (round(v) for v in colour)
            pixels.append((r, g, b, round(plate * 255)))
    write_png(ICONS / "source.png", size, pixels)


if __name__ == "__main__":
    ICONS.mkdir(parents=True, exist_ok=True)
    tray()
    app_icon()
    print(f"wrote {ICONS / 'tray.png'} and {ICONS / 'source.png'}")
