# MODS — how mods load here, and what a native plugin cannot do

**Status note.** Mod loading is **implemented and measured** for the data and script halves; the
*mount order* is **imported evidence**, not re-measured here (it was recorded from a separate
assessment of the original's loader and is not trusted beyond what section 2 states). Nothing in
this document is a claim about retail acceptance, and nothing here loads a native `.asi` plugin -
that is a deliberate non-goal (clean-room rule: no third-party engine code; SFSF code may be
adapted with an attribution header, never loaded as an `.asi` plugin).

## 1. What a mod is, here

A mod is a directory (or archive) that shadows or extends the installation:

| part | what it is | what this project does with it |
|---|---|---|
| `assets.pak` (or an asset tree) | mesh/texture/sound archives | mounted through `sf-io`'s VFS in the recorded order |
| `data.cff` or a named `*.cff` | a `GameData`-shaped database | layered over the base database (`crates/sf-mod/src/overlay.rs`) |
| `script/*.lua` | scripts the engine ran on top of the base set | loaded through `sf-lua` after the base scripts, in order |
| `ai/profiles.json` | a race's AI profile: the versioned JSON section its computer seats play (ours; written by the editor's Factions > AI & start tab) | read by `sf_mod::aiprofiles` in load order, a later mod's race entry winning; handed to `sf-ai` as a typed value per seat race. Absent = every race Automatic (today's play) |
| `mod\config.des` | the installation's mod declaration | read for discovery (`NumOfMods`, the mod records) |

The command surface (all three fronts — CLI, control channel, MCP):

```
sfkit command call mods.list    --params '{}'
sfkit command call mods.inspect --params '{"mod_paths":["<mod dir>"],"database":"<mod cff>"}'
sfkit command call mods.mount   --params '{"mod_paths":["<mod dir>"]}'
```

`mods.list` reports the planned mount list (base PAKs first, then each installed mod, then
the loose-tree overlay) with sizes and hashes and states the **evidence status of the order**
it used. `mods.inspect` reports what a chosen mod contributes: the database delta and the
globals its scripts set. Both are read-only on the installation; a report is written only
when the caller asks for one, and only under a run directory.

## 2. The mount order, and why it is exposed as a parameter

The order is `pak\sf0..sf98.pak` ascending, then each installed mod's `<Location>\assets.pak`,
then the loose tree. It was recorded from a separate assessment of the original's loader and has
**not** been re-measured against the original program here. The `order` parameter therefore takes
an explicit value (`recorded`, the default; `inverted`, a diagnostic) and every report carries
`"mount_order_evidence": "imported [RW] … not re-measured against the golden binary by this
project"`. Do not quote the order as verified.

## 3. The database merge rule - the loader set is MEASURED, the identity rule is ours

The original's mod-merge precedence is still unread, and `crates/sf-data` contains no
mod-merge code. The **chunk set a mod may contribute is measured from the original program**
(2026-10-19): its database-mod loader (`Eng_DbLocal_LoadModDatabase`) makes **25 calls** that open
**27 `(id, version)` pairs** - and **none opens 2012, 2025 or 2026**. Those ids are opened
elsewhere (2012 by the UI database proxy, 2025/2026 by the unit table), and neither is reachable
from the mod loader. So a mod chunk the
loader does not open is **ignored and reported**, never composed
(`IgnoredReason::NotInTrain` / `VersionNotOpened`; the table lives in
`crates/sf-mod/src/loader.rs`).

The **identity rule remains ours**, carried verbatim on every report:

> per chunk id: append when the base has no such chunk; otherwise merge records by the chunk's
> declared **first integer field at its own width** (`u8`/`u16`/`u32`), replacing the matching
> record and appending otherwise; append when the key repeats or the first field is not an
> integer.

Measured against the one real mod on this machine (`dwarf_tower_dependency.cff`, 11,226 B, 11
chunks, 90 records) over the base (49 chunks, 249,155 records):

| measure | value |
|---|---|
| merged | **49 chunks / 249,239 records** |
| appended records / replaced records | **84 / 0** |
| ignored chunks / records (not in the loader train) | **3 / 6** (2012 x3, 2025 x2, 2026 x1) |
| touched chunks | **8** (was 11) |
| list-valued chunks appended rather than merged | **2016, 2042** (was 2012, 2016, 2025, 2026, 2042) |
| merged fingerprint (FNV-1a 64 over the canonical dump) | **`ecff6e50572cba78`** (was `4cc64b4079d4cf14`) |

**Identity-field exceptions (measured over all 49 base chunks / 249,155 records).** Five loader
chunks start with a non-`u16` key - `2048`, `2062`, `2072` (`u8`) and `2051`, `2052`, `2061`
(`u32`) - so the width is read, not assumed; ten loader chunks have **repeating** keys (`2006,
2014, 2016, 2017, 2040, 2042, 2047, 2062, 2065, 2067`), which is why the uniqueness guard is
load-bearing rather than an exception table; and `2016` has a second key (a 50-byte handle at
offset 4) that is recorded but **inert** (39,078 distinct `TextID` and 39,078 distinct
`(TextID, handle)`). **Correction to the recorded reading:** `0x07DE` `item_spells` is keyed by a
**`u16` at 0**, not a `u32` (the loader reads a 16-bit key and compares it as one). **Vindication:** the
mod's 59 `2042` rows all name merchant 121 (an existing key), and the engine stores
`map<u16, vector<row>>`, so all 59 survive - **append, not replace-first**, is the engine's
behaviour there. No per-chunk exception table is needed for the shipped data.

**Restated limits:** the `0x07E0` language filter is not modelled (the mod's 18 text rows are 3
per language 0-5; we keep all 18), and the descriptor **subtype** gate is not implementable
without an `sf-data` field (all 27 opens pass subtype 0, as measured).

## 3a. The shared loader the editor and the game use - **ours**

The editor (`docs/EDITOR-GUIDE.md`) and the game share one loader on top of the above.
Its formats are **ours**; the engine's `mod\config.des` and the binary `data.cff` path above are
unchanged and still what the original game reads.

| file | where | what |
|---|---|---|
| `mods.json` | mount root (the folder with `pak\` and `mod\`) | the player's mods **in load order**, `{ "mods": [{ "id", "path", "enabled"? }] }`. Later mods override earlier ones. It is merged with the `mods/` folder (next row): a mod there that the list does not name loads switched on, and one id has exactly one source. |
| `sfmod.json` | each mod folder | `id` (required, plain name), `name`, `version` (`1.2.3`), `depends` (`["id"]` or `[{ "id", "min_version" }]`), `load_after`, `author`, `description`, `licence`. A folder without one still loads (version 0, no dependencies). |
| `data/<chunk id>.json` | each mod folder | text overlay: `{ "rows": [{ "key", "fields": { "<field name>": value } }] }`, merged over the baseline (install → corpus/curated) **per row, per field**, in load order. A field a later mod names replaces the earlier value; a field it does not name keeps it; a row the baseline lacks is appended. A chunk where one key owns several rows (a unit's spells, equipment and loot; an item's effects; a building's costs; a spell line's effects) also accepts `{ "row_sets": [{ "key", "rows": [{ "fields": {…} }] }] }`: the key's rows are **replaced as a set** in the listed order, an empty `rows` removes them, a field a set row does not name is **zero** (the set replaces the rows, it does not patch them - the editor writes every field), and a row may leave out the identity field (or repeat the set's key). `rows` applies first, then `row_sets`; one file may not address the same key both ways. A third form, `{ "append_rows": [{ "key", "fields" }] }`, adds one record after the key's last (a merchant's stock) and restates none of the others; it applies last (the editor refuses to edit a file that has it). Fixed-row forms are refused for the variable-length outline chunks 2030/2057; those use `outline_sets` below. A row set conflicts with any other writer of its key. A `Str` field's value may instead of a string be an object naming a row of the install's text table - `{"install_text": <id>}`, with an optional `"language"` (whose text of that row to take when it is not the overlay row's own `Language`), an optional `"prefix"`/`"suffix"` (the mod's own words around the resolved text) and an optional `"lower_first": true` (ours: the Polish scroll pattern lower-cases the name) - resolved **when the overlay is applied, against the baseline's text table**, never against an earlier mod's change of it, and encoded in the overlay row's own language like a literal; a language the install lacks reads the row's English text, then German, then any it has; a row the install lacks is an error naming mod, file, row and field. Old files with literal strings read exactly as before. |
| `data/2030.json`, `data/2057.json` | each mod folder | complete outline replacement: `{ "outline_sets": [{ "key", "rows": [{ "fields": { "OutlineID", "bCastShadow"? }, "points": [[x,y],…] }] }] }`. `Count` is derived from `points`; outline ids are 1..=5, each polygon has 3..=255 signed 16-bit points, and duplicate ids are refused. An empty `rows` removes every outline of the key. The set replaces all variable records of that key in load order, at the first one's position. |

The editor writes `sfmod.json` itself: saving a project (`apps/editor/src/project.rs`) sets `id`,
`name`, `version` and `depends` from the project's fields, atomically, and keeps every other field
a person added by hand (`author`, `licence`, a dependency's `min_version`). A file that is not one
JSON object stops the save and is left as it was.

Validation (`crates/sf-mod/src/loadorder.rs`, each a typed error naming the mods): duplicate id,
unknown id (the folder's manifest declares another id, or is unreadable), missing dependency,
dependency order (a dependency or `load_after` entry listed after its dependent), dependency
version (`min_version`), and a dependency cycle. A list with any error does not load.

**The mods folder is part of the set** (`sf_mod::Inventory`, `crates/sf-mod/src/inventory.rs`): every `mods/<name>/` with an `sfmod.json` and every `mods/<id>.ofpak` that opens
is a mod, listed or not - a freshly published package or an unpacked folder loads at the next
start without an entry. One mod id has **exactly one source** (a mod never loads twice): a
converted source beats a legacy folder, then a folder
beats a package, a present source beats a missing one, a listed one beats an unlisted one, then
the first path wins; the others are named in the notes and not mounted. The winner keeps the
player's switch (`enabled` of the id's entry). An overhaul or campaign folder is the menu's, not a
mod of the list. A folder without a manifest is ignored
(the note is written once per process) - unless it is a legacy mod:

**Legacy (unconverted) mods** (`sf_mod::legacy`): a folder of the original's layout, with no
`sfmod.json`, is recognised by what it holds and described in memory. The wrapper folder an
archive ships with is stripped; a `data/GameData.cff` or replaced campaign maps make it an
overhaul (a game variant), `campaign.json` a campaign, only maps a map pack, and any other game
folder (textures, meshes, scripts, sounds) an overlay that loads like an unlisted mod. Its id
and version come from the folder's title through `sf_mod::legacy::canonical_id` (the same
function the setup's importer uses), so 3.0 and 4.0 of one mod - and its converted package -
are one id, and one source of it loads (the converted one first, then the higher version). The
copies that lose are named beside the winner in its detail panel ("An unconverted copy in
mods\... is not used: this converted one is."), never as an error of the list. The
walk reads file names only and is bounded. Nothing is ever written into the player's folder.

The conflict report (`ConflictReport` / `RowConflict`) lists every row more than one enabled mod
writes: the mods in load order, the winner (the last), and the fields the winner's value replaced.
It is a plain structure; no UI is built on it yet.

### 3a.1 The runtime entry the game calls

One value turns those files into a run's content: `sf_mod::ModSet`
(`crates/sf-mod/src/runtime.rs`). It is resolved once where a load begins, from the **mount root**
— `OPENFORCE_MODS_ROOT` when it is set and non-empty, else the install (`sf_mod::mods_root`, the
same rule the tuning layer reads).

| call | what it does |
|---|---|
| `ModSet::resolve(mount_root) -> ModSet` | plan `mods.json` merged with the `mods/` folder (`sf_mod::Inventory`; load order, validation). **Never fails**: a list that does not load is the empty set with every problem in `notes()`; with no list the folder's mods still load. |
| `is_empty()`, `ids()`, `notes()` | the set's state; `notes()` is what an author or the run log should show (a disabled entry, a shadowed copy, a folder with no manifest, an invalid list). An absent list says nothing when the folder is empty too. |
| `hash()` | the stable **mod-set hash**: FNV-1a 64 over id, load-order position, version and the folder's file hash (relative path, size, bytes) of every mod, in load order. The folder's location is not part of it. The empty string is the empty set's hash. **Computed on demand** (a save, the options page, `sfkit`): for a package it comes from the index's `stream` line, so it costs no entry read; a package made before that line is read once per process. The boot does not compute it. |
| `load_database(cff)` | `GameData.cff` with every mod's `data/<chunk>.json` and SFSF building JSON folded in (the merge rule above). The empty set returns exactly `sf_data::Database::load(cff)`. |
| `sfsf_screens()`, `sfsf_warnings()`, `sfsf_campaign_roots()` | the read-only SFSF folder hand-off: validated loading-screen entries in load order, unknown-format/native-plugin warnings, and the folder mods whose `sfsf/campaigns/` the campaign screen scans. |
| `mount(vfs)` | mounts each mod's `assets.pak` and then its loose tree (`script/`, `texture/`, `sound/`, …) **after** what is already mounted, in load order — the later mount wins, so a mod's `script/<path>.lua` shadows the base copy. The empty set mounts nothing. Returns the problems worth logging, and **every file two mods' mounts both carry, by name**: `mods: second package serves texture/ui_frame.tga from first package (the later mount wins)` (a count line follows when the sample is bounded). |

The game uses the set for every `GameData.cff` load and every VFS the paks are mounted into
(`apps/openforce/src/play/world.rs`, `apps/openforce/src/shell/audio.rs`; the UI art goes through
the same pak mount), and the Custom Campaigns screen asks `sfsf_campaign_roots()` for enabled
folder mods. The mods in load order are printed once per game start on stderr when the set is not
empty; the mod-set hash is not: hashing a package reads its entries unless its index carries the
`stream` line, and a start must not read a package's payload.

The editor's Play writes a scratch mount root — `<temp>/openforce-play-mounts/<mod id>/mods.json`
naming the project's folder by absolute path — and starts the game with `OPENFORCE_MODS_ROOT`
pointing at it (`apps/editor/src/terrain/play.rs`), so a project plays with its own database
overlays and assets without touching the install.

## 4. Mod scripts

A mod's scripts load through `sf-lua` **after** the base scripts, so a mod's copy of a path
shadows the base copy. Measured on this machine: `script/conuserinit.lua` resolves to the
workshop mod's copy (1,856,209 B of source), shadows the base file, runs, and contributes
exactly two globals — `ConStartMenuUserInit` and `OnMainScreenDataUpdate` — both read back by
name. The script surface a mod may call is the project's script API (`crates/sf-script`); a
name the engine had that we have not bound yet fails **loudly** ("not bound yet: …"), never
silently.

**The SFSF Steam bootstrap is skipped, not run.** The workshop
payload's `script/conuserinit.lua` exists to write the framework's native `sfsf.asi` DLL from an
embedded string with Lua 4 `openfile`. OpenForce loads no native code, so `sf-mod::scripts`
detects that script (`is_sfsf_asi_bootstrap`: it opens `sfsf.asi` for writing) and records it as
`status = "skipped_sfsf_asi"` without running it; the framework itself still shows its
"installed" notice in the original game only.

**SFSF data a mod mounts:**

- `sfsf/campaigns/*.json` — read by the existing campaign parser. The Custom Campaigns screen also
  scans each enabled folder mod's own `sfsf/campaigns/`, with that mod folder as the read-only
  payload root.
- `sfsf/screens.json` — one flat JSON object of `map name : loading-screen .msb`. The reader
  validates SFSF's 128-entry/128-byte bounds, `.msb` values and readable map-name lookup, and
  `ModSet::sfsf_screens()` merges entries in load order. The loading screen **draws** the entry:
  `sf_ui::loading::build_with_backdrop` puts the mesh where the campaign picture would be for the
  map being loaded (SFSF's `createSplashScreen` hook), and a mesh the art source does not hold
  falls back to the picture. A mesh is drawn stretched over the screen - the container
  background fills the screen whatever size the mesh is authored at (ours; the shipped pictures are
  canvas-sized and keep the plain draw).
- `sfsf/<mod>/buildings/*.json` — the `<mod>` group must match the mod id; converted at database
  load into chunks 2029/2030/2031, so the normal footprint catalog sees the new building's
  collision outline. The reader checks every field, and the counts are **SFSF's own** (at most
  5 collision outlines, 255 points, 5 resources, a 31-byte resource name); a file over one is
  refused with the field named rather than truncated as SFSF does.
- `sfsf/abilities/`, `sfsf/heroes/`, `sfsf/weapon_types/` — **unknown SFSF format** warnings. SFSF
  5.0.2-RC has no loader for them; OpenForce does not guess a schema. Native `.sfm`/`.asi`
  payloads are reported and never loaded.
- `sfmod.json` `"claims"` — `{"spell_lines": [...], "buildings": [...]}`: the ids whose
  behaviour the mod replaces (a `Spells.Register`/`Buildings.Register` claim declared
  statically, so the mod list can show the replacement before any script runs). Two enabled
  mods claiming one id is a conflict (`loadorder::claim_conflicts`); the later mod in load
  order wins, and the report names everyone.

## 4a. Add-on scripts and the `restored-content` mod

**Add-on scripts** are the one way a mod adds script behaviour **without shadowing** an original file.
`sfmod.json` lists them next to the bool options that switch them:

```json
"options": [ { "key": "fixed-flags", "label": "...", "kind": "bool", "default": 0 } ],
"addons":  [ { "option": "fixed-flags", "platform": 111, "script": "script/p111/restore_flag_aliases.lua" } ]
```

An add-on is a state-machine definition file (`CreateStateMachine` / `BeginDefinition` / rules /
`EndDefinition`, the shape of an npc's script) that runs at a platform's load, after the platform's
own scripts, as a machine of a private npc id (`60000 +` the layer's position in the platform's list
in key order, so switching one layer moves no other layer's id). It sees the platform's flags, quests
and figures and may call any original action. A layer is on when the player's stored option
(`Mods.<id>.<key>`, written by the Mods page) or else the manifest default is non-zero; a layer that is off
runs nothing on a map entered afresh, so the campaign is the original's. The platform's machines are not
edited: an add-on cannot
add a line to an npc that already has a machine (a dialog event goes to the first machine of the npc id).
A load runs the file again after the save's machines (a save and a map dump carry the
machine, not the script): a machine the restored table holds is kept as it is and not built a second
time, and a layer switched on since the save is built then (one switched off keeps its saved machine
until the map is entered afresh). Only the machine is restored, so put a file's load-time work inside
the machine. Code: `sf-mod` `ModAddon` / `ModSet::addon_layers`,
`sf-scriptapi` `ScriptApi::set_addon_scripts` / `run_addon_scripts`,
`apps/openforce/src/shell/loading.rs`.

**The mod** comes with OpenForce, **inside the setup**: its build embeds `assets/mods/restored-content/` (our own
Lua, our own data overlays and a manifest; no game data), and every install writes it into your mods folder as one
package, `<install>/mods/restored-content.ofpak`, listed in `mods.json` **switched on** - with all twelve options off, so
the game is the original byte for byte until you switch parts on in the game's Options > Mods. An entry your install
already has is your choice and is kept as it is (switched on or off, in its place in the load order); a newer version
of the mod replaces the file on the next install and keeps the entry's place and switch; a mod you removed from the Mods
page is not put back by an install (the setup's Mods page, group **Included with OpenForce**, has **Add** for that, and
**Update** for a newer file). The packaged mod does everything the folder did (the add-on script layers, the options page,
the bound `data/wares` overlay): `crates/sf-mod/tests/restored_wares.rs` and the scenarios `restore_wares_pack` and
`restore_traders_pack` prove it. The folder is only the source: `xtask` and the packages carry no `mods-included` folder.
**The layers, in the player's words** (each is a switch on the Mods page, off by default; twelve in all):

| option | what the player gets | platform |
|---|---|---|
| `fixed-flags` | the Shadow Sword obelisks stop re-lighting once the four camps are out | 111 |
| `hirin-epilogue` | after freeing Darius, Hirin in the City of Souls closes Ereon's story and thanks you (500 XP) | 202 |
| `uru-ereon` | after the same, Uru in Kathai answers "So Darius is Ereon's guardian?" | 209 |
| `coldmark-lore` | Skarvig on the Southern Windwalls tells the Coldmark's history during quest 139 | 10 |
| `homunculus-233` <!-- public-words: allow the option is a quest number --> | the Howling Mounds homunculus chain can be finished (quests 233/234, the Dream Thief) | 15 |
| `dwarf-traders` | five dwarf merchants no map places: two on the Southern Windwalls, two at Farlorn's Hope, one on the Wildland Pass | 10, 21, 6 |
| `mage-war` | the quest "Try to defend the mage" appears and ends with your mage's fate | 102 |
| `skerg-path` | the quest "Find a different way into the fortress" appears when Skerg offers his help | 207 |
| `versus-solo` | 22 versus maps can be played alone against the computer from the free game's list (the four whose start labels name no one race stay lobby-only) | free game |
| `restored-wares` | scrolls for 26 cut spells and abilities (Guard, the area curses and blessings, single-target Quickness, Strength, Slowness and others, Shift Life, Riposte, Critical Hits), sixteen unique pieces of equipment and twenty-one hero runes at the merchants that sell their like (a new game; **restart needed**) | all |
| `lost-rewards` | 19 quest rewards the shipped scripts misspell and therefore never pay (37,800 XP in all), once each | 16, 19, 21, 32, 208 |
| `quest-book` | the campaign's last quests show as solved at the ending (in the session's last autosave) | 213 |

**An option can switch a folder of data overlays** (the `restored-wares` row). Besides `addons`, `sfmod.json` may bind a folder
below `data/` to a bool option:

```json
"options":  [ { "key": "restored-wares", "label": "...", "kind": "bool", "default": 0 } ],
"overlays": [ { "option": "restored-wares", "data": "data/wares" } ]
```

The folder holds `<chunk id>.json` files like the mod's own `data/` (the plain `data/<chunk>.json` files stay
always loaded; a bound folder is never read as part of them). While the stored option (`Mods.<id>.<key>`, else the
manifest default) is non-zero, its rows merge over the database after the mod's own rows, in manifest order; with
the option off the database is the same bytes as without the folder (`sf-mod`: `ModOverlayBinding`,
`LoadPlan::merge_overlays_with`, `ModSet::load_database`). The value is the one the process **started with**
(`sf_mod::set_stored_options`, set once at boot from the settings file): changing the option on the Mods page
takes effect at the next start, never half-applied, which is why the page's label says "restart needed". The
option is part of the mod set's identity (`ModSet::hash` carries each bound option's state, so a peer or a save
with it on differs from one with it off) and a save names it beside the mod (`restored-content (option
restored-wares)`), so the mismatch warning of a load with the option off says which one differs. The merchants'
stock appears in a new game (a save keeps its merchants' goods); a save made with the wares loads with the option
off like a save of a game whose mod was removed: the warning names the option, and nothing is dropped (its
items stay in the save as numbers and are written back unchanged).
Nothing in the shipped folder is an original game file: only Lua scripts and JSON overlays of ids, numbers and our own
texts, and references to the install's text rows for the game's own names of its spell lines, scrolls and runes
(`sf-mod` test `included_guard` checks the files, the corpus, embedded payloads and long prose against the
install's database).

## 4b. Event scripts: a mod's own entry point

A mod that wants to **register** behaviour (an `Events.On` handler, an `SFSF.Spells.Register` line)
does not need to shadow a base file. `sfmod.json` lists its entry scripts:

```json
"scripts": [
  { "script": "script/mod/init.lua", "platform": "*" },
  { "script": "script/mod/p63_extra.lua", "platform": 63 }
]
```

Each entry runs once at a platform load, after the platform's own scripts and before the first
tick's dispatch; `"platform"` is a map-script platform number (`script/p<id>`) or `"*"`/absent for
every platform. The order is the mods' load order, then the manifest's own order; a key two mods
list runs once. An entry whose key the install itself serves is **skipped**: its mounted copy
already runs at the platform load, and a second run would register the same handlers twice. An
entry that fails is reported like any other script fault, with the mod's key in the console and
the ledger (`apps/openforce/src/shell/loading.rs`, `sf-scriptapi` `ScriptApi::set_event_scripts`,
`sf-mod` `ModScriptEntry` / `ModSet::event_scripts`). A sample entry script is
`apps/openforce/scenarios/fixtures/mods_hooks12/mod/hooks12/`. <!-- public-words: allow a committed fixture's real path -->
The worked content sample (seven
own spell lines — four with their own handlers, three that borrow a vanilla spell job — two orb
enchant spells, their rows and two buildings through the SFSF reader, with a README for modders)
is `assets/mods/sample-nightfall-spells/`.

**A spell line of the mod's own can run an existing engine body.** `SFSF.Spells.Register(line, {
job = <id> })` points the line at a vanilla spell job (`docs/SFSF-PORTING.md` 1 and 4): the
original engine picks a job from the line through a switch in AddSpell, so a new
line has no body of its own; SFSF replaces AddSpell and lets a type handler write the slot's
`spell_job`; ours is the declaration. The line's own chunk 2002 rows carry the numbers, so one
line gives the chain 1..20 and `getLeveledSpellID` picks the row a figure's level
meets. A line with a vanilla job of its own needs `replace = 1` to be re-pointed; a new line
needs nothing extra and belongs in `claims.spell_lines` like any other claimed line.

## 4c. The options a mod offers (the settings' Mods tab) - **ours** (OpenForce's design)

A mod's `options` are rows of the settings dialog's **Mods** tab. The tab is a **scrollable list of
collapsible sections, one section per active mod**: the header holds the mod's **name and version**
and a fold mark (`[-]` expanded, `[+]` folded, a click on the header toggles it); the sections start
expanded when only one mod offers options. The list scrolls with the mouse wheel over it and with the
scroll bar at its right (`ui_oth_scrollbar_border` with its up/down arrows, the quest book's own
art); nothing is drawn outside the list's viewport, so no row is ever clipped or overlaps a
neighbour. The engine's own rows of that tab (`Ragdoll corpses`) stay where they are, **above** the
list, and do not scroll with it.

**Every option is one line**: the short text and its switch (a checkbox, a slider or a drop-down) on
the same row. The full text is the row's **hover tooltip** (the options window's own tooltip
mechanism). `sfmod.json` therefore carries both:

```json
"options": [ { "key": "dwarf-traders", "label": "Dwarf traders",
               "description": "Five dwarf traders no map places (Windwalls, Pass, Hope)",
               "kind": "bool", "default": 0 } ]
```

* `label` - the short one-line text the row shows (about 30 characters; the `key` when unset). The
  row cuts a longer text at the column with a trailing `...`; the tooltip always shows the full text.
* `description` - the long text the row's tooltip shows (the `label` when unset).

The schema is **backward compatible**: a manifest written before `description` existed kept its long
text in `label`; such a row shows that text cut to one line, with the same text as its tooltip.
A mod's own short labels are translated through the same `ui/text/own_text.json` mechanism as
OpenForce's own texts (§10), keyed by their English `label` (the shipped restored-content mod ships
them for the twelve options). That file is label strings only and is never a game contribution: a mod
whose only extra file is it, with every option off, stays inert (`ModSet::counts`, MODS.md §4a).
Values are stored as `Mods.<id>.<key>` exactly as before.

Code: `apps/openforce/src/shell/mods.rs` (`mod_sections`), `sf_ui::options_mods` (the section
registry), `sf-ui/src/options.rs` (the Mods tab's layout, fold, scroll and tooltip).

## 5. The compatibility matrix (T16.4): what a native `.asi` plugin cannot become here

The original game's mod ecosystem includes the **SpellForce Script Framework (SFSF)**, whose
`.asi` plugins are native DLLs injected into the game process and given a direct engine API
(127 engine functions). This project does
**not** load them, and cannot make them work, for three separate reasons:

| what an `.asi` plugin does | why it cannot be reproduced by loading it here | what replaces it |
|---|---|---|
| is injected into the retail process by a loader and calls engine functions at fixed addresses | our binary is a different program; those addresses do not exist and no compatibility layer would be honest | the script surface (`crates/sf-script`) and the **command** vocabulary drive the same state changes through one documented API |
| patches engine code in memory (hooks, trampolines) | clean-room reimplementation; no original code runs here | reimplement the *behaviour* as a system with tests, or as a script that issues commands |
| relies on engine-internal structures (the 17-block figure table, world state) | our structures are ours, documented in `crates/sf-game`; the engine's facts guide them, the layouts are not shared | the state is reachable through commands and the state dump, not through memory |
| ships native code built against engine headers | we ship no engine headers and link no engine code | a mod here is **data + scripts** (a directory/archive: DB, assets, Lua) |

**What this means for a mod author:** data and script mods are the supported shape; anything
that required process injection needs a reimplementation as a system in this project (with its
own tests) or as script logic over the command surface. This is a statement of scope, not a
compatibility claim: no retail-mod acceptance test has been run for any of it yet.

## 6. Tuning keys in config files (ours)

The *options* (§3a's neighbour, `openforce.cfg` in `Documents\OpenForce`) are the player's switches
and are written by the options dialog. **Tuning** is the layer below them: the numbers the code used
to keep as `const` — camera easing, the weather's accumulation rates, the mixer's voice count, the
mouse's click slop. A player tunes them by hand; a mod ships a set with its content.

### 6.1 Where a key's value comes from, and who may set it

| part | where | who writes it |
|---|---|---|
| the registry | `crates/sf-config/src/keys.rs` | us: name, kind, default, one-line meaning, scope |
| the user file | `%LOCALAPPDATA%\OpenForce\tuning.conf` (`--tuning FILE`, `OPENFORCE_TUNING`) | the player |
| the user file (second place) | `tuning.conf` beside the settings file (`openforce.cfg` sits in `sf1` beside the exe; the older `Documents\OpenForce` copy is read once) | the player |
| a mod's override | `<mod folder>\tuning.conf` (the folder list is `mods.json` at the mount root, or `OPENFORCE_MODS_ROOT`) | the mod author |
| the reference | `docs/CONFIG-REFERENCE.md` (generated, checked in) | nobody; a test keeps it current |

When both user files exist, the documented one (`%LOCALAPPDATA%`) is read and the second is reported
as ignored; a run that names `--tuning` or `OPENFORCE_TUNING` reads that one alone.

Precedence: **registry default ← each enabled mod in load order ← the user file**. A later mod beats
an earlier one (the `mods.json` rule of §3a), and the player's own file beats a mod's suggestion for
the keys it may set. Mod overrides use the same load list as the data overlays, so a mod's tuning
arrives with the mod and leaves with it.

### 6.2 Determinism: two scopes

Every key declares one:

* **presentation** - camera, input, UI, audio, render look, effects, weather, the light. The user file
  and mods may set it. The simulation never reads it, so it cannot change a trace or a replay.
* **rules** - a value the simulation reads (a rate, a radius, an order's timing). **Only a mod may set
  it**; the user file's attempt is warned and ignored.

The scope is enforced where the layers are resolved (`sf-config::resolve`), not at the call sites, so
a new consumer cannot forget it.

**How the simulation gets a rule.** The application resolves the layers once, builds
`sf_game::rules::Rules` from the resolved config (`Rules::from_config`; the resolver has already
refused a rules key from the player's file) and hands it to the world at creation:
`World::apply_tuning(rules, mods)`. From then on the world reads `self.rules` — never a global, a file
or the environment. `Rules::default()` is the shipped build, so a test or a tool that builds a world
directly runs exactly the old constants.

**What a save and a replay record.** The world's mod ids and `Rules::hash()` (a fold over every field)
ride in the OpenForce extras image (`sf-gamesave::extras`, version 2) only when they are not the
defaults, so a plain save stays byte-identical to its source. On load the app compares the record with
its own rules and prints a warning naming both mod sets and both hashes; it does not refuse the save.
The save/load list shows the same comparison for the selected row before the click (the engine's
`<>lbHeaderModDesync` label; the row takes the warning ink and the two lines name the saved
and the running set), and a quick load (F9) puts the sentence on the HUD. A save without a record (a
retail save, or one made on the shipped rules) is reported as "no mods". Scenario `saves_modwarn`.
The world is tuned by whoever builds it, including the loading worker (`spawn_load` hands it the
resolved rules and mods): a worker-built world runs the player's rules and a save of it records them
(a worker once built every world on the shipped defaults; that is fixed).
The scenario/smoke report carries the same rules hash beside its `sim_hash`, so a replay names the
rules it ran under.

**A custom campaign is a session identity in that list.** A custom start puts
`campaign:<campaign_folder>` at the front of the mod ids the world records (and so the save's
tuning record), next to the config's mods; the value is a mark, not a module - no file of it is
hashed for the mod-set hash, and a packed campaign's own layer (`campaign:<pack>`) keeps
its content hash. The record is what a load compares: opening a save of one custom campaign beside
another prints the mismatch sentence naming both, instead of continuing silently in the wrong
campaign. Back at the menu the mark is gone (the list is the install's again). SFSF keys the saves
by the campaign's folder (`getSavePath`) and names the campaign in the save list from the running
campaign type; OpenForce does both - the folder under the save root, and this id in the file.

### 6.3 The file

The same small text form the options file already uses — one parser family in the project, comments
survive a hand edit:

```
# The camera's easing time constant, seconds.
camera.ease_seconds = 0.3
camera.zoom_distance = 15, 30, 45, 45
audio.max_voices = 64
weather.snow_accum_rate = 0.01
```

`section.key = value`; `#` or `;` starts a comment, a blank line is skipped. Values: a decimal for a
float key, an integer, `true`/`false` (`on`/`off` and `1`/`0` too), a comma-separated list for a list
key, `"quoted"` for a text key.

**Unknown keys, unknown sections and values of the wrong kind are warnings, never errors.** The key
keeps its default (or the value an earlier layer gave it), the run goes on, and the warning names the
file, the line and the key. A mod that carries a key from a newer build therefore does not break an
older game, and a typo does not keep the game from starting.

### 6.4 What is in it

Every key keeps its doc comment as its one-line meaning in the reference file.

| section | keys | what | source files |
|---|---|---|---|
| `camera` | 27 | the standard and third-person view: zoom steps and pitches, easing, scroll and rotate input scale, border-scroll band, ground clearance, third-person framing, look and drag sensitivity, the near and far planes | `crates/sf-render/src/std_camera.rs` |
| `input` | 6 | the click/drag slop: how long and how far a right press is still a click, the left press's box-select slack, the object pick radius, the double-click window and radius | `apps/openforce/src/play/mouse.rs`, `selection.rs` |
| `audio` | 5 | the mixer: sample rate, voice count, per-voice fades, the volume ramp, the footstep stride | `crates/sf-sound/src/mixer.rs`, `footsteps.rs` |
| `weather` | 19 | the weather state machine and the ground's wetness/snow: transition and hold times, accumulation and drying rates, the snow cover cap, the soak/pool/flow rates | `crates/sf-render/src/weather.rs`, `wetness.rs` |
| `effects` | 2 | the map-change veil's fade and blend times | `crates/sf-render/src/fogveil.rs` |
| `render` | 2 | the picture's tone pull and the cast shadow's strength (written into the WGSL as compile-time constants) | `crates/sf-render/src/shaders.rs` |
| `combat` | 12 | the battle's search radius and chase limit, the engaged/provoked aggro, the talk reach and dialog delay, the cast wind-up, the missile flight, the shot distance, the flee search | `crates/sf-game/src/battle.rs`, `combat.rs`, `handlers.rs`, `ranged.rs`, `creature.rs` |
| `loot` | 3 | the loot flag delay, the most items one drop keeps, the loot reach | `crates/sf-game/src/loot.rs` |
| `campaign` | 2 | the bindstone search radius, the respawn heartbeat | `crates/sf-game/src/campaign.rs` |
| `fog` | 1 | how long explored ground keeps its level before it dims | `crates/sf-game/src/visibility.rs` |
| `rts` | 4 | the work a gather needs, the claim range, the power regeneration period, the slot timer | `crates/sf-game/src/rts/` |
| `sim` | 4 | the regen food, the sight stride, the collision wait, the AI period | `crates/sf-game/src/world.rs`, `sight.rs`, `collision.rs`, `ai/mod.rs` |
| `light` | 10 | the Modern light's sun/moon/night gains, bounce and albedo, exponent, object and map caps, shadow strength, night emission | `crates/sf-render/src/lighting.rs` |

**Every tuning key** is listed in `docs/CONFIG-REFERENCE.md`, which is generated from
`crates/sf-config/src/keys.rs` (defaults, kinds, meanings); the count there is the truth, not a
number in this document.
The last seven rows are `rules` (mod-layer only): the world reads them from
`sf_game::rules::Rules`, and a save records the mods and the rules hash.

The registry is the single source of truth: a value lives as a `Key` constant there (name, kind,
default, scope, meaning), and the code that used a `const` reads the key instead
(`sf_config::f32(sf_config::camera::EASE_SECONDS)`). The `const` stays as the documented engine
number where it is the *rule* behind the key (§6.5), and is gone where the key replaced it.

Adding a key is three edits: the registry entry, the consumer's read, and `docs/CONFIG-REFERENCE.md`
(regenerate: the reference test prints the command when the file is stale).

### 6.5 What stays a constant, and why

* **Values that come from the game data.** `GameData.cff`'s weapons, unit stats, job times, spell
  costs and drop tables are already data: copying them into a config file would give a second place
  to edit the same rule. The rules group holds only numbers the engine *code* decided.
* **Geometry shared with the simulation** (`CELL_SIZE`, `HEIGHT_UNIT`): the renderer's projection and
  the sim's cell math must agree; a file must not be able to pull them apart.
* **Values a shader carries its own copy of** (`clouds.rs`, `precip.rs`): the WGSL declares the same
  number, and it is a compile-time array size or a literal the uniform path does not pass. Making one
  side configurable would desync them; that needs the value in a uniform first. The two tone terms
  that *are* keys (`render.tone_saturation`, `render.shadow_gain`) are the exception: the value is
  written into the module source before it is compiled (one constant, one place), so the CPU and the
  shader cannot disagree.
* **Sizes the engine's data decides** (table bounds, fixed capacities, buffer sizes): changing them is
  not a taste, it re-lays-out memory. `wetness::SURFACE_DOWN` (the maps' texel grid and their fields)
  is the one this list names in code.
* **A few sim numbers whose reader has no world** (`fog`'s sight eyes, `STACK_LIMIT` in the bag
  methods, `DAY_TICKS`/`DAY_OFFSET` in the renderer's shared day fraction): the struct that reads them
  is built without the world, and threading a rule through it is a wider change than a value move.
  They stay code and are named here rather than half-wired.
* **UI.** `crates/sf-ui` keeps its widget constants until its own rework lands; they then move
  through the same registry.
* **The shadow map's bias and normal offset, the gamma, the light intensities** stay code: they are
  correctness parameters of the shadow projection and the pipeline's colour contract, not taste. The
  Modern light's *look* parameters (gains, caps, bounce, albedo, shadow strength, night emission) are
  the `light` section.
* **The dialogue and quest text sizes, the HUD layout and the audio cue tables** stayed in code too:
  they are the original's measured layout and data.

## 7. What is not proven

- Retail behaviour: no mod has been loaded in retail alongside this implementation, and the
  mount order is imported evidence (see §2).
- The merge rule is ours (§3); a mod that relies on precedence we did not reproduce would
  merge differently.
- Native plugin loading is a **non-goal**, not a pending task.
- `mod\config.des`'s per-record spelling is ours: the shipped config declares `NumOfMods = 0`
  in both sections, so nothing real exercises the record parse.
- The shared loader's three formats (§3a) are ours end to end: no shipped mod uses them. The
  **game** consumes them at boot through `ModSet` (§3a.1): the plan, the overlay merge over
  `GameData.cff`, the mounts after the paks and the mod-set hash. It proves with fixtures
  (`crates/sf-mod/tests/runtime.rs`) that an absent list is the plain database byte for byte, that
  an overlay row reaches the merged database, that a mod's `script/` file shadows the base copy
  (and that the later mod wins between two mods), and that the hash is stable, moves with an
  edited file and ignores the folder's location. One corpus-skipped game test
  (`apps/openforce/src/play/world.rs`) raises one creature row's `Stamina` by overlay and checks
  the unit built from the merged database has more life. No shipped mod exercises any of it.
- **Map scripts do not go through the mod mount yet, because the game does not load map scripts
  at all**: a world's Lua is the save's `ScriptChunks` (`sf-gamesave`), and the only script files
  read by name at runtime are the sound tables — `script/DrwSound.lua` and `script/SndTracks.lua`
  through the sound system's own VFS (so a mod's copy shadows the base) and `script/DrwSound.lua`
  / `script/SndEnvSounds.lua` for the planning pass through `std::fs` under the install or corpus
  root (which bypasses the mount). §4's shadow rule is proven for the sound system's VFS and in
  `sf-mod`'s own fixtures, not for map scripts, which do not exist yet.
- The UI art source reads the install's **loose** files before the paks (`shell/ui_art.rs`), so a
  mod's loose texture cannot shadow a loose install file on that path; the pak part of it mounts
  the mods.
- No asset-side mod test (a mod that replaces a mesh/texture) has been written yet.
- The tuning layer (§6) is **ours** and new: no shipped mod carries a `tuning.conf`,
  so the mod-order composition is proven with fixtures (`crates/sf-mod/tests/tuning.rs`) and the
  end-to-end read with a hand-written file on the command line, not with a shipped mod. The
  reference is regenerated by a test (`OPENFORCE_WRITE_REFERENCE=1`), not by a command a modder
  runs; a `config` front (sfkit or a `--print-tunings`) is a follow-up.
- The `rules` scope (a value the simulation reads, mod-only) has **no key yet**, so it is proven
  on a synthetic table (`sf-config`'s tests), not on a real simulation value. Moving one needs the
  value threaded into `World` from the mod layer and a save/replay that records the mod set.

## 8. Packaging - **ours**

A mod is published as one `<id>-<version>.ofpak`, and a player installs one with the editor. The
format is `sf_pack`'s `OFPACK` container with a mod index; the code is
`crates/sf-mod/src/package.rs` (build, open, the checks) and `apps/editor/src/package/` (the panel,
export, install). It replaces an earlier stored-ZIP layout, which is removed.

**Archive.** `<id>-<version>.ofpak` holds `CONTENTS.txt` at the root, then every file of the mod folder at
its relative path (`sfmod.json`, `data/12.json`, …), not under the id: the archive's root is the mod's
root, so a mount reads it as a folder would. Each entry is its own zstd frame where that pays and
stored verbatim where it does not (`sf_pack`'s writer decides). A reader opens the file, reads the index,
and reads one entry at a time; nothing is unpacked. Archive keys are lower case (`sf_pack` normalises
them); the index keeps each path's case. Left out: the `.sfedit` project file, `*.zip`, `*.ofpak`,
`*.tmp`, names starting with `.`, and the `dist` and `target` folders at the top of the mod. Links are
refused.

**Index.** `CONTENTS.txt` starts with `openforce.package.v2` (v1 was the ZIP), then `mod`, `version`, `mod set`
and `files <n>` lines (at most 50,000 files), then one `<fnv1a-64 hex> <bytes> <path>` line per file, and
finally an optional `stream <fnv1a-64 hex>` line. The hash is the FNV-1a 64
of `sf_core::hash::fnv1a64`, the one `sf_mod::hash_file` uses. The `mod set` line is the mod-set hash
`sf_mod::ModSet` computes for the mods folder the export was checked against (`none` when no folder
was given). The `stream` line is the canonical mod-file stream `sf_mod::hash_dir` feeds for a folder
(`relative path`, NUL, `size` as le64, bytes, over the files in path order): with it a reader gets a
package's mod hash from the index alone. A package written before the line existed has none, and its
hash falls back to reading the entries; a reader that predates the line ignores it (the file lines
end the parse).

**Validation before export** (errors block; warnings and info do not):

| check | severity |
|---|---|
| `sfmod.json` missing, unparsable, or naming another id | error |
| project id or a dependency not a plain id; project version not dotted numeric | error |
| a project content file missing or outside the mod folder | error |
| a `map` that does not parse, has no tile layer or height field, or a start point on a blocked cell | error |
| a `map` with no start point, unreachable ground, a unit/building/portal on a blocked cell, a height out of range | warning |
| a `data/<chunk>.json` that does not parse against its chunk's field map | error |
| an `imports.json` record that does not validate, or a file it names that is missing | error |
| a `script/**/*.lua` with a syntax error | error |
| `sfmod.json` version differs from the project's | warning |
| `mods.json` does not load (the plan's own problems) | warning |
| another enabled mod writes the same overlay row | warning (the later mod in `mods.json` wins) |
| this mod is not in `mods.json` | info |

The map checks are the terrain lint (`terrain::lint::lint_document`) on the map's own tile layer.
The conflict check compares the overlay rows (chunk and key) of each enabled mod. It does not run the
full merge (`sf_mod::merge_text_overlays`, which needs the install's database), so a row two mods
write under different keys is not seen. Two mods' mounts that carry the **same file** are named at
mount time (`ModSet::mount`).

**The "works in the original?" check** (`sf_mod::original::check`) covers the data the original
reads. For a mod that ships its own `.cff` (`data/*.cff`, a *delta* database) it opens the file and
lists every chunk the original's mod-database loader never opens, and every chunk it opens at a
different version - those edits are silently lost in the original (rule D2; the table
in `sf_mod::loader`); a file holding the player's whole chunk set is reported as a whole database
(the D1 replacement) instead. The JSON overlays get the same per-chunk list.

**Open and check** (`sf_mod::package::open`, used by the game's boot and by anything that reads a
package): the archive reads (header, index, names; each entry's crc32 on read); every name and index
path is a plain relative path (no absolute name, drive, backslash, empty, `.` or `..` part); the
index lists exactly the files the archive holds, compared without case; `sfmod.json` is present and
names the index's id. **No entry's bytes are read**: an open costs the index and the manifest, so
opening a 4 GB package is a few megabytes (before that split the open read every
entry and the boot read ~20 GB of a 4.5 GB `mods/` before the main menu). An opened package is kept
for the process — keyed by path, length and modification time — so one start opens a package once
however many times the plan, the variant scan and the mount ask for it. Limits: the archive's entry
ceiling and 1 GiB per entry (`sf_pack`).

**Verify** (`sf_mod::package::verify`): `open` plus **every** listed file read, its size and FNV
hash compared with the index (and the archive's own crc32 on each read). This is the end-to-end
check, and only the places that *create* or *take in* a package run it: the setup's import (a
converted package and a copied `.ofpak`), the editor's export, install and unpack, and `sfkit
verify.package` (`sfkit verify package --path <file or folder>`). The boot never runs it.

**Measured (2026-11-24).** A test layout — a packed install and a `mods/`
holding a 527 MB and a 20 MB `.ofpak`, both enabled — from process start to `state -> MainMenu`,
`GetProcessIoCounters`, three rounds interleaved with the same install without `mods/`, on one
machine (CPU busy fraction 0.71-1.00, other work running):

| install | before the split | after |
|---|---|---|
| no `mods/` | 0.95 / 0.74 / 0.85 s, 27.2 MB | 0.87 / 1.04 / 0.72 s, 27.2 MB |
| both mods enabled (547 MB of `.ofpak`) | 39.9 / 42.3 / 54.8 s, **8391 MB** | 1.00 / 1.00 / 0.90 s, **27.3 MB** |

The mods add 0.1 MB and no measurable time now, against 8.4 GB and half a minute before. Both
packages predate the index's `stream` line, so the saving comes from the boot not hashing them at
all; a package this build writes is hashed from its index.

**Install.** `install(package, mods_dir)` checks the package end to end with `verify`, then copies
the `.ofpak` as it is to `<mods>/<id>.ofpak` (through `<mods>/.<id>.ofpak.installing`,
length-checked, then renamed). It
never unpacks and never overwrites: an existing `<id>.ofpak` is refused. It then adds the mod to
`<mods>/mods.json`: a new enabled entry `{"id", "path": "<id>.ofpak"}` at the end, or the existing entry
with that id repointed at the package; the other entries keep their order. A `mods.json` that does not
parse is refused, not replaced. If the list cannot be written the installed package is removed again.

**Loading a package mod** (`sf_mod::ModFiles`): a `mods.json` entry whose path ends in `.ofpak` is read as a
mod, with the same answers a folder gives: the manifest (`sfmod.json`), the overlay rows (`data/<chunk>.json`,
merged per row and field), `tuning.conf`, the scripts (`ModSet::script_files`: `script/**/*.lua`, the bytes
read through the archive) and the mod-set hash (from the index's `stream` line, so no entry is read).
For the same content the hash, the merged rows, the conflict
report, the tuning layers and the scripts are identical; `crates/sf-mod/tests/package_mods.rs` compares
each of them folder against package.

**Mounted.** `ModSet::mount` mounts a package mod as one entry (`MountKind::ModPackage`): every file of the
package is served by the VFS at the mod's root, through `sf_io::vfs::Vfs::add_package` and a `PackageSource`
that reads the archive on demand (`sf_mod::package::mount`). A folder mod and its package serve the same keys
with the same bytes (`crates/sf-mod/tests/package_mods.rs`). `sf-io` keeps no dependency on `sf-pack`: the
archive reader is supplied to it as that trait object, so the layers hold.

**Conflicts in the check** (editor): a conflict is a field two enabled mods set to **different** values; the
later mod in `mods.json` wins. Two mods that set a field to the same value do not conflict. The check reads a
package mod the same way.

**Symbolic links**: a link in the mod folder is skipped, not packed, and the check reports each one as a
warning; the export goes on.

**Not proven.** No shipped mod has been exported and loaded by the game. The index is a checksum: it
shows the files match the index, not who made them (there are no signatures).

## 9. The mod browser (`openforce-setup --mods`)

The setup's Mods page is a front end over `sf_mod`: `LoadList` (`mods.json`), `sf_mod::Inventory`
(the sub-folders and `.ofpak` files of `<install>/mods` merged with the list: one row per mod id,
a folder winning over a package of the same id, an unlisted mod shown switched on because the game
loads it), `LoadPlan::from_list` (dependency and `load_after` problems), `conflict_report` (rows
two mods write) and `compat` (section 9a). **Our rule (2026-11-24): every normal mod is imported as
one `.ofpak` in `<install>/mods/`, made by the install's own conversion pipeline, and mounted by
load order instead of the game's files for the paths it contains; no pack is merged into the
Install page and no converted output of the main game is rewritten.** Enabling, disabling and
reordering edit `mods.json` only (instant, no reconversion). A mod folder the editor keeps beside
its published package is listed once and the folder is the source; the browser says the other copy
is not used. Remove deletes the files inside `mods\`, never a folder that holds an editor project
(an `*.sfedit` at its top level): such a folder is kept, switched off in `mods.json`.

`apps/openforce-setup/src/modconv.rs` does the import (`Source::of`: folder, `.pak`, `.zip`, `.7z`,
`.ofpak`). A `.7z` is unpacked in a stream (`unpack_7z`: bytes done, stop between buffers, entries
that leave the work folder refused); a wrapper folder inside an archive is looked through
(`strip_wrapper`, never a game folder such as `data/`). The files are then sorted:

| content | conversion (the install's own code) | in the package |
|---|---|---|
| `.dds`/`.tga` under 1024 px | `assets.convert` over the mod's own `texture/` tree: BC7 `textures/<stem>.ktx2`, then the HD upscale the Install page has chosen (`textures_hd/<stem>.ktx2`) | both |
| `.png`, or long side >= 1024 | the texture-pack route (`pack_source`): finished HD images, BC7 `textures_hd/<stem>.ktx2` | `textures_hd/` |
| `mesh/ skinning/ animation/` | `assets.hdmesh` with the Install page's figure detail: `models_hd/<stem>.glb` | `.glb` and the raw files |
| `.mp3` `.flac` `.ogg` under `sound/` | `assets.audio`: Opus `audio/*.opus` (a lossless track replaces the MP3 of its name) | `audio/` |
| scripts, data, maps, `.wav`, everything else | stored as they are, same paths | as they are |
| `.asi`, `.dll`, `.exe` | never shipped | - |

The package's `sfmod.json` is the author's, or a generated one (`id` from the Workshop item
`workshop-<item>` or the file name, `name` the title), plus `kind` (`pack`, `overlay`, `campaign`,
`overhaul`), `workshop_item`, and a `converted` object: the conversion settings (`upscale=x2
segments=3 setup=<version>`), the source path and stamp (size and newest date - how a changed
Workshop item is found), the verdict and its reasons, and the counts. The index (`CONTENTS.txt`)
is written, the archive is streamed (`sf_pack::pack_files`), checked end to end by
`sf_mod::package::verify`, then
renamed into place. A stop keeps `modpacks/mod-build/<id>` so the next import resumes.

*Disk cost:* a package is about the size of its converted files; the work folder is removed at the
end. *Reconversion:* only when the mod's source changes (**Update**) or the upscale / figure detail
changes (**Reconvert**). *Overhauls and campaigns* are classified (`Kind::Overhaul` / `Campaign`) and
imported in this same layout with `kind` recorded; mounting them only while their variant is played is
the runtime part - until it lands they load like any
mod, and the page says so.

**Runtime status.** Scripts, data and maps in a mod package already shadow the base by load order through
`ModSet` (tested: `modconv::tests::a_script_and_asset_mod_becomes_one_package_that_shadows_the_base_by_load_order`,
disabling the mod serves the base file again). The converted assets travel at exactly the virtual paths of the
install's own data folders (`textures/<stem>.ktx2`, `textures_hd/<stem>.ktx2`, `models_hd/<stem>.glb`,
`audio/sound/<name>.opus`). **One resolver:**
`ModSet::asset_layers` lists the enabled mods' packages (the last in the list first, then a campaign's and a
variant's own) and `sf_assets::gamedata::set_layers` hands them to `Sources::for_dir`,
`Sources::archive_then_folder` and `Sources::layers_only`, which every texture (`CuratedTextures`), HD-model
(`hd_models`) and curated read goes through; the sound system mounts the same layers' `audio/` over the base
audio (`ModSet::mount_audio`). The game registers the layers when it loads its catalogues (boot, a variant or
campaign start) and again when the menu ends the session; disabling a mod in `mods.json` is the base file
again at the next start.

Page features: badge + one-line reason + details per mod; warning before enabling an incompatible
mod; enable-all / disable-all; **Open folder**; **Remove** (only inside `mods/`); file-level conflict
view (`modinfo::file_conflicts`, the last mod wins each shared path) beside the database-row view;
Workshop update detection (`modinfo::stale`); progress, estimate and **Stop** for an import. Not done:
drag ordering (the arrows exist), mod profiles.

## 9a. Compatibility analysis (`sf_mod::compat`)

`compat::analyze(files, ctx)` reads a mod through the `Files` trait (a folder, a game `.pak`, an
`.ofpak`) and returns its **kind** (`Pack`, `Overlay`, `Campaign`, `Overhaul`), a **verdict**
(`Compatible`, `NotNeeded`, `Partly`, `Incompatible`) and the findings behind it. Nothing is written.

| finding | rule | level |
|---|---|---|
| native code (`.asi .dll .exe ...`) | OpenForce never loads native code (section 5); the SFSF installer bootstrap (`openfile("sfsf.asi"`) is skipped and noted as not needed (OpenForce has the SFSF campaign format natively) | incompatible / not needed |
| `GameData.cff` | parsed with `sf_data::Database`; a file that does not parse is a finding, a chunk with an unknown record layout is *partly* | incompatible / partly |
| Lua UI | names only the original's UI classes carry (`CMnu*`, `CUi*`, `CAppMenu`, `Screen`, `Application`, `Ui*` helpers, `kMnu_*`, `INP_*`) mean screens built in Lua; OpenForce draws native screens and never runs those scripts | incompatible |
| engine boot scripts | `script/ui*.lua`, `con*.lua`, `drw*.lua`, `snd*.lua`: replaced scripts OpenForce initialises natively and ignores | partly (UI) / note |
| script conditions/actions | `sf_scriptapi::api::status_of` (`Missing` / `Stub` classes) | partly |
| other engine calls | names of `sf_script::surface::SURFACE` / `sf_script::host`: run through the script host; a call it cannot carry out is logged as a `script gap`; with the installed game's globals known (`Context::known_globals`) a call to a name nobody provides is reported | note / partly |
| file types | readable assets, data and packs vs. unknown extensions (ignored) | partly |

**Not needed:** `NATIVE_FEATURES` maps an engine call to a feature OpenForce has. The real Workshop item
**3483794328 "Time Control Keys"** (`script/timecontrolmod.lua` + a copy of `script/uigamemenu.lua`)
adds `+`/`-` keys and three buttons built with the Lua UI that call `AppSession:SetTimeMultiplier`.
OpenForce has game speed as a developer-menu row (`Ctrl+Insert`, "Game speed", 0.25x-8x,
`apps/openforce/src/play/devmenu/mod.rs`), no `+`/`-` keys: verdict *not needed* with that text.
Making the keys native is a change in `apps/openforce` and is listed in the open work.
## 10. UI layouts - **ours**

A mod can move a screen's controls and choose what its buttons do. One JSON per screen,
`ui/layout/<screen>.json` in the mod's tree (the HUD's is `ui/layout/hud.json`); it lists **only the
controls that change**, by the control's stable name:

```json
{
  "format": 1,
  "controls": {
    "Inventory": { "x": 400, "y": 60 },
    "Monument":  { "command": "inventory" }
  }
}
```

- `x`, `y` (-4096..=4096, canvas pixels of the 1024 x 768 canvas), `w`, `h` (1..=4096): each optional; a
  control that gives only `x` and `y` keeps its size.
- `command`: one of the **closed list** `options`, `monument`, `formation`, `inventory`, `avatar` (the
  game's own actions; no scripts, no free text).
- **Screens wired** (file stem -> screen): `hud` (the HUD), `main-menu` (`UiStartMenu`), `custom-campaigns`
  (`UiCustomCampaigns`), `statistics` (`UiStatistics`), `mods` (`UiMods`). On the menu screens any
  widget by its engine name (`btMenu0` .. `btMenu7`, `btPlay`, `btBack`, `lbTitle`, ...) can move and
  resize; their actions stay the menu's own (a `command` there is ignored).
- **HUD names**: `Options`, `Monument`, `Formation`, `Inventory` move, resize and may be rebound. A
  rebound button takes the picture, enabled state and hint of the buttons the game built for its new
  action (its size follows too, unless the layout gives one), so it looks and behaves as that action
  does; the formation button's current-formation face is drawn on its live place. The HUD's click
  zones follow the live rectangles: the old place of a moved button is the world's again.
- **Refused, with the reason**: `Avatar` and `Command(0)` .. `Command(9)`. The portrait is drawn by the
  HUD itself at the button's fixed place, and the command slots' spell icons, cooldown sweeps and
  tooltips are drawn per slot index at fixed places; moving or rebinding those boxes would leave their
  pictures behind. They are listed in the log (`no movable control`) and skipped.
- **The in-game windows** (inventory, character/spellbook, quest book, options window) are **not wired**:
  they are drawn from constants (`charwin`, `questbook`, `inventory`, `options` have no widget tree)
  and hit-test with the same constants, so there is no stable name to move. Wiring them means
  rebuilding each window on the widget tree first; that is a separate item.
- Bad entries (unknown field, number out of range, unknown command, a name the screen lacks) are
  skipped and logged (`spellforce: mod ui layout ...`); an unreadable file is logged and ignored. A mod
  without a layout file changes nothing.- **One route**: `ui_loader` (the UI's asset source, used for every screen, with or without a corpus)
  reads `ui/layout/*.json` from the mod set into `sf_ui::mod_layout`'s registry; each wired builder
  applies its screen's entry (`apply_registered`, the HUD through `Hud::apply_layout`). The editor
  writes the files (Mod settings, "UI layouts": a screen picker over the HUD, Main menu and Custom
  campaigns, drawn with the game's own art).
- **OpenForce's own texts:** the labels the original's text table has no row for
  (the General / Graphics tabs, our extra options, the Controls page, Custom Campaigns, Quickload,
  the Mods tab) are written in the seven languages of the release in
  `crates/sf-ui/assets/own_text.json`, keyed by their English text. A mod or a player corrects one
  with `ui/text/own_text.json` in the mod's tree: `{"format": 1, "texts": {"General": {"ger":
  "Allgemeines"}}}` (language tags `ger eng fra spa ita rus pol`; only the entries that change;
  `ui_loader` registers it with the layouts; a bad file is logged and ignored).

- A mod's whole UI is `ui/screens.json`, read by `sf_ui::mod_ui` and registered by `ui_loader` beside the layouts: screens of anchored, resolution-scaled elements (panels, buttons, labels, images, bars, lists, minimap, portrait, action grid, custom), with a `script` naming a Lua function of the mod (run in the mod's sandbox with an event handler's instruction budget) or one of the five HUD commands. The editor authors it under Assets, "Interface layouts", **Whole UI**, and `apps/editor/examples/ui-combined/` is the combined UI example.

## 11. The mod repository

**Design (settled 2026-12-20).** The browser lives in the setup
programme (`apps/openforce-setup`); the game process stays offline and links no HTTP/TLS crate or
`sf-fetch`/`sf-modrepo` (an xtask deny rule). The setup reads static signed files from
repositories: a signed `root.json` chain (3 root holders, threshold 2), a signed `index.json`
(new mods reviewed, updates by the pinned author key auto-merge, D3) and `revoked.json`, with
mod packages as existing `.ofpak` files plus an outer SHA-256 and author release signatures.
Network is off until the player enables "Online mod browsing" (D4); changes apply immediately where
safe — a new campaign or map pack is hot-added in the running game at the menu — otherwise on
restart via "Restart now" (D5, N4, N5). A LAN mod mismatch refuses the join with `Refusal::Mods`
and writes a handover list the setup resolves only from verified repositories, offering any missing
repository explicitly (N1, D10, D12, D19).

The engine signs and verifies all of it: signed documents and parser bounds, the `.repo/` layout and
files, trust, TOFU pins, rotation and revocation, refresh, download, verify, transactions, apply and
the hot classification, the `ModList` message, handover file and relaunch protocol, and privacy.
The minisign crates were verified on crates.io and docs.rs on 2026-12-20: `minisign-verify` 0.3.2
(MIT, zero dependencies, verification) and `minisign` 0.11.0 (MIT, signing for sfkit and the editor
only; pass `KeyAlgorithm::Ed25519`, because its default is SLH-DSA); the multi-signature root layout
(one 4-line minisign box per holder concatenated) is ours.

**Status: the repository engine, setup browser pages and the game's parts are in, but no public
repository is live yet.** `crates/sf-modrepo` (layer 7) holds the signed-document parsers and
bounds, the threshold minisign verification, the trust store, the resolver (including exact handover
plans), download orchestration with mirror fallback, the package verification, the transaction
driver over `sf_mod::txn`, the apply-mode decision, rollback, pin, cache collection and bundles;
`sf_mod::{repo_state, txn, handover, apply}` is its file-only core. `sfkit mods.repo.*` is the
command-line front over it. The setup's browser pages and the game's thin parts (Mods page button,
apply banner, hot-add, LAN warning, `--join-lan`) build on the existing setup Mods page in section
9. GitHub and the root-key ceremony are parked for now; Steam Workshop works instead.

| `sfkit` command | what it does |
|---|---|
| `mods.repo.keygen` | a throwaway Ed25519 minisign key pair (public box + optionally encrypted secret box) under the run directory |
| `mods.repo.sign` | sign one file; the box is appended to its `.minisig`, so several holders can sign one root |
| `mods.repo.verify` | verify a `.minisig` against a public key, reporting the key id |
| `mods.repo.release-json` | a built `.ofpak` to a signed index release entry (outer SHA-256, mod hash, the six-line statement) |
| `mods.repo.index-check` | parse `index.json` under every bound and report counts and dropped entries |
| `mods.repo.index-build` | validate and normalise an index document |
| `mods.repo.index-sign` | append one index-role signature to `index.json.minisig` |
| `mods.repo.root-new` | write and validate a `root.json` |
| `mods.repo.root-sign` | append one root-role signature to `root.json.minisig` |
| `mods.repo.root-verify` | verify a stored repository folder's root chain and index signature |
| `mods.repo.repo-add` | add a repository by URL after verifying and pinning its root |
| `mods.repo.repo-remove`, `mods.repo.repo-list` | manage and show the trust store's repositories |
| `mods.repo.refresh` | walk the root chain, verify and store the index and revoked documents |
| `mods.repo.search` | query the stored verified indexes (no network) |
| `mods.repo.install`, `mods.repo.update` | resolve, verify signatures and pins, download and verify, classify hot or restart, apply (or prepare) the transaction |
| `mods.repo.remove`, `mods.repo.rollback`, `mods.repo.pin` | one transaction each over the mods folder |
| `mods.repo.recover` | undo an interrupted transaction |
| `mods.repo.handover-show`, `mods.repo.handover-apply` | read the LAN handover list, diff it, build and apply the exact plan |
| `mods.repo.gc`, `mods.repo.bundle-export`, `mods.repo.bundle-import` | cache collection and offline bundles |
| `mods.repo.originals-hashlist` | the SHA-256 list of a folder of original files (the index CI's copyright check) |

The network commands take a `loopback` switch for the test harness only: it permits plain
`http://` to `127.0.0.1` (the fixture mirror), and a released build never turns it on.
