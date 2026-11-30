# tools/upscale - the one-time texture upscaler

Upscales the shipped textures once, into the curated game folder, so the game can draw them with
the **HD textures** option (`Graphic.HdTextures`, options page, Game tab). Run it once per install
(and again only when the tool or its settings change: it is incremental and resumable).

```
python tools/upscale/upscale.py setup                 # fetch the tool (checksum-verified), once
python tools/upscale/upscale.py list                  # what would run, and what is skipped and why
python tools/upscale/upscale.py run                   # foreground run (Ctrl+C saves progress)
python tools/upscale/upscale.py start                 # the same, detached: returns at once
python tools/upscale/upscale.py status                # the progress file, read by the game too
python tools/upscale/upscale.py samples               # 30 representative textures + before/after crops
```

Useful options: `--only <text>` (names containing the text), `--limit N`, `--force-cpu`,
`--max-size 2048` (output cap in pixels), `--scale 2|3|4`, `--model <name>`, `--no-sfkit`.

## Where things go

- Source: the unpacked texture tree (`game_data\unpacked\texture`, or `--texture-root`).
- Output: `<gamedata>\textures_hd\<path under texture/>.png`, one PNG per texture, RGBA8.
- `<gamedata>` = `OPENFORCE_GAMEDATA`, else `%LOCALAPPDATA%\OpenForce\gamedata` (`--gamedata`).
- Manifest: `textures_hd\upscale_manifest.json` (per entry: source hash, tool version, scale, model,
  output). An entry is redone only when one of those changes. `--force` redoes everything.
- Progress: `<gamedata>\upscale_progress.json` (format `openforce.upscale.progress.v1`: state,
  done/total/skipped/failed, current texture, elapsed, eta, backend, worker `pid`, last error). The
  file is written atomically after each texture, so a killed run leaves a consistent manifest.
- Log of a detached run: `<gamedata>\upscale.log` (unbuffered, `python -u`).

## Which textures are upscaled

Rules, in order (the first one that applies decides):

1. **Font atlases** (`font_*`) - skipped: bitmap glyph metrics must stay pixel-exact.
2. **UI atlases** (`ui_*`) - skipped: the interface draws them at fixed size.
3. **Cube maps** (name contains `cube`) - skipped: a 2-D upscaler has no face pass.
4. **Lower mip levels** (`_l<d>` below the highest level of the same base) - skipped: the engine
   takes the highest level; the converter regenerates the mips.
5. **Tiny** (longest side under 32 px) - skipped: solid colours and utilities; upscaling magnifies noise.
6. **Already at the cap** (longest side x 2 > 2048) - skipped.

Everything else is upscaled by the largest scale (4, else 3, else 2) whose output stays within
2048 px on the longest side. Measured corpus (6588 files, unpacked tree): 4167 to upscale, 2421 skipped
(620 UI, 75 font, 2 cube, 2 tiny, 2 at cap, 1720 lower mip levels).

## How each class is handled

- **Model**: `figure` and `effect` use `realesrgan-x4plus-anime`; `terrain`, `water`, `building`,
  `nature`, `worlditem`, `equipment`, `sky`, `other` use `realesrgan-x4plus` (photographic
  detail). The model can be chosen per class (`DEFAULT_MODEL_MAP`).
- **Alpha**: RGB and alpha are upscaled separately and recombined. Before RGB is upscaled, the colour
  under fully transparent texels is bled outward from the opaque ones, so filtering cannot pull dark
  fringes in at the edges of cut-outs. The alpha channel is upscaled as greyscale.
- **Tiling** (`terrain`, `water`): the texture is wrap-padded (its opposite edges are copied around it)
  before upscaling, and the padding is cropped after. Seams stay seamless; the check in the samples:
  the HD edge-to-interior difference is in the same range as the interior's.
- **Normal maps** are known by their texels, never their name: a texture whose texels
  decode to unit vectors (mean distance of the length from 1 and its spread under 0.1, mean z above
  0.5). In the install that is `waternormal`, `waternormal2`, `landscape_lake_water_bm`, `water\test`
  and the water frames `water\wm_*`. After upscaling their vectors are renormalised to unit length.
  The name rule this replaces renormalised 42 colour maps of "normal" creature variants
  (`figure_animal_buffalo_normal`, `figure_npc_ogre_normal_id1`, ...) and drew them orange; `run`
  redoes an entry whose recorded `normal` flag differs from the rule.
- **Colour**: the models shift colour and brightness (x4plus darkens the terrain
  `...d` strip maps by 13-19 grey levels). Every result that is not a normal map has its low
  frequencies brought back to the source: per source texel, the gap between the source colour and
  the mean of the upscale over that texel (alpha-weighted, `[1 2 1]`-smoothed, wrapping for terrain
  and water) is added back bilinearly. The detail stays; the average over each source texel is the
  source's. This runs before the registration check (the `...d` maps failed it without it). The
  converter (`sfkit assets.convert` with `hd`) applies the same rule to every PNG, so an older
  folder takes it with a forced HD conversion, no new upscale.
- **Output size**: x4 capped at 2048 on the longest side (x2 or x3 when x4 would exceed it).

## The tool

- GPU: `realesrgan-ncnn-vulkan` 20220424 (Windows build), downloaded once by `setup` into
  `<gamedata>\tools\realesrgan\`. The zip's SHA-256 is pinned (`TOOL_ZIP_SHA256`); a mismatch is an
  error, nothing is run. The models ship in the zip.
- Vulkan is probed once (a 256 px test image). Without a Vulkan device the run uses the CPU path.
- **CPU fallback is Pillow Lanczos, not a learned upscaler.** It keeps the same file layout and the
  same tiling, alpha and normal rules, so the output is usable but softer than the GPU path.

## Timings (this machine: AMD Radeon RX 7800 XT, Vulkan)

Measured on the 32-texture sample set (`samples`, after the tool is cached):

- 256 x 256 x4: about 0.8 s per texture on the GPU, including the save (the tool is batched; one
  launch per chunk of up to 64 textures, so the per-launch start-up cost is paid once per chunk).
- 512 x 512 x4: about 0.4 s per texture when batched.
- CPU Lanczos fallback: about 0.35 s per 256 px texture (see the note above).
- Full run: see the timings in the run folder (`timings.json`), measured on the complete set.

## Interrupt and resume

`run` checks the manifest and the output file of every texture, so a rerun skips finished work. The
samples of an interrupted detached run were checked this way: a hard kill after 96 textures left 96
manifest entries; the rerun did the remaining 138 and a second pass reported "234 already done, 0 pending".

## Converter hand-off (open)

When the run ends, the script calls `sfkit assets.convert --hd --gamedata <dir>`, which turns each
`textures_hd/<name>.png` into `textures_hd/<name>.ktx2` (the container `crates/sf-render/src/curated.rs`
reads). The PNGs are flat: `<name>` is the texture's lower-case file name without extension, the same
stem the converter and the renderer's lookup use, so a texture from a sub-folder of the install is
written at the top of `textures_hd/`. The game reads the copies when `Graphic.HdTextures` is on (the
game page's "HD textures" row, on by default). Use `--no-sfkit` to skip the call.

## Checks

- `samples` writes the before/after crops and a `timings.json` per texture. The alpha, normal-length
  and seam numbers quoted in the rules above come from a separate throwaway check, not shipped.
- Name collisions: a base name with both `.dds` and `.tga` would write the same PNG. The script does
  not guard against it; the unpacked corpus has none (checked: 0 such groups).

## Scale

The executable is always run at `-s 4`, the x4 models' own scale; `-s 2` and `-s 3` made
`realesrgan-ncnn-vulkan` misplace its tiles (shifted, rescaled content, seams), which drew the hero
monument black. The result is cropped (tile pad) and Lanczos-resampled to the chosen scale, and
`finalize` refuses an output that is not registered to its source. Entries made before the fix at
scale 2 or 3 carry no `"pass": "native4"` and are redone by the next `run`; after it, convert again
(`sfkit command call assets.convert --params '{"hd":true,"install_textures":false}'`).
