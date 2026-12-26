"""Tray icon: the stippled ball alone, transparent background. Usage: make_tray_icon.py <output folder>"""
import math
import sys
from pathlib import Path

from PIL import Image, ImageDraw

S = 1024
# largest size: dot count, smallest radius, extra radius on the lit side
STEPS = [(20, 21, 36, 34), (32, 40, 24, 28), (256, 90, 14, 22)]


def ball(count, low, high, colour):
    alpha = Image.new("L", (S, S), 0)
    draw = ImageDraw.Draw(alpha)
    radius = S / 2 - low - high * 0.55
    for i in range(count):
        r, a = math.sqrt((i + 0.5) / count), i * 2.399963
        x, y = r * math.cos(a), r * math.sin(a)
        light = max(0, -0.45 * x - 0.55 * y + 0.7 * math.sqrt(max(0, 1 - r * r)))
        q = low + high * light ** 1.22
        cx, cy = S / 2 + x * radius, S / 2 + y * radius
        draw.ellipse((cx - q, cy - q, cx + q, cy + q), fill=255)
    image = Image.new("RGBA", (S, S), colour)
    image.putalpha(alpha)
    return image


def main(out):
    out.mkdir(parents=True, exist_ok=True)
    for name, colour in (("tray-white", "#ffffff"), ("tray-dark", "#1d1d1f")):
        images = []
        for n in (16, 20, 24, 28, 32, 40, 48, 64):
            step = next(s for s in STEPS if n <= s[0])
            images.append(ball(*step[1:], colour).resize((n, n), Image.LANCZOS))
        images[-1].save(out / f"{name}.ico", sizes=[i.size for i in images], append_images=images[:-1])


main(Path(sys.argv[1]))
