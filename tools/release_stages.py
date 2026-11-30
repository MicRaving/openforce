#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Write the release's `stages.json`: the setup stages the release marks as changed.

`SETUP-01-18-5` (ours): the setup page lists the setup stages a release changed and
downloads none of them by itself. The GitHub release document has no field for that list, so the
release job publishes it as one more asset, `stages.json`, and the updater reads that asset
(`apps/openforce-setup/src/update.rs::stages_from_json`). This script is its only writer.

    python3 tools/release_stages.py dist

Input:  packaging/windows/stages.json, maintained with the release (the list is empty when no
        stage changed). An entry is `{"name": "textures_hd", "file": "..."}`; `file` names an
        asset of this release that carries the stage pack, and `size` is filled from that file.
        An entry with only a `name` is a stage the player re-runs in Setup (the setup page says
        "press Install to convert it").
Output: dist/stages.json - `{"stages": [{"name", "size", "file"}]}`. The updater resolves `file`
        to the asset's download URL, so this file never hard-codes a URL.

A `file` the release does not attach is an error: a release must not point at a pack it forgot.
"""
import json
import pathlib
import sys
from typing import NoReturn

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = ROOT / "packaging" / "windows" / "stages.json"


def fail(message: str) -> NoReturn:
    print(f"release_stages: {message}", file=sys.stderr)
    raise SystemExit(1)


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        fail("usage: release_stages.py <dist folder>")
    dist = pathlib.Path(argv[1])
    if not dist.is_dir():
        fail(f"{dist} is not a folder")
    try:
        listed = json.loads(SOURCE.read_text(encoding="utf-8"))
    except OSError as e:
        fail(f"{SOURCE}: {e}")
    except json.JSONDecodeError as e:
        fail(f"{SOURCE}: {e}")
    entries = listed.get("stages", [])
    if not isinstance(entries, list):
        fail(f"{SOURCE}: stages is not a list")
    out = []
    for entry in entries:
        if not isinstance(entry, dict):
            fail(f"{SOURCE}: {entry!r} is not an object")
        name = str(entry.get("name", "")).strip()
        if not name:
            fail(f"{SOURCE}: an entry has no name")
        stage = {"name": name, "size": int(entry.get("size", 0) or 0)}
        file = entry.get("file")
        if file:
            pack = dist / str(file)
            if not pack.is_file():
                fail(f"{name}: {pack} is not attached to this release")
            stage["file"] = pack.name
            stage["size"] = pack.stat().st_size
        url = entry.get("url")
        if url:
            stage["url"] = str(url)
        out.append(stage)
        print(f"release_stages: {name}: {stage['size']} bytes"
              + (f" in {stage['file']}" if "file" in stage else " (press Install to convert it)"))
    target = dist / "stages.json"
    target.write_text(json.dumps({"stages": out}, indent=2) + "\n", encoding="utf-8")
    print(f"release_stages: wrote {target} ({len(out)} stage(s))")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
