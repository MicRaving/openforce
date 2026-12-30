# MODDING-COMPAT: do OpenForce mods work in the original SpellForce 1.66?

Scope: what the OpenForce editor and mod loader produce, run in the **original** SpellForce:
Platinum Edition v1.66, without and with SFSF 5.0.2-RC.

**Evidence status.** Verdicts come from reading the original's loaders (decompiled, addresses
given), SFSF's source (`..\game_data\mods\src`, file named) and our writers (`apps/editor`,
`crates/sf-mod`). "Works" therefore means *the format matches what the loader reads*, **except**
where a row says **loaded in the original**: those were seen in retail v1.66, without SFSF, on
2026-11-27 with the export of section 4 (what was and was not seen is in section 5). Tags:
`[decomp]` read in the exe, `[SFSF]` read in SFSF's source, `[ours]` our code or spec,
`[retail]` loaded in the original, `[imported]` earlier evidence not measured again.

## Short answer

* **Usable as files, by hand:** edited maps, shadowing Lua scripts that use only original calls
  (including the quest, dialog and cutscene editors' output), the `script/sql_*.lua` and effect
  library copies, UI skin replacements, and imported models with their DDS pictures. None of them
  load from our package; each has to be unpacked into the original's folder layout.
* **Usable through the export (section 4):** the folder layout, DDS/WAV conversions, a whole
  `GameData.cff` with the data edits, and an SFSF stub. The exported `GameData.cff`, edited map
  and shadowing script were **loaded in the original** (section 5).
* **Not usable as shipped:** every **GameData edit** without that export (a mod carries only
  `data/<chunk>.json`), the **`.ofpak` package**, `sfmod.json` / `mods.json`, our Lua APIs (`SFSF`,
  `Events`), imported **KTX2 textures** and most non-MP3/WAV sounds.
* **Not possible without native code:** new spell behaviour (SFSF + a compiled `.sfm`), and new
  playable races (the race tables are in the exe).
* **SFSF is not a shortcut for our Lua.** SFSF has no Lua API [SFSF: no Lua binding in `src/`]. It
  adds C++ plugins and three data folders (campaigns, screens, building JSON), and its framework
  targets the Steam **beta** branch (SFSF `README.md`, Requirements).

Severity: **Blocker** = that part does not load or does nothing. **High** = it loads, but content is
silently missing or wrong. **Medium** = it works with a difference. **Low** = cosmetic or only an
inconvenience.

## 1. Breaking changes and differences

### 1.1 Packaging and loading

| # | what | original / original + SFSF | why | severity | mitigation | cost |
|---|---|---|---|---|---|---|
| P1 | `<id>-<version>.ofpak` | both: not read | our `OFPACK` container with zstd entries [ours] | Blocker | **built (section 4)**: the folder export lays the saved mod folder out under the original's relative paths (a package is unpacked first). A loose `data\GameData.cff`, map and `script\` file were read from those paths **[retail]**. | S |
| P2 | `sfmod.json`, `mods.json` (load order, `depends`, `load_after`, conflict report, `options`, `claims`) | both: ignored | the original declares mods in `mod\config.des` (`NumOfMods`, and per mod `Location`, `AssetsSize`, `AssetsMD5`, `DataSize`), mounts each mod's `assets.pak` through the pak loader and loads each installed mod's database after GameData (the mod-database loader) [decomp] | High | doc note; the folder export (P1) relies on loose files, which override the paks [imported, `MODS.md` 2]. Writing `config.des` + `assets.pak` needs a PAK writer (we have none) and the file's exact syntax (not read). | M-L (skip) |
| P3 | two mods that ship the same file (`script/sql_*.lua`, `object/object_effect_tests.lua`, a map script) | both: loose files cannot merge; one copy exists | we resolve it by load order and report it; a loose folder has no load order | High | **built**: the export refuses (writes nothing) when two files, or two mods exported into one folder, would write one path with other content | S |
| P4 | `addons`, `scripts` (a mod's own entry scripts), `Mods.<id>.<key>` options | both: never run | only our loader runs them (`MODS.md` 4a, 4b) [ours] | Blocker for those scripts | validator rule: "runs only in OpenForce" | S |
| P5 | `tuning.conf`, `ui/layout/<screen>.json` | both: ignored | ours (`MODS.md` 6, 10) | Medium | doc note; validator rule | S |

### 1.2 GameData (`GameData.cff`)

| # | what | original | why | severity | mitigation | cost |
|---|---|---|---|---|---|---|
| D1 | every Data, Spells, Factions and building edit, "Duplicate as new", per-unit stat copies, new text | both: **nothing changes** | the editor writes `data/<chunk>.json` overlays only (`apps/editor/src/dbedit/overlay.rs`); no crate writes a `.cff` | Blocker | **built**: the GameData part merges the mod's overlays over the player's database and writes a full `data\GameData.cff` (only the changed chunks' payloads replaced, `sf_data::cff_write`; no edit gives the input byte for byte). **Loaded in the original [retail]**: a renamed text (28331) showed on the main menu and a renamed NPC string (6599) was in the game's memory; the exe opened `data\gamedata.cff`. The result contains the original game data, so it is for the author's own install and **must never be shared**. | M |
| D2 | a mod database (delta `.cff`) instead of a full replacement | the original's mod-database loader opens only chunks 2002-2006, 2013-2017, 2024, 2029, 2040-2042, 2047, 2048, 2052-2054, 2061, 2062, 2065, 2067, 2072, each in one fixed version (the table in `crates/sf-mod/src/loader.rs`) [decomp] | **Ignored:** 2001, 2012 item pictures, 2018, 2032, 2039, 2022 races, 2023 relations, **2025 unit equipment, 2026 unit spells**, 2028 training costs, **2030 building outlines, 2031 building costs**, 2036 upgrades, 2044 goods, 2049 heads, **2050 objects**, 2051 NPCs, 2055-2059, 2063 weapon types, 2064. **2029 buildings is read**, but its outlines and costs are not. | High | **built**: `sf_mod::original::check` opens every `.cff` the mod ships (`cff_rules`) and lists each chunk the mod loader never opens, and each chunk it opens at another version, by id and field-spec name (rule D2); a file that holds the player's whole chunk set is reported as a whole database instead (the D1 replacement). The JSON overlays get the same list per chunk. | S (rule) |
| D3 | per-unit stat copies and "Duplicate as new" units, through a delta `.cff` | the copy loads without its equipment and spells | it relies on 2025/2026 row sets (D2) | High | covered by D1/D2 | - |
| D4 | merge precedence | our per-field and `row_sets` merge is **ours** (`MODS.md` 3) | the original inserts whole records per key | Medium | D1 avoids it, since it writes our merged result | - |

### 1.3 Maps

| # | what | original | why | severity | mitigation | cost |
|---|---|---|---|---|---|---|
| M1 | edited `.map` (heights, tiles, water, starting buildings, placements, climate, minimap) | **loaded in the original** for brush heights and placed units; the rest should load | same v3 container; untouched chunks are byte-identical; an edited or added chunk uses the record layouts read from the original's loader and corpus [ours]. **[retail]**: an exported Greyfell with a brush-raised hill beside the start and editor-placed cows loaded in a new campaign; the hill and a cow showed, and no `.map` error was logged. A saved edit changes **only** the cells it names: a corpus test (`crates/sf-map/tests/map_writer.rs`, `a_brush_of_cells_changes_only_its_own_cells`) edits a disc of cells and asserts the saved height field differs exactly in that disc, each touched row chunk differs only in those cells' words, and every other chunk is byte-identical; measured on the test map, 109 (steep stroke) and 193 (gentle stroke) cells, all inside the stroke. Tiles, water, buildings, climate and the minimap were not tested. | Low (heights and units proven) | - | - |
| M2 | where the map is saved: `<mod>\maps\<name>_edited.map` | not found | the engine opens `map\<folder>\<name>.map` (named by GameData 2052, or SFSF's campaign manifest) | Blocker as saved | **built**: the folder export writes it to the one original map of that name (`maps\000_Greyfell_edited.map` -> `map\campaign\000_Greyfell.map`) and refuses an unknown or ambiguous name. The original opened that path **[retail]**. | S |
| M3 | a map using new unit, building or object ids, or text | the ids are unknown without D1 | the map stores ids only | High | validator rule: ids that exist only in the mod's overlays | S |
| M4 | a monument object of kind `0x400..=0x4FF` (the 8th and later race) | the `0x1E` special-object loader accepts only `0x301` and `0x303..=0x309` [ours, from the loader's range check] | the range is our extension | High | validator rule | S |
| M5 | `.sfmap` project files | not a game file | export `.map` | - | doc note | - |

### 1.4 Scripts, quests, dialogs, cutscenes

| # | what | original / + SFSF | why | severity | mitigation | cost |
|---|---|---|---|---|---|---|
| S1 | quest, dialog, portal-lock and cutscene output | should work | every call these writers emit exists in the official Lua or in the exe's names (checked for the 21 call names in `campaign/{quest,progress,dialog,edit}.rs` and `cinematic/writer.rs`); our metadata is in `--` comments (`-- @openforce-quests`, `-- @openforce-lock`) | Low (unverified) | retail smoke test | S |
| S2 | script overrides made in the Scripts tab | should work if written in Lua 4.0 (a loose `script\GdsVariables.lua` overriding the PAK copy **ran** [retail]) | the editor's **Check** uses our parser, not the original's | Low-Medium | doc note | - |
| S3 | a `--!lua55` file | syntax error | the original runs Lua 4.0 | Blocker for that script | validator rule: refuse in the original export | S |
| S4 | `SFSF.*` or `Events.*` in a script the original does load (a shadowing map or platform script) | both: `attempt to index global 'SFSF' (a nil value)`; the rest of that script load fails | OpenForce globals; SFSF has no Lua | High | **built** (check rule S4). **Seen in the original [retail]**: the exported script printed its line, then `error: attempt to index global `SFSF' (a nil value)` (also in `GdsLog.txt`), and its next line never ran. Guard with `if SFSF then ... end`. | S |
| S5 | `kGdSpellLine*`, `kGdJob*` constants | **work in both** | they are the original's: 241 lines and 155 figure jobs registered by the engine's constant table; our `engine_consts.rs` matches all 704 constants of that function (checked name by name) [decomp] | - | - | - |
| S6 | `require('util')` in a `--!lua55` mod script | `attempt to call global 'require' (a nil value)` - Lua 4.0 has no `require` | OpenForce only: the script host resolves it | Low | doc note | - |

`require` (available to 5.5 scripts only) reads the mod's **own** files: from `script/mymod/main.lua`,
`require('util')` loads `script/mymod/util.lua` (or `script/mymod/util/init.lua`), relative to the
requiring file. `..`, absolute paths and another mod's folder are refused, and `package.loaded` is
keyed by the resolved path, so two mods may both ship a `util`. An unmarked module runs with the
caller's dialect (5.5); a module with the `--!lua50` marker runs as Lua 5.0. Example:

```
--!lua55
-- script/mymod/main.lua (the marker must be the first thing in the file)
local util = require('util')
util.hello()

-- script/mymod/util.lua
local M = {}
function M.hello() print('hello from util') end
return M
```

### 1.5 Spells (new lines, borrowed jobs, behaviour)

| # | what | original | original + SFSF | severity | mitigation | cost |
|---|---|---|---|---|---|---|
| L1 | a new spell line (rows in 2002/2054) | stored, **never processed**: AddSpell's switch names no job, so the slot has job 0 (mana and recast are still the row's) [decomp] | SFSF replaces AddSpell (`sf_spelltype_hook.c`); an unregistered line gets `default_handler`, which does nothing, so also inert | Blocker | validator rule: "line N has no job in the original" | S |
| L2 | `Spells.Register(line, { job = id })` | nothing | the same effect needs a compiled `.sfm`: `registerSpell(line)` + `linkTypeHandler` with a function that sets `spell_job = id` (and initialises the job's xdata keys) [SFSF] | Blocker without SFSF; Medium with a port | **built and compiled** (section 4): an SFSF C++ stub from the mod's `job =` registrations and building JSON. **Loaded by SFSF [retail]**: the compiled stub (i386 DLL; SFSF's headers use GCC attributes, so clang targeting `i686-pc-windows-msvc` built it and cl.exe refuses them) came up as `| - [Initialized Mod: oforigtest (Ver. 0.1.0)]`, its line went through the spell registration phase (`| - Starting Registration for [oforigtest by ]`), and its building was registered (B1). The author still builds it with MinGW x86. | S-M |
| L3 | `on_type`/`on_tick`/`on_end`/`on_hit`/`on_damage`/`enchant_chance`/`ai` handlers | nothing | needs a hand port to C++. `sfkit sfsf-port` only goes C++ -> Lua. Semantic differences of our Lua: `SFSF-PORTING.md` 4 (queued writes, one on-hit point, the mod's own RNG) | Blocker | doc note | - |
| L4 | `Events.On`, `SFSF.Figure.Teleport`, `SFSF.Monuments`, `SFSF.Player.*` | nothing | ours; the C++ equivalents are engine calls by address | Blocker | doc note | - |
| L5 | a level ladder of rows on one line | works as ours does for rows that put the level in the first requirement | `getLeveledSpellID`; our own ladder rule is still open | Low | doc note | - |
| L6 | **vanilla** lines under SFSF, with or without our mods | n/a | SFSF 5.0.2-RC's own AddSpell replacement does not match the exe on 9 of 227 lines it registers: line 72 gets job 72 (`confuse_handler` writes the line number; exe: 62), line 87 job 16 (`0x10`; exe: 10), lines 135/138 get 88/87 (exe: 87/88), lines 223 and 225-228 get SFSF's own job 167 (exe: 73, Aura). The other 218 agree; line 85 is not registered (Holy Might uses `default_handler`; exe: 7). [decomp + `sf_spelltype_handlers.cpp`; not observed in game] | Medium | doc note; report it to SFSF's authors | - |

### 1.6 Buildings, campaigns, screens (the SFSF data folders)

| # | what | original | original + SFSF | severity | mitigation | cost |
|---|---|---|---|---|---|---|
| B1 | `sfsf/<mod>/buildings/<name>.json` | ignored | **not loaded on its own**: a `.sfm` must call `registerBuilding` + `linkBuildingJSON` (`sf_building_loader.c`, `sf_mod_registry.cpp`). We load it from data alone, and require the folder to be the `sfmod.json` id (SFSF: the `.sfm`'s mod id). | Blocker without a stub | the SFSF stub export (L2) registers them too. **Seen [retail]**: `oforigtest has successfully registered the [watch] building to the game using ID [222]` (SFSF's own log), so the JSON was found at `sfsf\<mod id>\buildings\` and parsed; the text rows `name_id`/`description_id` need D1 | S |
| B2 | building JSON limits | - | SFSF **silently truncates** to 5 outlines, 255 points and 5 resource lines (`sf_building_loader.h`). Our reader uses the same bounds and **refuses** a file over one with the field named, so a file that loads here loads unchanged under SFSF. | Low | - | - |
| C1 | custom campaign `campaign.json` at the mod root (what the Campaign tab writes) | no custom campaigns at all | SFSF reads only `sfsf\campaigns\*.json` under the game folder, and the maps at `map\<campaign_folder>\<start_map>.map`; the fields are SFSF's, with the same limits (16 campaigns, reserved folders, avatar types 8..=23) [SFSF `sf_campaign_module.c`] | Blocker without SFSF; Low with a copy | folder export writes it to `sfsf\campaigns\<id>.json` and the maps to `map\<folder>\`. **Not tested: the installed SFSF 5.0.2-RC has no campaign module.** Its log jumps from `Configuration Phase End` straight to `Mod Loading Phase Start` (no `Core Module Phase`), it never reads `sfsf\campaigns`, and a run with an exported manifest registered no campaign and had its name in no memory. The module is in SFSF's source tree and CHANGELOG, i.e. in a build newer than the installed one, and only such a build can be tested. | S |
| C2 | the starter kit of a custom campaign | SFSF replaces the whole `.des` | we apply the kit's `[Plans]`, `[Creo][Runeboard]`, `[Equipment]` (worn over the school kit's) and `[Spells]` | Low (whether SFSF clears the school kit first is not known) | - | - |
| C3 | `sfsf/screens.json` | ignored | works (`.msb` under `mesh\` + a `.dds` of the same name) | Low: our game validates it but does not draw it yet | - | - |

### 1.7 New factions

| # | what | original / + SFSF | why | severity | mitigation | cost |
|---|---|---|---|---|---|---|
| F1 | a race made with **New faction** | not playable | the headquarters per race, the monument's race and the rune-race numbering are **in the exe**; chunk 2037 is ours and the original never reads it (2027 is the original's own 5-byte unit-action chunk) [decomp] | Blocker | none without patching the exe (SFSF has no race API) -> doc note and validator error | S (rule) |
| F2 | its rows (2022/2023/2028/2029/2031/2036) | need D1; a delta `.cff` drops all but 2029 (D2) | - | Blocker | D1 for the units and buildings as *data* | - |
| F3 | monument kind: the 7th race takes `0x309` | in the original `0x309` is the **hero monument** (AI and respawn single it out); 8th and later: M4 | engine constants | High | validator rule | S |
| F4 | copied buildings with new ids | the engine's role lookups are by shipped building id | hard-coded (also an open limit here) | Medium | doc note | - |

### 1.8 Assets

| # | what | original | why | severity | mitigation | cost |
|---|---|---|---|---|---|---|
| A1 | imported **texture** (`texture/<name>.ktx2`, BC7) | not found | the original loads `texture/<name>.tga`/`.dds` (D3D9); it knows no KTX2 | Blocker | **built**: the folder export writes `texture\<name>.dds` (format by alpha, with mips). **Drawn by the original [retail]**: the menu's background tile `texture\ui_mainmenu41` replaced by the exported DDS showed as a magenta tile on the left of the main menu, and the engine opened the loose `ui_mainmenu41.dds` where it probes `texture\<name>.dds` (the vanilla run's probe of that name failed). | S |
| A2 | imported **model** (`.msb` + `.bsi`, material pictures as DDS) | should work | the original's own mesh formats [ours]. Unverified in retail. | Low | retail test | - |
| A3 | imported **sound** | `.wav`/`.mp3` plausible; `.aac`, `.ogg`, `.opus`, `.flac` will not | the sound import copies the source container; the exe's file names are `.wav` and `.mp3` only (string table) | Blocker for those formats | **built**: check rule A3; the folder export writes a 16-bit PCM `.wav`. **Read by the original [retail]**: an imported Ogg exported as `sound\ui_default_click.wav` replaced the game's own file of that name (the engine opened the loose WAV, where in a vanilla run it had no loose file and took the PAK copy). Not heard: no audio capture was made. | S |
| A4 | UI skin replacement (same name; TGA or BGRA8 DDS) | should work | `apps/editor/src/uiskin/replace.rs` | Low | - | - |
| A5 | videos in a mod's `videos\` | `.bik` only | we play converted AV1/H.264 | Blocker for modern codecs | doc note | - |
| A6 | HD data (`textures_hd/`, `models_hd/*.glb`, `audio/*.opus`, packs converted by the setup) | ignored | ours | Blocker for the HD part only | export the SD originals the mod had | - |
| A7 | particle effects (a block appended to the mod's `object/object_effect_tests.lua`) | should work | original calls only; verified by loading in **our** effect host only | Low | retail test | - |
| A8 | mesh and cue names (`script/sql_*.lua`, `object/object_effect_register.lua` copies) | should work | text Lua shadowing the bytecode; see P3 | Low | - | - |

### 1.9 Saved games

The quest-book editor patches only chunk `0x0812` of a save and copies every other byte
(`apps/editor/src/savegame/book.rs`), so an original save stays in its format. Saves **made by
OpenForce** with mods on were not checked against the original (OpenForce adds an extras image when
the rules or mod set are not the default; `MODS.md` 6.2). Open.

## 2. Which mitigations are cheap

Cheap (S), in the order that helps most:

1. **A "Works in the original?" check in the Problems service** (off by default, a switch in
   Check mod). Every rule uses a table we already have: D2 chunk list, L1 (`spells::spell_job` is
   0 for the line), M2/M3/M4, F1/F3 (race or monument kind), A1/A3 file types, S3/S4 (text
   search), P4/P5 (manifest keys, our folders), B2.
2. **A folder export** for the original: unpack the package to original paths, move maps to
   `map\...`, copy the campaign manifest to `sfsf\campaigns\`, list collisions (P1, P3, M2, C1).
3. **DDS / WAV output** for imports in that export (A1, A3).
4. A short modder page: "to also run in the original, use only maps, original Lua, DDS, MSB and
   MP3/WAV".

Medium: **GameData.cff export** (D1). It is the most valuable single item, because without it no data
edit reaches the original, but its output must stay on the author's machine. **SFSF stub export**
for `job =` lines and building JSON (L2, B1).

Not worth it: a PAK writer and `mod\config.des` (P2), running our Lua in the original (L3/L4: it
would be a new native plugin), new playable races (F1: needs an exe patch).

Order if you want compatibility: check (1) -> folder export (2, 3) -> GameData export ->
SFSF stub. A retail load test of an exported map, script and `GameData.cff` (a private copy of
the original, driven by a test rig) should come before any "works" claim.

## 3. The modder's request: vanilla jobs as globals, or a `getJob` API

> "Have vanilla jobs exported as enum/globals, just like OG spellforce does with spellLines OR have
> a getJob API to get exact numbers."

**What the original exposes** [decomp]: Lua number globals for the 241 spell lines
(`kGdSpellLine*`), the 155 **figure** jobs (`kGdJob*`, e.g. `kGdJobCast`), effects, buildings,
goods and more. The image has **no `kGdSpellJob*` string** and registers no spell job. A spell job
is an internal number that `AddSpell` writes into the spell slot from a hard-coded
switch on the line. The ids are fixed in 1.66 (it is the only build we target), but they are not
data and the engine never names them.

**What SFSF does:** a C enum `GdSpellJob` (1..167, with placeholders `Job0x35`, `Job0x36`,
`Unknown2_0x7d`) in `sf_general_structures.h`. The names are SFSF's own. SFSF has no Lua, so there
is no Lua name to be compatible with.

**What we had:** `SFSF.Spells.Register(line, { job = id })`, where the
modder typed the number.

**Decision: implemented the `getJob` form, refused the globals.**

* `SFSF.Spells.GetJob(line)` returns the exe's job for a vanilla line, or 0. Together with the
  original's own constants it reads naturally:
  `job = SFSF.Spells.GetJob(kGdSpellLinePain)` (14). It reads the same table the simulation uses
  (`sf_game::spells::spell_job`), so it cannot drift. All 228 lines of that table match the
  decompiled switch case for case, with no line missing on either side.
* `kGdSpellJob*` globals would need **names the original does not have**. Copying SFSF's enum would
  bring in its placeholders, and a name would suggest one job per spell, while many lines share a
  job (Fire Burst: lines 1, 159, 234; job 73: 25 aura lines). The line is the name a modder knows.
* Compatibility: neither form exists in the original or in SFSF's C++ side, and nothing collides
  (`SFSF` is our global). An SFSF C++ port still writes the number; the stub export of L2 would
  write it from the registration.

Limits: `GetJob` reports the **vanilla** table, not a mod's own `Register`. A line with no vanilla
job gives 0, and `job = 0` is refused with an error, which is intended. The `kGdJob*` constants
are **figure** jobs, not spell jobs; don't pass them as `job =`.

## 4. The export for the original (polish21/modexport21)

Editor: **Export for the original SpellForce...** (project menu, or Ctrl+K), over
`sf_mod::original`. **Check mod** has a switch, **Works in the original?** (in the Problems dock
and the export window), whose findings carry the row ids above (source "original").

| part | what it writes | rows |
|---|---|---|
| game files | the saved mod folder under the original's paths; maps renamed to their original path; `campaign.json` to `sfsf\campaigns\<id>.json`; what only OpenForce reads is left out and named; `--!lua55` scripts are refused | P1, P2, P4, P5, M2, M5, C1, S3, A5, A6 |
| DDS and WAV | KTX2 pictures as DDS, AAC/Ogg/Opus/FLAC sounds as 16-bit WAV | A1, A3 |
| `data\GameData.cff` | the player's database with this mod's `data/*.json` merged (the game's own merge); chunks the original lacks (2037) left out and named | D1, F2 |
| SFSF stub | `sfsf_stub\<id>.cpp`: a type handler per `job =` registration (the job number and the initial keys SFSF's own handler of that job clears), `registerBuilding` + `linkBuildingJSON` per `sfsf/<id>/buildings/*.json`; registrations with handlers, or whose line or job the text does not show, are listed for a hand port. **Not compiled or tested against SFSF.** | L2, L3, B1, B2 |

Safety: everything is planned first; a colliding path (P3) writes nothing. The folder must be
empty or an earlier export's (marker `openforce-export.json`, which also lets a re-export replace
or remove only what it wrote and what is unchanged). It is never the mod folder or the game folder
(or a folder holding either), nor inside a source checkout outside its `target\`. `GameData.cff`
holds game data; the window and the report say it must not be shared or put into the mod.

The check decides D1, D2, L1, M2, M3, M4, F1, F3, A1, A3, S3, S4, P4, P5 and B2; without the
game database the id rules (L1, F1, M3) say they did not run.

## 5. The retail load test (2026-11-27)

Setup: a private copy of the golden v1.66 exe under `target\origtest\game` (real
copies of `data\`, `map\`, `texture\`, `script\`; read-only junctions for `pak\`, `miles\`,
`videos\`; no SFSF), with the editor's export copied over it. The game was driven from inside its
own process with Frida (DirectInput and window messages injected there), so the desktop got no
input. The fixture mod was made with the editor (height brush, unit placement, save); its text
and level edits were written as `data/*.json` (the scripted editor has no field-edit step).

| seen | evidence |
|---|---|
| the exported `GameData.cff` loads | the exe opened `data\gamedata.cff`; the main menu button of text 28331 read **OPENFORCE EXPORT**; both exported strings were in the game's memory; no database error |
| the exported map loads | `AppMenu::StartGame platform loaded`; the exe opened `map\campaign\000_greyfell.map`; a new campaign showed the brush-raised hill and an editor-placed cow walking at the start (the shipped Greyfell has no cow there) |
| the exported loose script runs | `Log.txt`: the script's own line printed |
| S4 | right after it: `error: attempt to index global `SFSF' (a nil value)`, and the line after the use never printed |

Not seen: the DDS picture (`ui_logo*` was not opened before the map), a WAV sound, the level edit
(creature 945), campaign manifests, building JSON, the SFSF stub, and anything with SFSF.

**Note for rig runs:** every start of the original rewrites
`Documents\SpellForce\Log.txt`, and a run can clear `Documents\SpellForce\SAVE\temp\` (its
per-map dumps of the current session). Back both up before a test and restore them.

### The second run (later on 2026-11-27): DDS, WAV, a level, building JSON and the SFSF stub

Same private copy, this time with the install's `sfsf.asi` (loaded by `thq_no_api.dll`, the ASI
loader the retail install carries) and a stub compiled from the editor's export. The fixture's
textures came from KTX2, its sound from Ogg, and one creature's level was changed.

| seen | evidence |
|---|---|
| the exported DDS is **drawn** | `texture\ui_mainmenu41.dds` (from a KTX2 tile) showed as a magenta tile on the main menu (31,521 magenta pixels in the 1280x720 capture, one tile at the left); the engine opened the loose file where it probes `texture\<name>.dds` |
| the exported WAV is **read** | `sound\ui_default_click.wav` (from an Ogg) was opened from the mod's loose file; a vanilla run has no loose file of that name and takes the PAK copy. Not heard: no audio capture |
| a **level** edit reaches the game | creature 1213 (the Messenger) at level 37: the exported 47-byte row was found verbatim in the game's memory (two hits). The hover capture that would show it in a tooltip was not taken: the process ended during that run |
| the **stub** loads | SFSF's log: `| - [Initialized Mod: oforigtest (Ver. 0.1.0)]`, then `| - Starting Registration for [oforigtest by ]` in the spell registration phase |
| its **building JSON** loads | SFSF's log: `oforigtest has successfully registered the [watch] building to the game using ID [222]` |
| a **campaign manifest** | **not read**: the installed `sfsf.asi` has no campaign module (see C1); no campaign was registered |

The stub was compiled with clang 19 (`--target=i686-pc-windows-msvc`, the MSVC headers and
libraries), not MinGW: SFSF's headers use GCC attributes (`__attribute__((packed))`) and fixed
underlying types that MSVC's compiler refuses and clang accepts. The result is an i386 DLL
exporting `InitModule`/`RegisterMod`; SFSF loaded it through `LoadLibrary`.

**The map's heights after the first run.** A test run showed a steep, glitchy mountain in the exported
map. Measured on the file: the saved map differs from the original Greyfell in **only** the cells
the brush visited (109 cells in the first stroke's disc; 193 in a gentler one), each row chunk
differs only in those cells' two-byte words, and every other chunk is byte-identical (units
included, where the cows were added). The mountain was the stroke itself: 14 seconds at strength
1.0 is 400 height units per second (4 world units/s), i.e. ~56 world units over a 6-cell radius — a
cliff the size of a mountain, not a writer defect. A corpus test now pins the rule
(`a_brush_of_cells_changes_only_its_own_cells`).
