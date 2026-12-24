#!/usr/bin/env python3
"""Draws the macOS disk image's window: Meryon's bridge under the two icons, and the arrow between them.

Writes packaging/macos/dmg-background.png and its @2x. Run it again when the layout in packaging/macos/dmg.py
changes, and commit the output. Needs Pillow.
"""

import os
import runpy

from PIL import Image, ImageDraw, ImageFont

root = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
macos = os.path.join(root, "packaging", "macos")
layout = runpy.run_path(os.path.join(macos, "dmg.py"), {"defines": {"app": "Merle.app"}})
(WIDTH, HEIGHT), ICON = layout["SIZE"], layout["icon_size"]
APP, FOLDER = layout["APP"], layout["FOLDER"]

# docs/DESIGN.md: `frame`, `ink` and `cta`, light. Finder draws the names in black on a picture.
FRAME, INK, AEGEAN = (245, 247, 250), (25, 32, 42), (31, 95, 166)
# The left bank to the last arch, in the print's own pixels, so no tower stands behind Applications.
BRIDGE = (0, 330, 1415, 930)
# The print fades out going up: whole below `whole`, and down to `sky` where the icons are.
WHOLE, CLEAR, SKY = 352, 262, 0.10
OVERSAMPLE = 4


def draw(scale):
    size = (WIDTH * scale, HEIGHT * scale)
    canvas = Image.new("RGB", size, FRAME)

    etching = Image.open(os.path.join(root, "crates/app/assets/onboarding/pont-au-change-day.jpg")).convert("RGB")
    etching = etching.crop(BRIDGE)
    height = round(etching.height * size[0] / etching.width)
    etching = etching.resize((size[0], height), Image.LANCZOS)
    top = size[1] - height
    fade = Image.new("L", (1, height))
    for y in range(height):
        at = (y + top) / scale
        seen = min(max((at - CLEAR) / (WHOLE - CLEAR), 0), 1)
        edge = min(y / (40 * scale), 1)
        fade.putpixel((0, y), round(255 * edge * (SKY + (0.85 - SKY) * seen * seen * (3 - 2 * seen))))
    canvas.paste(etching, (0, top), fade.resize((size[0], height)))

    ink = Image.new("L", (size[0] * OVERSAMPLE, size[1] * OVERSAMPLE), 0)
    pen, unit = ImageDraw.Draw(ink), scale * OVERSAMPLE
    left, right, y = APP[0] + ICON / 2 + 34, FOLDER[0] - ICON / 2 - 34, APP[1]
    stroke, head = 4, 13

    def line(*points):
        pen.line([(px * unit, py * unit) for px, py in points], fill=255, width=stroke * unit, joint="curve")
        for px, py in (points[0], points[-1]):
            r = stroke / 2
            pen.ellipse([(px - r) * unit, (py - r) * unit, (px + r) * unit, (py + r) * unit], fill=255)

    line((left, y), (right, y))
    line((right - head, y - head), (right, y), (right - head, y + head))
    canvas.paste(AEGEAN, (0, 0), ink.resize(size, Image.LANCZOS))

    font = ImageFont.truetype(os.path.join(root, "crates/app/assets/fonts/Inter-SemiBold.ttf"), 20 * scale)
    ImageDraw.Draw(canvas).text(
        (size[0] / 2, 52 * scale), "Drag Merle to Applications", font=font, fill=INK, anchor="mm"
    )
    return canvas.quantize(128, dither=Image.Dither.NONE)


for scale, name in ((1, "dmg-background.png"), (2, "dmg-background@2x.png")):
    draw(scale).save(os.path.join(macos, name), optimize=True, dpi=(72 * scale, 72 * scale))
