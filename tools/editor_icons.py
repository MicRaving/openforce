#!/usr/bin/env python3
"""Build the editor's embedded Lucide + SpellForce icon subset.

The Lucide input is the official 1.77.0 font release (SHA-256 pinned in icons.json). Only the
51 names listed there are retained. The 15 original SVG paths are added at private-use
codepoints. The generated TTF is committed and embedded with include_bytes!; no font dependency
is added to the Rust build.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import re
import urllib.request
import zipfile
from pathlib import Path

from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables._c_m_a_p import CmapSubtable
from fontTools.svgLib.path import parse_path

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "apps" / "editor" / "assets" / "fonts"
MANIFEST = ASSETS / "icons.json"
OUTPUT_FONT = ASSETS / "openforce-icons.ttf"
OUTPUT_CODE = ROOT / "apps" / "editor" / "src" / "ui" / "icon_codes.rs"
UNITS_PER_EM = 1000
GRID = 24.0
SCALE = UNITS_PER_EM / GRID


def release_font(meta: dict) -> tuple[bytes, dict[str, int]]:
    with urllib.request.urlopen(meta["release"], timeout=120) as answer:
        archive = answer.read()
    digest = hashlib.sha256(archive).hexdigest()
    if digest != meta["sha256"]:
        raise SystemExit(f"release SHA-256 mismatch: {digest}")
    with zipfile.ZipFile(io.BytesIO(archive)) as zipped:
        font = zipped.read(meta["font_in_zip"])
        codepoints = json.loads(zipped.read("lucide-font/codepoints.json"))
    return font, codepoints


def add_original(font: TTFont, name: str, svg: Path, codepoint: int) -> None:
    text = svg.read_text(encoding="utf-8")
    paths = re.findall(r"<path\b[^>]*\bd=[\"']([^\"']+)[\"']", text)
    if not paths:
        raise SystemExit(f"{svg}: no path")
    glyph_set = font.getGlyphSet()
    glyph_name = f"of-{name.lower()}"
    pen = TTGlyphPen(glyph_set)
    # SVG y grows downwards, font y upwards.
    transform = (SCALE, 0, 0, -SCALE, 0, UNITS_PER_EM)
    drawing = Cu2QuPen(
        TransformPen(pen, transform), max_err=1.0, reverse_direction=True
    )
    for path in paths:
        parse_path(path, drawing)
    glyph = pen.glyph()
    font["glyf"][glyph_name] = glyph
    font["hmtx"][glyph_name] = (UNITS_PER_EM, 0)
    for table in font["cmap"].tables:
        if table.isUnicode() and table.format in (12, 13):
            table.cmap[codepoint] = glyph_name


def rust_char(codepoint: int) -> str:
    if codepoint <= 0xFFFF:
        return f"'\\u{{{codepoint:x}}}'"
    return f"'\\u{{{codepoint:x}}}'"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--font", type=Path, help="official lucide.ttf instead of downloading it")
    args = parser.parse_args()
    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    lucide = manifest["lucide"]
    original = manifest["spellforce"]

    if args.font:
        source = args.font.read_bytes()
        codepoints = json.loads(args.font.with_name("codepoints.json").read_text(encoding="utf-8"))
    else:
        source, codepoints = release_font(lucide)
    font = TTFont(io.BytesIO(source))
    cmap = font.getBestCmap()
    selected: dict[str, int] = {}
    for variant, name in lucide["icons"].items():
        point = codepoints.get(name)
        if point is None or point not in cmap:
            raise SystemExit(f"Lucide 1.77.0 has no icon {name!r} for Icon::{variant}")
        selected[variant] = point

    custom_points: list[int] = []
    for variant, item in original.items():
        point = int(item["codepoint"])
        if not (0xE000 <= point <= 0xF8FF):
            raise SystemExit(f"Icon::{variant}: codepoint is outside BMP private-use")
        if point in selected.values() or point in custom_points:
            raise SystemExit(f"Icon::{variant}: duplicate codepoint")
        custom_points.append(point)

    options = Options()
    options.layout_features = []
    options.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    options.name_legacy = True
    options.name_languages = ["*"]
    options.notdef_glyph = True
    options.notdef_outline = True
    options.recommended_glyphs = True
    # The release font carries ligature/positioning tables for its web-font aliases. The editor
    # addresses glyphs by private-use codepoint and needs none of them; dropping them also avoids
    # preserving thousands of unused alias rules.
    for tag in ("GSUB", "GPOS", "GDEF", "BASE", "JSTF"):
        if tag in font:
            del font[tag]
    subsetter = Subsetter(options=options)
    subsetter.populate(unicodes=sorted(set(selected.values())))
    subsetter.subset(font)

    # Keep the original copyright/licence metadata, but name the shipped subset honestly.
    family = "OpenForce Icons"
    style = "Regular"
    full = f"{family} {style}"
    for record in font["name"].names:
        if record.nameID == 1:
            record.string = family.encode(record.getEncoding())
        elif record.nameID == 2:
            record.string = style.encode(record.getEncoding())
        elif record.nameID == 4:
            record.string = full.encode(record.getEncoding())
        elif record.nameID == 6:
            record.string = "OpenForceIcons-Regular".encode(record.getEncoding())
        elif record.nameID == 16:
            record.string = family.encode(record.getEncoding())
        elif record.nameID == 17:
            record.string = style.encode(record.getEncoding())

    for variant, item in original.items():
        add_original(font, variant, ASSETS / "spellforce" / item["file"], int(item["codepoint"]))

    # Keep one complete BMP private-use map. All 66 glyphs fit in the BMP, so the broadly
    # supported format-4 map is enough (and avoids asking egui/harfrust for a UCS-4 face).
    full_cmap = {point: cmap[point] for point in selected.values()}
    full_cmap.update({
        int(item["codepoint"]): f"of-{variant.lower()}"
        for variant, item in original.items()
    })
    unicode_map = CmapSubtable.newSubtable(4)
    unicode_map.platformID = 3
    unicode_map.platEncID = 1
    unicode_map.language = 0
    unicode_map.cmap = full_cmap
    font["cmap"].tables = [unicode_map]
    font["OS/2"].xAvgCharWidth = UNITS_PER_EM
    font["post"].formatType = 3.0
    font.recalcTimestamp = False
    font.save(OUTPUT_FONT)

    lines = [
        "// SPDX-License-Identifier: GPL-3.0-or-later",
        "//! Generated by `tools/editor_icons.py`; do not edit.",
        "",
        "use super::Icon;",
        "",
        "pub(super) const fn codepoint(icon: Icon) -> char {",
        "    match icon {",
    ]
    for variant, point in selected.items():
        lines.append(f"        Icon::{variant} => {rust_char(point)},")
    for variant, item in original.items():
        lines.append(f"        Icon::{variant} => {rust_char(int(item['codepoint']))},")
    lines.extend(["    }", "}", "", "pub(super) const ALL: &[char] = &["])
    for point in list(selected.values()) + custom_points:
        lines.append(f"    {rust_char(point)},")
    lines.extend([" ];", ""])
    OUTPUT_CODE.write_text("\n".join(lines), encoding="utf-8", newline="\n")
    print(f"wrote {OUTPUT_FONT} ({OUTPUT_FONT.stat().st_size} bytes, {len(selected) + len(original)} icons)")
    print(f"wrote {OUTPUT_CODE}")


if __name__ == "__main__":
    main()
