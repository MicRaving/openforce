# SPDX-License-Identifier: GPL-3.0-or-later
"""Draw the OpenForce icon: a blue heraldic shield with a gold rim and a white-gold flame.

OpenForce's own art (the original game's icon is game data and is never committed). Run from
this folder with Pillow installed:

    python make_icon.py

It writes `openforce.ico` (16, 20, 24, 32, 40, 48, 64, 128 and 256 px) and `openforce-64.png`
(the setup window's icon). Every exe embeds the `.ico` through `embed_icon.rs` (its `build.rs`).
"""

import math
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

SIZE = 1024  # drawn large, then reduced with a good filter


def shield(scale=1.0, inset=0.0):
    """The shield outline: flat top with rounded corners, sides curving to a point."""
    s = SIZE
    left, right = s * (0.14 + inset), s * (0.86 - inset)
    top, bottom = s * (0.10 + inset), s * (0.93 - inset * 1.3)
    mid = s / 2
    points = []
    # The top edge, a slight arch.
    for i in range(41):
        t = i / 40
        x = left + (right - left) * t
        y = top + s * 0.025 * math.sin(math.pi * t) * -1 + s * 0.02
        points.append((x, y))
    # The right side: straight, then curving to the point.
    shoulder = top + (bottom - top) * 0.42
    for i in range(1, 41):
        t = i / 40
        if t < 0.25:
            points.append((right, top + s * 0.02 + (shoulder - top) * (t / 0.25)))
        else:
            u = (t - 0.25) / 0.75
            x = right + (mid - right) * (1 - math.cos(u * math.pi / 2)) ** 1.0
            y = shoulder + (bottom - shoulder) * math.sin(u * math.pi / 2)
            points.append((x, y))
    # Mirror for the left side.
    right_side = points[41:]
    for x, y in reversed(right_side):
        points.append((2 * mid - x, y))
    return points


def flame(draw, cx, base, height, width, color):
    """A teardrop flame: a round belly, a pointed tip that sways to one side."""
    steps = 160

    def half_width(t):
        # 0 at the bottom, widest a third of the way up, 0 at the tip.
        belly = math.sin(math.pi * min(t / 0.36, 1.0) / 2) if t < 0.36 else 1.0
        return width * belly * (1 - t) ** 1.15

    def sway(t):
        return width * 0.42 * math.sin(t * math.pi * 1.1) * t

    left, right = [], []
    for i in range(steps + 1):
        t = i / steps
        y = base - height * t
        w = half_width(t)
        c = cx + sway(t)
        left.append((c - w, y))
        right.append((c + w, y))
    # A rounded bottom.
    bottom = [
        (cx + width * math.cos(a), base + width * 0.55 * math.sin(a))
        for a in [math.pi * k / 40 for k in range(41)]
    ]
    draw.polygon(right + list(reversed(left)) + list(reversed(bottom))[1:-1], fill=color)


def draw_icon():
    """The icon at SIZE pixels (also used by `packaging/icons/make_icons.py`)."""
    img = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)

    # The drop shadow.
    shadow = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).polygon(
        [(x + 10, y + 18) for x, y in shield()], fill=(0, 0, 0, 150)
    )
    img = Image.alpha_composite(img, shadow.filter(ImageFilter.GaussianBlur(14)))
    d = ImageDraw.Draw(img)

    # The gold rim, then the blue field with a vertical gradient.
    d.polygon(shield(), fill=(214, 168, 64, 255))
    d.polygon(shield(inset=0.012), fill=(150, 104, 30, 255))
    field = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    grad = Image.new("RGBA", (SIZE, SIZE))
    gd = ImageDraw.Draw(grad)
    for y in range(SIZE):
        t = y / SIZE
        gd.line(
            [(0, y), (SIZE, y)],
            fill=(int(30 + 30 * (1 - t)), int(58 + 50 * (1 - t)), int(120 + 80 * (1 - t)), 255),
        )
    mask = Image.new("L", (SIZE, SIZE), 0)
    ImageDraw.Draw(mask).polygon(shield(inset=0.045), fill=255)
    field.paste(grad, (0, 0), mask)
    img = Image.alpha_composite(img, field)
    d = ImageDraw.Draw(img)

    # The flame: an orange glow, a gold body, a white core.
    glow = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    flame(ImageDraw.Draw(glow), SIZE / 2, SIZE * 0.70, SIZE * 0.50, SIZE * 0.17, (255, 150, 40, 200))
    img = Image.alpha_composite(img, glow.filter(ImageFilter.GaussianBlur(26)))
    d = ImageDraw.Draw(img)
    flame(d, SIZE / 2, SIZE * 0.70, SIZE * 0.48, SIZE * 0.16, (247, 176, 52, 255))
    flame(d, SIZE / 2, SIZE * 0.71, SIZE * 0.33, SIZE * 0.10, (255, 226, 120, 255))
    flame(d, SIZE / 2, SIZE * 0.72, SIZE * 0.18, SIZE * 0.05, (255, 252, 230, 255))

    return img


def main():
    img = draw_icon()
    here = Path(__file__).resolve().parent
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    frames = [img.resize((n, n), Image.LANCZOS) for n in sizes]
    frames[-1].save(here / "openforce.ico", sizes=[(n, n) for n in sizes], append_images=frames[:-1])
    img.resize((64, 64), Image.LANCZOS).save(here / "openforce-64.png")


if __name__ == "__main__":
    main()
