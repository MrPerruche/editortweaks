"""Makes a game-style icon (white, black outline) of a white shape on a transparent background.

    python make_icon.py <source.png> <out.png> <size>

As the game's icons (64 x 64): a 2 px outline, 2 px of margin, the shape filling the rest.
"""
import math
import sys
from PIL import Image, ImageChops

SUPER = 16  # supersampling

def icon(source, size):
    unit = size * SUPER // 64  # one pixel of a 64 px icon
    big = size * SUPER
    shape = Image.open(source).convert("RGBA").getchannel("A")
    shape = shape.crop(shape.point(lambda a: 255 * (a > 127)).getbbox())
    room = 56 * unit
    scale = room / max(shape.size)
    shape = shape.resize([round(side * scale) for side in shape.size], Image.LANCZOS)
    white = Image.new("L", (big, big))
    white.paste(shape, [(big - side) // 2 for side in shape.size])
    both = white
    for step in range(96):
        angle = step * math.tau / 96
        moved = Image.new("L", (big, big))
        moved.paste(white, (round(2 * unit * math.cos(angle)), round(2 * unit * math.sin(angle))))
        both = ImageChops.lighter(both, moved)
    white, both = (layer.resize((size, size), Image.BOX) for layer in (white, both))
    out = Image.new("RGBA", (size, size))
    for y in range(size):
        for x in range(size):
            w, a = white.getpixel((x, y)), both.getpixel((x, y))
            gray = min(255, round(255 * w / a)) if a else 0
            out.putpixel((x, y), (gray, gray, gray, a))
    return out

if __name__ == "__main__":
    icon(sys.argv[1], int(sys.argv[3])).save(sys.argv[2], optimize=True)
