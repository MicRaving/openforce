#!/usr/bin/env python3
"""perf15_report.py (perf15, OWNER-5): the profile of one perf15 run, with the machine load beside it.

    python -I tools/perf/perf15_report.py target/perf15/rpg_4k_after [--skip 5] [--json out.json]

Reads <dir>/stderr.txt (OPENFORCE_PROFILE=1 OPENFORCE_GPU_PROFILE=1 lines: `profile WxH: ...`,
`profile render cpu [...] gpu T [...]`, `longrun ...`, `hudstats ...`) and <dir>/load_*.txt. The first `--skip`
two-second windows (the warm-up) and the last one are left out; every other window counts once, so the numbers
are means over the windows. Prints the frame split, the app's laps, the tick's stages, the renderer's CPU spans,
the GPU passes and the HUD repaint counters, each in milliseconds.
"""
import json
import re
import sys
from collections import defaultdict
from pathlib import Path


def pairs(text):
    out = {}
    for m in re.finditer(r"([A-Za-z_][\w.+]*) (-?\d+(?:\.\d+)?)", text):
        out[m.group(1)] = float(m.group(2))
    return out


def mean(values):
    return sum(values) / len(values) if values else 0.0


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    skip = 5
    jpath = None
    argv = sys.argv[1:]
    if "--skip" in argv:
        skip = int(argv[argv.index("--skip") + 1])
        args = [a for a in args if a != str(skip)]
    if "--json" in argv:
        jpath = argv[argv.index("--json") + 1]
        args = [a for a in args if a != jpath]
    d = Path(args[0])
    lines = (d / "stderr.txt").read_text(errors="replace").splitlines()

    frames, render, gpu, laps, stages, counts, hud_full, hud_part, walls = [], [], [], [], [], [], [], [], []
    for line in lines:
        if line.startswith("profile ") and "fps, frame" in line:
            m = re.search(
                r"profile (\d+)x(\d+): ([\d.]+) fps, frame ([\d.]+) ms \(p50 ([\d.]+), p95 ([\d.]+), p99 ([\d.]+), worst ([\d.]+)\) = app ([\d.]+) \+ scene ([\d.]+) \+ hud ([\d.]+) \+ acquire ([\d.]+) \+ present ([\d.]+) ms; (\d+) draws",
                line,
            )
            if m:
                keys = ["w", "h", "fps", "frame", "p50", "p95", "p99", "worst", "app", "scene", "hud", "acquire", "present", "draws"]
                frames.append(dict(zip(keys, map(float, m.groups()))))
        elif line.startswith("profile render cpu ["):
            cpu_part, _, gpu_part = line.partition("] gpu ")
            render.append(pairs(cpu_part))
            gpu.append(pairs(gpu_part.split("[", 1)[1]) if "[" in gpu_part else {})
        elif line.startswith("longrun "):
            m = re.search(r"per frame draw ([\d.]+) ms \[(.*?)\]; per tick step ([\d.]+) ms \(sim ([\d.]+), app\+scripts ([\d.]+)\) \[(.*?)\]; per frame(.*?); sizes", line)
            if m:
                d0 = pairs(m.group(2))
                d0["_draw"] = float(m.group(1))
                laps.append(d0)
                st = pairs(m.group(6))
                st["_step"] = float(m.group(3))
                st["_sim"] = float(m.group(4))
                st["_app_scripts"] = float(m.group(5))
                stages.append(st)
                counts.append(pairs(m.group(7)))
        elif line.startswith("hudstats "):
            body = line[len("hudstats "):]
            full, _, part = body.partition(" | partial ")
            hud_full.append(full)
            hud_part.append(part)

    n = len(frames)
    use = slice(skip, max(skip, n - 1)) if n > skip + 1 else slice(0, n)

    def agg(rows):
        rows = rows[use] if rows is not frames else rows[use]
        acc = defaultdict(list)
        for r in rows:
            for k, v in r.items():
                acc[k].append(v)
        return {k: mean(v) for k, v in acc.items()}, len(rows)

    for name in ("load_before.txt", "load_during.txt"):
        p = d / name
        if p.exists():
            print(p.read_text().strip())
    f, nf = agg(frames)
    print(f"\nwindows used: {nf} of {n} (two seconds each; first {skip} and the last left out)")
    if f:
        print(
            f"frame {f['frame']:.2f} ms ({f['fps']:.1f} fps; p50 {f['p50']:.2f}, p95 {f['p95']:.2f}, p99 {f['p99']:.2f}) at {int(f['w'])}x{int(f['h'])}"
            f" = app {f['app']:.2f} + scene {f['scene']:.2f} + hud {f['hud']:.2f} + acquire {f['acquire']:.2f} + present {f['present']:.2f}; {f['draws']:.0f} draws"
        )
    result = {"frame": f}
    for title, rows in (("app laps (per frame)", laps), ("tick stages (per tick)", stages), ("render CPU (per frame)", render), ("GPU passes (per frame)", gpu), ("counts (per frame)", counts)):
        a, _ = agg(rows)
        result[title] = a
        print(f"\n{title}:")
        for k, v in sorted(a.items(), key=lambda kv: -kv[1])[:28]:
            print(f"  {k:32s} {v:8.3f}")
    # hudstats: the last window's text is the most telling; print the totals of all used windows.
    print("\nHUD repaint counters (summed over the used windows):")
    tot_full, tot_part = defaultdict(lambda: [0, 0.0]), defaultdict(lambda: [0, 0.0])
    for text, tot in ((" ".join(hud_full[use]), tot_full), (" ".join(hud_part[use]), tot_part)):
        for m in re.finditer(r"\{([^{}]*?)\} x(\d+) ([\d.]+)ms", text):
            tot[m.group(1)][0] += int(m.group(2))
            tot[m.group(1)][1] += float(m.group(3))
    for title, tot in (("full repaints", tot_full), ("partial repaints by zones", tot_part)):
        print(f"  {title}: {sum(c for c, _ in tot.values())} in total")
        for k, (c, ms) in sorted(tot.items(), key=lambda kv: -kv[1][1])[:20]:
            print(f"    x{c:5d} {ms:9.2f} ms  {k}")
    result["hud_full"] = {k: v for k, v in tot_full.items()}
    result["hud_partial"] = {k: v for k, v in tot_part.items()}
    if jpath:
        Path(jpath).write_text(json.dumps(result, indent=1))


if __name__ == "__main__":
    main()
