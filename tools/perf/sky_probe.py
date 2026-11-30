# SPDX-License-Identifier: GPL-3.0-or-later
"""Sky-region probe for the clouds-r46 review captures.

Reads a capture and reports, for the top band, whether it is sky (a smooth blue/grey gradient,
not water or terrain) and how much of it the deck covers.

usage: python sky_probe.py <png> [band_fraction]
"""
import sys

import numpy as np
from PIL import Image


def main() -> None:
    path = sys.argv[1]
    band = float(sys.argv[2]) if len(sys.argv) > 2 else 0.40
    im = np.asarray(Image.open(path).convert("RGB"), dtype=np.float32) / 255.0
    h, w, _ = im.shape
    top = im[: int(h * band)]
    r, g, b = top[..., 0], top[..., 1], top[..., 2]
    # Sky is blue-dominant (b >= r) or grey; water is dark and green-blue, terrain is green.
    sky_blue = (b >= r - 0.02).mean()
    # The row-to-row change: a sky's gradient is gentle, a horizon or a sea has a hard edge.
    rows = top.mean(axis=(1, 2))
    jumps = np.abs(np.diff(rows))
    print(
        f"{path}: {w}x{h} band {band:.0%} "
        f"mean rgb {top.reshape(-1, 3).mean(axis=0).round(2)} "
        f"blue-dominant {sky_blue:.2f} "
        f"row-jump max {jumps.max():.3f} at row {int(jumps.argmax())} "
        f"std {top.std():.3f}"
    )
    for k in range(0, 10):
        row = int(h * band * k / 10)
        print(f"   row {row:5d} {im[row].mean(axis=0).round(2)}")


if __name__ == "__main__":
    main()
