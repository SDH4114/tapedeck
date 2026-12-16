"""Draws the Tapedeck cassette icons with the standard library only.

Outputs:
  src-tauri/icons/tray.png    44x44 black-on-transparent template for the menu bar
  src-tauri/icons/source.png  1024x1024 app icon; feed it to `tauri icon` for the bundle set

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
    size = 1024
    top, bottom = (255, 158, 112), (122, 84, 196)  # peach sunset to violet
    cream = (255, 244, 228)
    pixels = []
    for y in range(size):
        t = y / (size - 1)
        bg = tuple(round(top[i] * (1 - t) + bottom[i] * t) for i in range(3))
        for x in range(size):
            px, py = x + 0.5, y + 0.5
            plate = coverage(rounded_rect(px, py, 512, 512, 412, 412, 92), 1.5)
            inner = (px - 512) / 0.72 + 512, (py - 512) / 0.72 + 512
            mark = coverage(cassette(inner[0], inner[1], size, 44) * 0.72, 1.5)
            r, g, b = (round(bg[i] * (1 - mark) + cream[i] * mark) for i in range(3))
            pixels.append((r, g, b, round(plate * 255)))
    write_png(ICONS / "source.png", size, pixels)


if __name__ == "__main__":
    ICONS.mkdir(parents=True, exist_ok=True)
    tray()
    app_icon()
    print(f"wrote {ICONS / 'tray.png'} and {ICONS / 'source.png'}")
