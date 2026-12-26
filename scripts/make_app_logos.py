"""Stippla app logos: two letters in Unbounded Bold on a light-blue stippled tile.

Usage: make_app_logos.py <Unbounded[wght].ttf> <output folder>
Writes <app>-1024.png, <app>.ico and tiles/<mark>.png (192 px) for every app.
"""
import random
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

APPS = {"folio": "Fo", "retouch": "Rt", "trace": "Tr", "vertex": "Vx", "spread": "Sp", "cad": "Ca", "matter": "Ma"}
S = 1024
TOP, BOTTOM, EDGE = (0xEA, 0xF4, 0xFF), (0xCF, 0xE6, 0xFF), (0xA9, 0xCD, 0xF6)
DOT_LIGHT, DOT_DARK, LETTER = (0xA3, 0xCB, 0xFA), (0x4C, 0x8D, 0xEB), (0x1F, 0x5F, 0xCC)
SMALL_EDGE = (0x7F, 0xB2, 0xEE)


def mix(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def font(path, size):
    f = ImageFont.truetype(str(path), size)
    f.set_variation_by_axes([700])
    return f


def width_at(path, size):
    # "Vx" sets the letter size for every tile, so a new, wider mark leaves the others unchanged
    box = font(path, size).getbbox("Vx")
    return box[2] - box[0]


def fitted(path, size, mark, limit):
    """The shared size, or less for a mark wider than the limit (px on the 1024 canvas)."""
    f = font(path, size)
    while (box := f.getbbox(mark))[2] - box[0] > limit:
        size -= 1
        f = font(path, size)
    return f


def place(f, mark):
    box, cap = f.getbbox(mark), f.getbbox("F")
    lift = 0.05 * f.size if "p" in mark else 0
    return (S - box[0] - box[2]) / 2, (S - cap[1] - cap[3]) / 2 - lift


def background():
    strip = Image.new("RGB", (1, S))
    for y in range(S):
        strip.putpixel((0, y), mix(TOP, BOTTOM, y / S))
    return strip.resize((S, S))


def rounded(image, margin, corner):
    mask = Image.new("L", (S * 2, S * 2), 0)
    box = [v * 2 for v in (margin, margin, S - margin, S - margin)]
    ImageDraw.Draw(mask).rounded_rectangle(box, corner * 2, fill=255)
    image = image.convert("RGBA")
    image.putalpha(mask.resize((S, S), Image.LANCZOS))
    return image


def large(mark, f):
    rnd, back = random.Random(mark), background()
    tile, dots, tries = back.copy(), [], 0
    draw = ImageDraw.Draw(tile)
    while len(dots) < 230 and tries < 60000:
        tries += 1
        x, y = rnd.uniform(60, 964), rnd.uniform(60, 964)
        t = (x + y) / 2 / S
        if rnd.random() > t**3 * 1.6:
            continue
        q = rnd.uniform(5, 13)
        if any((x - a) ** 2 + (y - b) ** 2 < (q + c + 5) ** 2 for a, b, c in dots):
            continue
        dots.append((x, y, q))
        draw.ellipse((x - q, y - q, x + q, y + q), fill=mix(DOT_LIGHT, DOT_DARK, max(0, t * 1.6 - 0.6)))
    # a thin gap around the letters keeps the dots from touching them
    halo = Image.new("L", (S, S), 0)
    ImageDraw.Draw(halo).text(place(f, mark), mark, font=f, fill=255, stroke_width=20)
    tile.paste(back, (0, 0), halo)
    draw.text(place(f, mark), mark, font=f, fill=LETTER)
    draw.rounded_rectangle((40, 40, 984, 984), 190, outline=EDGE, width=10)
    return rounded(tile, 40, 190)


def small(mark, f):
    """16-32 px: no dots, larger letters."""
    tile = background()
    draw = ImageDraw.Draw(tile)
    draw.rounded_rectangle((0, 0, 1023, 1023), 210, outline=SMALL_EDGE, width=36)
    draw.text(place(f, mark), mark, font=f, fill=LETTER)
    return rounded(tile, 0, 210)


def main(path, out):
    (out / "tiles").mkdir(parents=True, exist_ok=True)
    unit = width_at(path, 1000) / 1000
    for app, mark in APPS.items():
        big, little = large(mark, fitted(path, int(680 / unit), mark, 760)), small(mark, fitted(path, int(840 / unit), mark, 900))
        big.save(out / f"{app}-1024.png")
        big.resize((192, 192), Image.LANCZOS).save(out / "tiles" / f"{mark.lower()}.png")
        images = [
            (little if n <= 32 else big).resize((n, n), Image.LANCZOS)
            for n in (16, 20, 24, 32, 40, 48, 64, 128, 256)
        ]
        images[-1].save(out / f"{app}.ico", sizes=[i.size for i in images], append_images=images[:-1])


main(Path(sys.argv[1]), Path(sys.argv[2]))
