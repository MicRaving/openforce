#!/usr/bin/env python3
"""perf15_compare.py (perf15): base against after for every scene and size of tools/perf/perf15_all.ps1.

    python -I tools/perf/perf15_compare.py target/perf15/final [--skip 8]

For each `<scene>_<size>_<base|after>` folder: the frame split, the rows that matter and the machine load
(`load_before.txt`, `load_during.txt`) beside every number. Means over the two-second windows of the run (the
first --skip and the last left out), in milliseconds per frame (laps, render, GPU) or per tick (stages).
"""
import json
import re
import subprocess
import sys
from pathlib import Path

ROWS = [
    ("frame", "frame", "wall ms/frame"),
    ("frame", "p50", "wall p50"),
    ("frame", "p95", "wall p95"),
    ("frame", "app", "app"),
    ("frame", "scene", "scene (upload + render CPU)"),
    ("frame", "hud", "hud layers' upload"),
    ("app laps (per frame)", "_draw", "app draw laps, total"),
    ("app laps (per frame)", "hud_layer", "  hud_layer"),
    ("app laps (per frame)", "hl_state", "  hl_state (HudState build)"),
    ("app laps (per frame)", "hl_damage", "  hl_damage (zone keys to rects)"),
    ("app laps (per frame)", "hf_paint", "  hf_paint (full repaints)"),
    ("app laps (per frame)", "hud_sync", "  hud_sync"),
    ("app laps (per frame)", "hud_hover", "  hud_hover"),
    ("app laps (per frame)", "marks_draw", "  marks_draw"),
    ("app laps (per frame)", "marks_build", "  marks_build"),
    ("app laps (per frame)", "effects_batch", "  effects_batch"),
    ("app laps (per frame)", "effects_instances", "  effects_instances"),
    ("app laps (per frame)", "tick_script", "  tick_script (World::step + scripts)"),
    ("app laps (per frame)", "script_pump", "  script_pump (evaluate)"),
    ("app laps (per frame)", "late_pose", "  late_pose"),
    ("app laps (per frame)", "motion", "  motion"),
    ("tick stages (per tick)", "_step", "tick step (per tick)"),
    ("tick stages (per tick)", "_sim", "  sim (World::step)"),
    ("tick stages (per tick)", "_app_scripts", "  app + scripts"),
    ("render CPU (per frame)", "submit", "render submit"),
    ("render CPU (per frame)", "skinning", "render skinning"),
    ("render CPU (per frame)", "encode", "render encode"),
    ("GPU passes (per frame)", "main_terrain", "GPU main_terrain"),
    ("GPU passes (per frame)", "main_objects", "GPU main_objects"),
    ("GPU passes (per frame)", "translucent", "GPU translucent"),
]


def load(folder: Path):
    j = folder / "report.json"
    subprocess.run([sys.executable, "-I", str(Path(__file__).with_name("perf15_report.py")), str(folder), "--skip", SKIP, "--json", str(j)], check=True, stdout=subprocess.DEVNULL)
    data = json.loads(j.read_text())
    lb = (folder / "load_before.txt").read_text().strip() if (folder / "load_before.txt").exists() else "?"
    ld = (folder / "load_during.txt").read_text().strip() if (folder / "load_during.txt").exists() else "?"
    return data, lb, ld


def short(line: str) -> str:
    m = re.search(r"cpu avg ([\d,.]+) % max ([\d,.]+) %, gpu avg ([\d,.]+) % max ([\d,.]+) %", line)
    return f"cpu {m.group(1)} % (max {m.group(2)}), gpu {m.group(3)} %" if m else line


SKIP = "8"
if "--skip" in sys.argv:
    SKIP = sys.argv[sys.argv.index("--skip") + 1]
root = Path(sys.argv[1])
for scene in ("rpg", "battle", "rts"):
    for size in ("1080", "4k"):
        b, a = root / f"{scene}_{size}_base", root / f"{scene}_{size}_after"
        if not (b / "stderr.txt").exists() or not (a / "stderr.txt").exists():
            continue
        (db, lb, ldb), (da, la, lda) = load(b), load(a)
        print(f"\n== {scene} {size}: load during base {short(ldb)}; after {short(lda)}")
        print(f"   before-run waits: base [{lb[:90]}] after [{la[:90]}]")
        print(f"   {'row':38s} {'base':>9s} {'after':>9s} {'delta':>8s}")
        for sect, key, label in ROWS:
            x = db.get(sect, {}).get(key)
            y = da.get(sect, {}).get(key)
            if x is None and y is None:
                continue
            x, y = x or 0.0, y or 0.0
            print(f"   {label:38s} {x:9.3f} {y:9.3f} {y - x:+8.3f}")
        # The per-event cost of the HUD's repaints, read off the `profile: HUD repaint` lines both builds print
        # (the first 15 % of the lines, the load, are left out): what one repaint costs, by what it repainted.
        for tag, folder in (("base", b), ("after", a)):
            groups = {}
            lines = [l for l in (folder / "stderr.txt").read_text(errors="replace").splitlines() if l.startswith("profile: HUD ")]
            for l in lines[len(lines) * 15 // 100:]:
                m = re.match(r"profile: HUD (?:repaint|full repaint) ([\d.]+) ms", l)
                if not m:
                    continue
                if "nothing changed" in l:
                    k = "nothing changed"
                elif "full repaint" in l:
                    k = "FULL"
                else:
                    k = l.rsplit("zones: ", 1)[-1]
                g = groups.setdefault(k, [0, 0.0])
                g[0] += 1
                g[1] += float(m.group(1))
            top = sorted(groups.items(), key=lambda kv: -kv[1][1])[:5]
            print(f"   HUD events {tag}: " + "; ".join(f"{k}: x{n} mean {t / n:.3f} ms (sum {t:.0f})" for k, (n, t) in top))
        for title, key in (("HUD full repaints", "hud_full"), ("HUD partial repaints", "hud_partial")):
            for tag, d in (("base", db), ("after", da)):
                items = sorted(d.get(key, {}).items(), key=lambda kv: -kv[1][1])[:6]
                total_n = sum(v[0] for v in d.get(key, {}).values())
                total_ms = sum(v[1] for v in d.get(key, {}).values())
                print(f"   {title} {tag}: {total_n} in total, {total_ms:.1f} ms; " + "; ".join(f"x{v[0]} {v[1]:.1f}ms {k}" for k, v in items))
