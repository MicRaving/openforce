# HRT — the ready-made high-resolution texture sets as OpenForce packs

**Status: the two packs are built and verified (2026-11-28).** The task of 2026-11-28: turn the
community **HRT** sets (`..\products\HRT x2` and `HRT x4`, the "High Res Textures" mod) into two
`.ofpak` packs the renderer mounts, with a per-output record, a comparison and a skip list. The
packs are build output under `target/hrt24/out/` and are never committed (game data); this file
records what they are, how they were made, what they buy and what was left out.

`src:` the sets' own readme (`High Res Textures Readme.txt`), `crates/sf-assets/src/
curated_textures.rs` (the stems and the mask rule), `apps/sfkit/src/assets_convert.rs` (the HD
texture-pack route), `apps/sfkit/src/pack.rs` (`pack.folder`), `apps/openforce/src/shell/
hdtextures.rs` (the setting). The conversion rules are in section 3 and the container in
section 4 of this document.

## 1. The sets

Each set is an unpacked mod folder for the original's loose `texture/` tree, plus upscaled cursors
and an `Optional/` folder of alternative art. The DDS files are plain DXT1/DXT5 with complete mip
chains (no cube maps, no DX10 headers, no duplicates and no case collisions).

| | HRT x2 | HRT x4 |
|---|---|---|
| files (without the readme) | 4,198 | 4,196 |
| bytes | 4,841,102,708 | 11,105,925,820 |
| `texture/*.dds` | 4,165 files, 4,835,399,624 B | 4,163 files, 11,100,222,736 B |
| `cursor/*.TGA` | 33 files, 5,703,084 B | not KTX2 material: the cursor is read as `cursor/<name>.tga` (mods, loose files, paks) and shown as the window's own pointer at the file's size, with the hotspots of `ui_cursor_hotspots.des` in shipped pixels. These files are 4x the shipped ones (128 px for 32, 256 for 64); one that lies over a shipped copy (a mod, the loose folder or a patch pack over the base paks) is scaled down to the shipped size, so the pointer and its click point stay right. They are still not part of these packs. |
| `Optional/` | 461 files, 847,667,768 B (at inventory; see §6) | 461 files, 1,700,160,056 B |
| formats | DXT1 2,187 / DXT5 1,978 (texture) | DXT1 2,216 / DXT5 1,947 (texture) |
| dimensions (texture) | 1024² 2,293 · 512² 1,171 · 2048² 554 · 128² 79 · 256² 64 · 64² 2 · 4096² 2 | 2048² 2,427 · 1024² 1,452 · 512² 198 · 256² 83 · 128² 2 · 64² 1 |
| mip levels | 7–13, every chain complete (0 incomplete) | 7–12, every chain complete (0 incomplete) |
| cube maps | 0 | 0 |
| duplicate stems | 0 | 0 |

**Snapshot.** The source folder is not stable while the set is being read: at the first inventory
(18:33) `Optional/` held 461 files, and at 18:41 the folder changed under the read (the
`Optional/` trees were removed and one stem, `landscape_island_035_lavarockn`, appeared in the main
`texture/` folder). The conversion therefore runs from a copy taken at 18:56, and the packs describe
that copy:

| set | files | bytes | tree SHA-256 (path, size, file hash of every file) |
|---|---|---|---|
| x2 | 4,198 | 4,841,102,708 | `1f51dba78e1e79b101f1303ff7a0756336f6a7a9f973bcc2f94faa20733094cc` |
| x4 | 4,196 | 11,105,925,820 | `202b26478d9e5f06f4291762e459ba285bbc838d038e091a6d2d02fca08d7794` |

The tree hash covers every file under the set except the readme, in sorted relative-path order, as
`<path>\0<size>\0<sha256>\n`; the per-file list is `target/hrt24/src-{x2,x4}-manifest.json`.
`Optional/` is inventoried from the 18:33 state (§6) and is not in the packs.

## 2. Mapping onto the install

The rule is the curated folder's own: **a stem is the file name in lower case without extension**
(`curated_textures::texture_stem`). One stem serves `x.dds`, `x.tga` and the engine's `x_l<level>`
mip-suffix files alike. The install key recorded per output is the exact `texture/<name>` the
install's VFS serves (`install_texture_stems`: a `.dds` wins over a `.tga` of the same stem).

* Both sets are **flat** (`texture/<name>`, no sub-folder) and their names are already lower case.
* **No duplicates**, no case collisions and no two extensions per stem in either set.
* The install (and the mods it mounts) serves a texture for **4,163** of the x2 set's 4,165 stems
  and for **all 4,163** x4 stems. The two exceptions are
  `figure_npc_darkelf_dorkhan_fire_id{1,2}`: they exist in the unpacked corpus but not in the
  install's VFS, so the HD path has no shipped reference for them (the sheet alpha cap and the
  cut-out mask read that reference) and they are **not converted** (§6).
* The x4 set does not carry the two Dorkhan textures; it carries 242 `landscape_island_*` flat base
  maps (see §5 and §6).

| coverage | count |
|---|---|
| install/corpus texture stems | 6,588 |
| HRT x2 stems that name a texture in the corpus | 4,165 of 4,165 |
| HRT x2 stems the install's VFS actually serves | 4,163 of 4,165 (the 2 Dorkhan stems exist only in the corpus) |
| HRT x4 stems that name a texture in the corpus, and are served | 4,163 of 4,163 |
| stems in the placed HD pack (`textures_hd.ofpak`, 4,666 outputs) | 3,923 shared with each HRT set |
| placed-pack stems the HRT sets do not hold | 743 |
| HRT stems the placed pack does not hold | 242 (x2) / 240 (x4) |

The 743 placed-pack-only stems are the classes our own pipeline adds and the mod skipped: 489
terrain ground levels (`*_l8`), 263 `ui_*`, 75 font sheets, 64 water frames (`wm_*`), 40
`editor_*`, 11 effects, 11 sky, checkmarks, the cube map, and a handful of singles. That asymmetry
is why the packs are installed as an **overlay** (§4), not as a replacement. To have both without two
near-full sets on disk, make the one combined pack of section 12 instead.

## 3. Conversion

Two runs of the existing HD texture-pack route (no new converter behaviour, no upscale):

```
sfkit command call assets.convert --params "{\"gamedata\":\"<out>/x2/gd\",
  \"install_textures\":false,\"hd\":false,
  \"pack_source\":\"<stage>/x2\",\"threads\":8,\"force\":true}"
```

`pack_source` is a flat folder of the set's own DDS files (hard links to the snapshot; the skip
rules of §6 are applied when the folder is staged). The route is `convert_pack_file` →
`convert_hd_rgba` → `convert_pixels` (`apps/sfkit/src/assets_convert.rs`), i.e. exactly the rules
the HD conversion uses:

| rule | what it does here |
|---|---|
| **no further upscale** | the output keeps the set's own dimensions (x2 is 2× the shipped texture for 3,456 of 3,534 outputs, 4× for 67, 8× for 10 and 32× for one - the mod's own landscape and tiny-decal upscales; x4: 4× for 3,130 and 2× for 404, the stems the x4 set caps at the x2 size; the sets' own caps are kept) |
| **encoding** | BC7 sRGB (`vkFormat` 146, the curated settings), one KTX2 |
| **mips** | the renderer's chain from mip 0, cut at the last whole 4×4 block (2048² → 10 levels, 1024² → 9, 512² → 8, …) |
| **alpha class** | `AlphaClass::Opaque/CutOut/Sheet/Translucent` in the KTX2, plus the texel verdicts |
| **sheet cap** | an HD copy of a soft sheet is capped at the shipped maximum alpha (cobwebs stay sheets) |
| **cut-out mask** | a copy that draws texels the shipped cut-out leaves empty takes the shipped mask (`mask_rule` 1; 1,409 outputs in each set) |
| **black sheet** | a black-sheet cut-out takes a 1-bit alpha mask (no light rim) |
| **soft edge / decontam** | a pale upscaler band at a cut-out's edge takes the solid colour beside it; effects are excluded. The two packs of 4 were made with an earlier form of this rule that also repainted the dark gaps inside soft bushes (square patches of leaf colour); making the cut-outs again from the set's own pictures removes them |
| **normal map** | decided by the texels, not the name; it keeps its data (no colour restoration, no cut-out mask) |
| **colour** | the set's own picture: the upscaler colour restoration (`restore_source_colour`) is **not** applied, because a ready-made texture pack is the artist's colour |
| **compression** | each level zstd level 3 inside the KTX2 (supercompression 2) |

The per-output record `textures_hd/manifest.json` carries, for every output: `source` (the install
key), `shipped_hash` (FNV-1a of the shipped texture), `upscale` (`hrt`), `upscale_settings`
(`hrt-x2` / `hrt-x4`), `mask_rule` (1), the KTX2 class, dimensions, sizes and PSNR of mip 0 against
the prepared source. The set identity is written by the staging step (the converter's pack
route records everything else itself); `hrt-pack.json` beside the record states the set, the source
tree hash, the exclusions and the rules in one place.

Validation over every output (a check script, no problems found): the record's width/height equal the
source DDS header, the KTX2 is BC7 sRGB with one face, zstd supercompression, and a full mip chain
down to 4×4, every `.ktx2` on disk has an entry and every entry a file. Conversion cost: x2
**1,950 s** (8 threads, 3,534 outputs); x4 **4,167 s** for the resumed 3,390 outputs plus ~420 s for the 144 made before the harness crash (about 76 min in all).

**Quality of the encode** (PSNR of the decoded BC7 mip 0 against the prepared source, drawn texels,
per output): x2 mean **56.5 dB**, median 57.6, worst **31.6 dB** (`effect_spell_flash01`, a glow
card whose alpha is the picture); x4 mean **59.6 dB**, median 59.1, worst 38.2. The tail is
effects and thin foliage, where BC7 spends its bits on the alpha blocks. The picture is the
set's own; the conversion changes only what §3 lists - the BC7 encoder's loss, the fresh mip chain
and the HD alpha/mask rules at cut-outs - with no colour restoration and no rescale.

## 4. The packs

| pack | entries | outputs | archive bytes | SHA-256 |
|---|---|---|---|---|
| `hrt-x2.ofpak` | 3,536 | 3,534 | 4,264,586,584 | 78b0fb8f49f89d0a727e5b5c1fa28250f972feb75ddd3908cca839139c375885 |
| `hrt-x4.ofpak` | 3,536 | 3,534 | 10,781,675,763 | 7c0e43cd5f529e0fd7983176415f83c17e5fc3acfe50625396511cb7da829d05 |

Built with `sfkit command call pack.folder` (`apps/sfkit/src/pack.rs`): the folder is
`textures_hd/` (outputs + record + `hrt-pack.json`), the entries are `textures_hd/<name>`, a
`.ktx2` is **stored** (it is zstd inside; framing it again saves under 1 % and adds a decode) and
the JSON record is **zstd level 3**. The archive is written to `<out>.ofpak.tmp`, every entry is
read back and its size and CRC32 compared (`sf_pack::verify_files`), and only then renamed over
the output; a failure leaves an existing pack untouched. The index is sorted by name, the payloads
are in index order and the writer has no clock or environment, so the same inputs produce the same
bytes.

Layout inside a pack:

```
textures_hd/<stem>.ktx2     3,534 BC7 outputs
textures_hd/manifest.json   the per-output record (source, shipped_hash, upscale, upscale_settings, mask_rule)
textures_hd/hrt-pack.json   the set's provenance: set, source tree hash, exclusions, tool, rules
```

### Installing

The game's sources read `<gamedata>/patches/*.ofpak` **before** the folder packs
(`sf_assets::gamedata::source::Sources::for_dir`), in file-name order. So the recommended install
is one copy into the game folder's `patches/` directory:

```powershell
New-Item -ItemType Directory -Force "<OpenForce>\patches" | Out-Null
Copy-Item target\hrt24\hrt-x2.ofpak "<OpenForce>\patches\hrt-x2.ofpak"
```

or `hrt-x4.ofpak` for the 4× set. The pack overrides 3,534 of the placed pack's 4,666 outputs and
`textures_hd.ofpak` keeps serving the other 1,132 (743 stems the sets lack - the ground levels,
fonts, water frames, effects, editor art - and 389 the set has but this conversion skipped: 387 `ui_*`
and the two Dorkhan stems). The 2× and 4× packs are alternatives: a `patches/` folder holding both mounts
the later name (`hrt-x4` sorts after `hrt-x2`); copy one.

To use a set **alone**, copy it over the HD pack instead
(`copy /Y hrt-x2.ofpak "<gamedata>\textures_hd.ofpak"`, keeping the old file under another name);
the texture then falls back to the shipped one for the 743 stems the set lacks (the terrain ground
loses its HD level, fonts/water/effects are not affected visually where they read decoded art).

Requirements: `[Graphic] HdTextures = 1` (the default) and no `OPENFORCE_NO_CURATED_TEXTURES` in
the environment (that switch is for the golden scenarios). Remove the file to uninstall; the game
falls back to the placed pack and then to the install's own textures. Nothing is written to the
install.

## 5. x2 against x4

**Totals.** The x4 set is 2.65× the x2 source bytes over the 4,163 common stems (x4 lacks the two
x2-only stems and caps 13 stems at a smaller size), and the converted packs differ by 2.53.

| | x2 | x4 | x4 / x2 |
|---|---|---|---|
| converted outputs | 3,534 | 3,534 | 1.0 |
| source DDS bytes (converted set) | 3,786,187,360 | 10,049,929,128 | 2.65 |
| KTX2 bytes (all levels) | 4,264,003,680 | 10,781,093,776 | 2.53 |
| pack bytes | 4,264,586,584 | 10,781,675,763 | 2.53 |
| conversion seconds (8/10 threads) | 1,950 | 4,167 + ~420 (resume) | — |

**Per category** (source DDS bytes of the converted set; KTX2 bytes in brackets):

| category | files | x2 source | x2 KTX2 | x4 source | x4 KTX2 |
|---|---|---|---|---|---|
| figure | 1,623 / 1,621 | 1,362,337,408 | 1,564,927,216 | 4,325,962,360 | 4,981,768,752 |
| building | 589 | 1,251,857,280 | 1,440,153,360 | 2,244,519,976 | 2,281,792,576 |
| nature | 531 | 501,167,744 | 401,740,768 | 1,931,753,088 | 1,443,900,704 |
| equipment | 373 | 174,248,112 | 272,622,336 | 669,569,040 | 1,087,985,072 |
| worlditem | 155 | 324,010,752 | 353,392,160 | 532,611,840 | 584,677,968 |
| landscape (non-island, 64 files) | 64 | 112,905,968 | 172,053,120 | 160,091,888 | 235,529,888 |
| dloot | 25 | 29,713,360 | 30,577,712 | 93,676,496 | 93,858,208 |
| effect | 149 | 13,689,952 | 5,527,744 | 54,690,912 | 18,118,880 |
| the rest (armor, heroes, decals, props, test, sky) | 27 | 16,256,784 | 23,009,264 | 37,053,528 | 53,461,728 |

**A sample of ten textures at their base mip.** Dimensions, levels and bytes only; no pixel claims.
The shipped column is the install's own texture (`unpacked/texture`), the x2/x4 columns are the
packs' KTX2s (all levels, zstd inside).

| stem | shipped | x2 | x4 |
|---|---|---|---|
| `figure_npc_muscleman_id1` | 512×512, 10 levels, 174,904 B | 1024×1024, 9 levels, 1,349,376 B | 2048×2048, 10 levels, 5,366,288 B |
| `building_dwarf_truesilver_forge_id2` | 512×512, 10 levels, 174,904 B | 1024×1024, 9 levels, 1,376,848 B | 2048×2048, 10 levels, 5,479,920 B |
| `nature_prop_skelet_animal3` | 512×512, 10 levels, 174,904 B | 1024×1024, 9 levels, 1,387,136 B | 2048×2048, 10 levels, 5,508,208 B |
| `equipment_good_stone` | 512×512, 10 levels, 174,904 B | 1024×1024, 9 levels, 1,378,112 B | 2048×2048, 10 levels, 5,461,568 B |
| `worlditem_ruin_standard5` | 512×512, 10 levels, 174,904 B | 1024×1024, 9 levels, 1,362,560 B | 2048×2048, 10 levels, 5,425,760 B |
| `landscape_ruin_greenland_column1` | 512×512, 10 levels, 174,904 B | 1024×1024, 9 levels, 1,357,600 B | 2048×2048, 10 levels, 5,400,240 B |
| `effect_spell_stone` | 256×256, 9 levels, 43,832 B | 512×512, 8 levels, 332,992 B | 1024×1024, 9 levels, 1,315,040 B |
| `dloot_npc_ogre_normal_id1` | 512×512, 10 levels, 174,904 B | 1024×1024, 9 levels, 1,315,600 B | 2048×2048, 10 levels, 5,185,664 B |
| `armor_orc_knueppel` | 256×256, 9 levels, 43,832 B | 512×512, 8 levels, 327,504 B | 1024×1024, 9 levels, 1,309,488 B |
| `hero_male_chest_chain_plate_evil_dark_id1` | 256×256, 9 levels, 43,832 B | 512×512, 8 levels, 296,688 B | 1024×1024, 9 levels, 1,189,920 B |

**Where x4 is not the larger set.** The sets are not a uniform ladder:

* **The landscape is x4 in both sets.** The x2 readme (v1.0) says the landscape was changed to x4;
  the 242 `landscape_island_*` files are byte-identical between the sets (653,648,176 B), which is
  why §6 skips them: the ground's HD picture is the `_l8` tier, not these flat base maps.
* **1,094 stems have the same dimensions in both sets** (385 `ui_*`, 285 landscape, 260 building,
  86 figure, 67 worlditem, …); 753 of those files are byte-identical and 1,082 have the same size
  (the rest were re-encoded with a different payload of the same length): the mod capped those at
  the x2 size so the x4 set would not grow them. The pack keeps each set's own pixels; for these
  stems x4 buys nothing.
* **13 stems are smaller in x4 than in x2** (the mod's own cap, e.g.
  `figure_orc_worker_advanced_cold_id1` 4096² → 2048², `figure_darkelf_necromancer_cold_id3`
  2048² → 1024², `nature_prop_spider_hideout_decal` 1024² → 128²). X2 is the better picture for
  those stems; both packs keep what their set carries.
* **2 stems exist only in x2** (`figure_npc_darkelf_dorkhan_fire_id{1,2}`), and neither is an
  install texture (§2), so no pack carries them.

**What the extra resolution buys.** Over the ten samples the x4 file is 3.98× the x2 file on average; x4 has the larger side in all ten (they are the 4× stems; the capped ones are not in this sample). Dimensions and level counts from the table
above: the x4 texture has twice the side, four times the texels and one more mip level; over the whole
set the x4 KTX2 bytes are 2.53 times the x2. Whether the picture is better is
the eye on a live scenario (the sets are the original mod's own resampling, not ours).

## 6. The skip list

| what | files / bytes (x2) | why |
|---|---|---|
| `Optional/` — "HD Textures - Terrain (upscaled)" | 96 files, 509.3 MiB | a third-party **x2** terrain set from another mod ("HD Textures - Terrain" by Korahan), and 95 of its 96 stems duplicate the default set's landscape; the readme itself says the x2 set already ships the landscape at x4. Not additive: installing it would replace the default art with another mod's colour grading. (The folder was removed from the source tree at 18:41; the numbers are from the 18:33 inventory.) |
| `Optional/` — "Vanilla upscaled textures" | 365 files, 299.1 MiB | upscales of the **vanilla** figure/equipment art, offered as an alternative to the default set's Goldfinch-derived art. All 365 stems are already in the default set; installing both would make the last one win by name, not by intent. |
| `ui_*` | 387 files, 395,564,088 B | not in these two packs (built before the HUD asked the HD tier). The HUD now draws HD sheets: the x2 files are their own overlay pack, `hrt-x2-ui.ofpak` (9). |
| `landscape_island_*` (the ground) | 242 files, 653,648,176 B | **not in these two packs; a pack of its own (section 10).** The reason given here before ("converting them would not reach the ground") was wrong: they are the files the ground is drawn from. The 64 non-island landscape textures are converted here. |
| `cursor/*.TGA` | 33 files, 5,703,084 B | not KTX2 material: the cursor is read as `cursor/<name>.tga` (mods, loose files, paks) and shown as the window's own pointer at the file's size, with the hotspots of `ui_cursor_hotspots.des` in shipped pixels. These files are 4x the shipped ones (128 px for 32, 256 for 64); one that lies over a shipped copy (a mod, the loose folder or a patch pack over the base paks) is scaled down to the shipped size, so the pointer and its click point stay right. They are still not part of these packs. |
| fonts | 0 in the sets | the mod carries no font sheets; the 75 in the placed HD pack (and the install's 78 `font_*` textures) stay with the placed pack. |
| cube maps | 0 in the sets | nothing to skip; the install's one cube map (`cube`) keeps its original because the converter refuses a cube map. |
| `figure_npc_darkelf_dorkhan_fire_id{1,2}` | 2 files, 8,388,904 B | no install texture with that stem (only the unpacked corpus has it): without the shipped reference the sheet cap and the cut-out mask cannot be applied, so the converter reports them unmatched instead of guessing. |
| anything that duplicates an HD output | 3,534 pack stems | every pack stem is also an output of the placed `textures_hd.ofpak`; the packs **intentionally** override those and are not merged into it. Install as a patch (§4) so the other 1,132 placed outputs keep serving (the 743 stems the set lacks and the 389 this conversion skipped). |

## 7. Verification

* **Every output checked**: dimensions against the source DDS header, KTX2 format (BC7 sRGB),
  one face, zstd supercompression, full mip chain to 4×4, record ↔ file equality; 0 problems in
  both sets (`target/hrt24/convert-{x2,x4}-summary.json`).
* **Every pack entry verified**: `pack.folder` reads each entry back and compares its size and
  CRC32 before the rename (`sf_pack::verify_files`), and a failed verify deletes the temporary and
  leaves an existing pack as it was.
* **Every entry re-read and decoded through our reader**: `sfkit command call pack.measure` opens
  the sealed pack (`Archive::open`), reads every entry through `Archive::open_reader` - which
  checks each payload against the record's CRC32 - and parses every KTX2 (`Ktx2Image::parse` +
  `into_block_image`), cold and warm (`target/hrt24/measure-*.json`). (`verify.package` is the
  delivery-package check: it requires a `CONTENTS.txt` and is not the archive verifier.)
* **Mounted in a scratch game folder**: `sf-assets/tests/hrt_pack.rs` hard-links a pack into
  `<scratch>/patches/`, opens `GamedataDir::at(scratch).sources()` (the game's own mount order),
  reads `textures_hd/<stem>.ktx2` and checks the KTX2 identifier and the stem listing; a stem the
  pack does not hold must not resolve. Run with `OPENFORCE_HRT_PACK` and `OPENFORCE_HRT_STEM` set;
  the installation is never touched.

## 8. Reproducing

1. Snapshot the set (§1): copy it to a work folder; hash every file for the tree hash.
2. Stage the conversion set: every `texture/*.dds` except `ui_*` and `landscape_island_*` (§6), as
   a flat folder of hard links (the ground is a pack of its own, section 10).
3. Convert (§3): `assets.convert` with `pack_source` = the staged folder, `install_textures:false`,
   `hd:false`. Re-running without `force` resumes (the record's source hash and the tool string
   decide per output).
4. Write the set identity into the record: `upscale = "hrt"`, `upscale_settings = "hrt-x2"` /
   `"hrt-x4"`, append the note `hrt-<set>: the set's own picture at its own size, no further
   upscale`; write `hrt-pack.json` (the set, the source tree hash, the exclusions, the tool).
5. Pack (§4): `sfkit command call pack.folder` with `folder` = `<gamedata>/textures_hd`,
   `as` = `textures_hd`, `out` = the pack path.
6. Verify (§7): `pack.measure` and the mount test.

The commands use a local build; nothing in the game or the setup changed for these packs except
the new `pack.folder` command (it is the folder-pack form of the existing `pack.build`, which
deliberately leaves manifests out).

## 9. The UI overlay: `hrt-x2-ui.ofpak` (2026-11-30)

**Status: built and verified.** The HUD's skin quads ask the HD tier for `ui_` sheets,
so the x2 set's 387 `texture/ui_*.dds` are converted into one overlay
pack. All 387 are 2x or 4x the shipped `.dds` of their stem, in its row order.

| | |
|---|---|
| source | 387 files, 395,564,088 B; tree SHA-256 over these files only (as in 1, paths `texture/<name>`) `5f34294e2b90f6484495eb8a3b568dc1300820899b84b10b0e7af884272e1de1` |
| outputs | 387 BC7 KTX2, 0 failed, 0 unmatched; 189 s with 6 threads |
| pack | 389 entries, 135,198,125 B, SHA-256 `941dd706aa9ec5fe2a44b60b708a46918a4663318860ebb34e4508aeaa6eee23` |
| alpha against the HRT file | texels off by more than 16: 0.34 %, by more than 48: 0.010 % (the BC7 encode); mean per file at most 1.43 of 255 |
| the HUD's alpha check | 382 pass; `ui_bgr45`, `ui_bgr47`, `ui_bgr83`, `ui_bgr85`, `ui_bgr87` differ from the shipped alpha in HRT's own files (81-89 % of texels) and draw as shipped |

**The alpha rules.** A `ui_` stem takes none of the converter's cut-out rules:
no cut-out mask, no black-sheet 1-bit mask, no edge bleed, no sheet
cap. The UI blends its alpha. The black-sheet test matches 359 of the 387 files (soft black
shadows round the frames), so the older converter would have cut them to 1 bit.

**With the placed HD pack.** The overlay replaces 387 of its 650 `ui_` sheets, among them 164 of
the 168 whose alpha that pack has wrong. Measured through the install's own archives with both
mounted: 641 of the 650 sheets draw in HD; the 9 that draw as shipped are the five above and
`ui_btn_alpha_actionspell`, `_l5`, `_l6` and `ui_oth1` (not in HRT; wrong in the placed pack).
Five more sheets the HRT set lacks keep the placed pack's 1-bit edges and pass the check
(`ui_bgr58`, `ui_bgr59`, `ui_bgr60`, `ui_bgr131`, `ui_mainmenu0_l8`).

**What looks different.** The pictures are the set's own. Its stone resource icon, for one, is a
white lattice with black outlines where the shipped icon is a solid crystal.

**Installing.** One file beside `hrt-x2.ofpak`; it needs OpenForce 0.2.1 or newer and
`[Graphic] TextureLevel = 2`:

```powershell
Copy-Item hrt-x2-ui.ofpak "<OpenForce>\patches\hrt-x2-ui.ofpak"
```

It shares no texture with `hrt-x2.ofpak`, so their order in `patches/` does not matter. Delete the
file to uninstall. No setup stage has to run.

**Reproducing** (8, with these differences): copy every `texture/ui_*.dds` of the x2 set into a flat
folder; `assets.convert` with `pack_source` = that folder, `install_textures:false`, `hd:false`;
set `upscale = "hrt"`, `upscale_settings = "hrt-x2"` and the note in the record and write
`hrt-pack.json` (`set = "x2-ui"`); `pack.folder` with `as = "textures_hd"`. Use a converter of
OpenForce 0.2.1 or newer.

## 10. The ground pack

**The picture the near ground is drawn from is the ground's own `.dds`** (`texture/
landscape_island_<n>_<kind>.dds`), never a `texture/terrain/..._l<N>.tga`: the levels are the far
chart's thumbnails. So a ground's HD copy is the upscale of that `.dds`, under the
ground's own stem (`textures_hd/landscape_island_002_grass.ktx2`); a level's upscale
(`<ground>_l8.ktx2`) is only the stand-in for a ground the install ships without a `.dds`. A
folder converted before this rule (OpenForce 0.2.2 and older) holds only the `_l8` upscales, and
its near ground is a 4x upscale of a 64 px thumbnail.

**An install fixes itself (since 0.2.3).** A player never re-runs a conversion by hand, so the folder's
record carries the plan it was built by (`source_plan`, `2`; a record written before the field reads
as `0`) and an ordinary run of `openforce-setup` checks the HD stage: grounds the folder serves only
as `<ground>_l<N>.ktx2` while the install ships the ground's `.dds` are upscaled again from that
`.dds` (`assets.repair` rule `grounds`), and only those ~240 entries are rewritten in
`textures_hd.ofpak` - the pack's other payloads are copied as byte ranges. `--run --grounds-only`
runs that step alone; the game logs one line at start when it finds an old folder. A full re-conversion (`assets.convert`) writes the same files when a player prefers
it.

`hrt-x2-ground.ofpak` holds the set's ground files alone and is dropped into `patches/` beside
`hrt-x2.ofpak` (or `hrt-x4.ofpak`); the two share no entry. It is build output (game data), never
committed.

**Which landscape art.** HRT 1.1.1 ships 241 `texture/landscape_island_*.dds`: its own 4x upscales of
the shipped art, 1024 px, DXT1 base maps and DXT5 `...d` maps (its readme: "upscaled landscape
textures ... x4"). The `products/HRT x2` and `x4` folders of 2026-11-28 are **not** that: 95 of the
`...d` maps are the optional "HD Textures - Terrain" set by Korahan (2048 px, other art; they were
copied over the main folder, which is also why `Optional/` was gone) and one stray
`landscape_island_035_lavarockn` is no install texture. Screenshots of the original with HRT show the
1.1.1 art. Two packs were made:

| pack | source | files | sides | archive bytes | SHA-256 |
|---|---|---|---|---|---|
| `hrt-x2-ground.ofpak` (default) | the 1.1.1 archive | 241 | base and `...d` 1024 | 262,820,047 | c089f15d9c50957dd712e82e808db90f8ba230a5de33ff49c266117d4f3e8fb8 |
| `hrt-x2-ground-korahan.ofpak` | `products/HRT x2` as it is | 241 | base 1024, 95 `...d` 2048, the rest 1024 | 630,988,639 | 6b96ac63eedf3d6704d3a2979cc95749fb2e452a5f36c435cb719375cb44fcb4 |

Not in either: `landscape_island_transparency` (the set has none).

1. Stage every `texture/landscape_island_*.dds` as a flat folder.
2. Convert it as in section 3 (`assets.convert`, `pack_source`). A ground stem
   (`curated_textures::is_ground_stem`) keeps its size, its pixels and its alpha (the blend strip): no
   cut-out mask, no edge bleed, no black-sheet rule, a plain mip chain to 4x4, BC7 sRGB, zstd 3.
3. Stamp each entry `upscale = "hrt"`, `upscale_settings = "hrt-x2"`, then **rename the record** to
   `textures_hd/hrt-ground-manifest.json` and add `hrt-ground-pack.json`: a `textures_hd/manifest.json`
   in a patch pack would hide the base packs' own.
4. `pack.folder` (`as` = `textures_hd`).

## 11. Smooth cut-out edges

Leaves, grass and hair are drawn with a smooth outline by the game itself, read from the mask the
packs already carry: the x2 and x4 packs, the UI and ground packs and the game's own HD pack need no
extra file for it, and no pack has to be made again for the outline. Two things follow for anyone
building a pack:

* keep the cut-out mask rule of 3 (the shipped mask on the shipped grid): the outline is read at the
  shipped texel;
* a pack built with this version's converter also keeps the set's own colours in soft bushes (3, soft
  edge). The x2 set's 1,409 cut-outs are the outputs worth making again for that; the rest is unchanged.

Of the HD pack's own pictures that the combined pack carries, the earlier clean-up could have touched
only three: `system_base_clip`, `system_base_clip_square` and `playerdecal_l7`. They were cut-outs
with a soft edge; the other own pictures (and the eight check marks) are opaque or have no soft
cut-out edge, so the clean-up never applied to them. Making the three again from the game's own
textures with the current converter and upscale model produced byte-identical pictures (the repair
that first made them had used the current clean-up, but its record did not name it); the repaired
combined pack now records the edge rule and the model for them. A combined pack built earlier from
an old HD pack can have these three entries made again with `assets.repair` (its `list`) once it has
the current converter and upscaler.

## 12. One combined pack

Instead of overlays beside the HD pack, the game folder can hold one `textures_hd.ofpak` built from
the HRT set. It takes, for each texture:

1. HRT's picture where HRT has one (the ground, the interface sheets and everything else);
2. else the picture of an HD pack you already have, if the game would draw it;
3. else nothing, and the game draws the original picture.

**Left out of your HD pack** because nothing in the game asks the HD tier for them, so the picture on
screen is the same with or without them: the low-detail ground levels of a ground that has its own
file, font sheets, water frames, sky layers, the cube maps, effect pictures and editor placeholder
art. Also left out: pictures no different from a plain enlargement of the original (flat sheets and
masks; ground levels are exempt), and interface sheets whose transparency differs from the original (the interface refuses them).
Where HRT's version of such a sheet is refused, your pack's version is used if it passes.

Measured on the HRT x2 set and the placed HD pack:

| in the combined pack | pictures | size |
|---|---|---|
| HRT's, copied from the packs of 4, 9 and 10 | 2,748 | 3,476 MB |
| HRT's cut-outs, converted again from the set | 1,409 | 1,316 MB |
| your HD pack's, where HRT has none | 276 (240 interface sheets, 12 ground levels, 8 check marks, 16 others) | 75 MB |
| **the file** | **4,433** | **4,868,636,615 bytes (4.87 GB)** |

The HD pack with the HRT overlays beside it was 8.87 GB (9.13 GB with the ground pack).

| left out of your HD pack | pictures | size |
|---|---|---|
| ground levels of a ground that has its own file | 239 | 63 MB |
| font sheets | 75 | 7 MB |
| water frames | 64 | 1 MB |
| editor art | 40 | under 1 MB |
| sky layers | 11 | 2 MB |
| effect pictures | 11 | under 1 MB |
| no different from a plain enlargement of the original | 26 | under 1 MB |
| interface sheets the interface refuses | 4 | under 1 MB |
| cube maps | 2 | under 1 MB |

All the left-out pictures together are about 74 MB, so what makes the pack small is that HRT's
pictures replace yours instead of lying beside them.

The combined pack needs a game build that draws the near ground from the ground's own file (newer
than 0.2.1): an older one finds most ground levels gone and draws the original ground.

**The setup does this for you** (Textures row, see [INSTALL.md](INSTALL.md)). By hand:

```
sfkit command call pack.hrt --params "{\"set\":\"HRT x2 1.1.1.zip\",\"base\":\"textures_hd.ofpak\",\"out\":\"new/textures_hd.ofpak\"}"
```

`set` is the set as a folder, `.zip`, `.7z` or Workshop `.pak`; its `Optional` folder is not read.
`overlays` (a list) names packs already made from the set (sections 4, 9 and 10): their pictures are
copied without converting them again, except the cut-outs made before the edge clean-up kept the
set's own colours (section 11), which are made again from `set`. `base` fills the gaps and may be
the same file as `out`. The work folder (`<out>.work`) lets a stopped run continue. Every entry is
checked before the new file takes the old one's name. `"plan": true` only reports what it would do.

Each entry of `textures_hd/manifest.json` says where its picture comes from: `origin` `hrt` or `set`
for the set, `own` for the HD pack.

**Sharing.** HRT's own upscale is the work of OpenForce's maintainer, but HRT 1.1.1 is not only that
work: by default it carries Goldfinch's "Spellforce Re-Texturing Project" art for many player and
player-unit textures (the vanilla upscales are only in its `Optional/` folder), and the 95
`landscape_island_*d` maps at 2048 px in `products/HRT x2` and `HRT x4` are Korahan's "HD Textures -
Terrain" art, not HRT's own 1024 px 1.1.1 grounds. A public pack that keeps those pictures needs
Goldfinch's and Korahan's permission, or our own upscale in those places. Like every HD pack it
holds pictures made from the game's art, so it only works with a player's own copy of the game.
