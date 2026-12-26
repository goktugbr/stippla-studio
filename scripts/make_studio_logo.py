"""Stippla Studio logo: a stippled ball on a blue tile. Usage: make_studio_logo.py <output folder>"""
import math
import sys
from pathlib import Path

from PIL import Image, ImageDraw

S, K = 1024, 2


def ball(count, radius, low, high, margin, corner):
    top, bottom = (0x3B, 0x86, 0xF2), (0x1A, 0x56, 0xC2)
    size = S * K
    strip = Image.new("RGB", (1, size))
    for y in range(size):
        strip.putpixel((0, y), tuple(round(a + (b - a) * y / size) for a, b in zip(top, bottom)))
    tile = strip.resize((size, size))
    draw = ImageDraw.Draw(tile)
    for i in range(count):
        r, a = math.sqrt((i + 0.5) / count), i * 2.399963
        x, y = r * math.cos(a), r * math.sin(a)
        light = max(0, -0.45 * x - 0.55 * y + 0.7 * math.sqrt(max(0, 1 - r * r)))
        q = low + high * light ** 1.22
        cx, cy = S / 2 + x * radius, S / 2 + y * radius
        draw.ellipse([v * K for v in (cx - q, cy - q, cx + q, cy + q)], fill="white")
    mask = Image.new("L", (size, size), 0)
    draw = ImageDraw.Draw(mask)
    draw.rounded_rectangle([v * K for v in (margin, margin, S - margin, S - margin)], corner * K, fill=255)
    tile = tile.convert("RGBA")
    tile.putalpha(mask)
    return tile.resize((S, S), Image.LANCZOS)


def main(out):
    large = ball(330, 300, 2.6, 12.5, 40, 190)
    medium = ball(130, 350, 8, 24, 0, 210)
    small = ball(46, 350, 14, 42, 0, 210)
    images = [
        (small if n <= 32 else medium if n <= 64 else large).resize((n, n), Image.LANCZOS)
        for n in (16, 20, 24, 32, 40, 48, 64, 128, 256)
    ]
    out.mkdir(parents=True, exist_ok=True)
    large.save(out / "studio-1024.png")
    images[-1].save(out / "studio.ico", sizes=[i.size for i in images], append_images=images[:-1])
    images[3].save(out / "32x32.png")
    images[7].save(out / "128x128.png")
    large.resize((192, 192), Image.LANCZOS).save(out / "st.png")


main(Path(sys.argv[1]))
