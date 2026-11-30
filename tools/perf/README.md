# tools/perf

Performance rigs. They are run by path, not as gates: each one plays a scenario against the
player's own installation and reads the profiled frame log back. Run them on a quiet machine
(CPU and GPU use under 15 %) or the numbers mean nothing.

`perf15_{rpg,battle,rts}_{1080,4k}.scn` are the three scenes. Play one with profiling on and keep
its log:

```sh
OPENFORCE_PROFILE=1 OPENFORCE_GPU_PROFILE=1 OPENFORCE_FRAME_LOG=target/perf15/frames.log \
  openforce run --scenario tools/perf/perf15_rpg_1080.scn --no-audio --run-dir target/perf15/run
```

`perf15_report.py` reads a run folder's stderr and prints the frame split, the app's laps, the
tick's stages, the renderer's CPU spans, the GPU passes and the HUD repaint counters, each in
milliseconds:

```sh
python -I tools/perf/perf15_report.py target/perf15/rpg_1080_after [--skip 5] [--json out.json]
```

`perf15_compare.py` reads a folder that holds `<scene>_<size>_base` and `<scene>_<size>_after` run
folders for the six scenes and prints base against after:

```sh
python -I tools/perf/perf15_compare.py target/perf15
```

The older rigs (`framerate_*`, `perf_256`, `perf_ab`, `perf_longrun`) use the same two switches;
`perf_ab` compares two builds' scenario captures byte for byte.

## The idle views of a six-race save (`perf12_*.scn`)

`perf12_probe.scn` prints what a save holds; `perf12_idle.scn` (1080p) and `perf12_idle_4k.scn`
(4K) are the idle views whose captures an effect-batch A/B compares. Copy the save the rig expects
to `target/perf12-save/owner_sixrace` first; the scenario names it as its fixture.

## Armies moving (`perf16_armies.scn`)

`perf16_armies.scn` is the "armies moving" scene: the same save with the whole army (105 selected
figures) ordered across the map four times at 1080p; the "large fight" scene is
`perf15_battle_1080.scn`. Both are pinned-clock rigs (no golden): run them with
`OPENFORCE_PROFILE=1 OPENFORCE_GPU_PROFILE=1` and read `hl_zone` (the minimap zone) and the other
laps from the frame log.

## Placing buildings (`place_stutter*.scn`)

`place_stutter.scn` places ten buildings and `place_stutter_click.scn` three by the player's own
clicks. Rig, not gate: run with `OPENFORCE_PROFILE=1 OPENFORCE_FRAME_LOG=<path>` and read the
`profile: placement work` lines (counts) and the frame log's placement frames (the ones with a
`dnb_add_building` lap).
