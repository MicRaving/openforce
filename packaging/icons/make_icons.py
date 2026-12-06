# SPDX-License-Identifier: GPL-3.0-or-later
"""The Linux and macOS package icons: OpenForce's own icon (`assets/icon/make_icon.py`, the art
every Windows exe embeds) at the sizes the packages need. Run with Pillow installed:

    python packaging/icons/make_icons.py

It writes `openforce-256.png` and `openforce-512.png` (the Flatpak's hicolor icons) and
`openforce-1024.png` (the source of the macOS `.icns`, `packaging/macos/make-app.sh`).
"""

import sys
from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE.parents[1] / "assets" / "icon"))

from make_icon import draw_icon  # noqa: E402


def main():
    img = draw_icon()
    for size in (256, 512, 1024):
        img.resize((size, size), Image.LANCZOS).save(HERE / f"openforce-{size}.png", optimize=True)


if __name__ == "__main__":
    main()
