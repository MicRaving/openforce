# ASSETS — committed-asset register

Policy: **no game data, ever.** The repositories' binaries are the small, original, synthetic
fixtures used by unit and CLI tests. Everything else is source code or documentation.
`cargo xtask assets` fails on any file with a game-data/binary extension, on any file over 1 MiB,
and on any `fixtures/` file not listed here.

| path | kind | author | licence | notes |
|---|---|---|---|---|
| apps/openforce/scenarios/fixtures/mods_restore27_pack/restored-content.ofpak | fixture | OpenForce project | GPL-3.0-or-later | authored: `assets/mods/restored-content` (our own scripts and tables, no game data) packed as the setup installs it; `openforce-setup` `included` tests keep it equal to the embedded mod |
| apps/openforce/scenarios/fixtures/mods_restore27_pack/mods.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the mod list of that fixture (restored-content enabled, every option off) |
| crates/sf-io/tests/fixtures/cursor_minimal.chunk | fixture | OpenForce project | MIT OR Apache-2.0 | authored: 7 bytes `01..07`, cursor LE-read golden |
| crates/sf-io/tests/fixtures/cursor_truncated.chunk | fixture | OpenForce project | MIT OR Apache-2.0 | authored: 2 bytes, the negative control for truncated reads |
| crates/sf-mod/tests/fixtures/campaigns/greyfell_demo.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the custom-campaign record of the Greyfell Demo test campaign |
| crates/sf-mod/tests/fixtures/campaigns/broken_bad_folder.json | fixture | OpenForce project | GPL-3.0-or-later | authored: a campaign record naming a folder that does not exist (rejection test) |
| crates/sf-mod/tests/fixtures/campaigns/broken_no_name.json | fixture | OpenForce project | GPL-3.0-or-later | authored: a campaign record without a name (rejection test) |
| apps/openforce/scenarios/fixtures/mods_modopts29/mods.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the mod list of the Mods-tab scenario (restored-content plus a small test mod with options) |
| apps/openforce/scenarios/fixtures/mods_modopts29/test/sfmod.json | fixture | OpenForce project | GPL-3.0-or-later | authored: a test mod's manifest with options, so the Mods tab shows two sections; no game data |
| apps/openforce/scenarios/fixtures/mods_r60_layout/mods.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the mod registry of the UI-layout scenario |
| apps/openforce/scenarios/fixtures/mods_r60_layout/mod/hud_layout/sfmod.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the manifest of the HUD-layout test mod |
| apps/openforce/scenarios/fixtures/mods_r60_layout/mod/hud_layout/ui/layout/hud.json | fixture | OpenForce project | GPL-3.0-or-later | authored: a moved and a rebound HUD button (MODS 10) |
| apps/openforce/scenarios/fixtures/mods_r60_layout/mod/hud_layout/ui/layout/main-menu.json | fixture | OpenForce project | GPL-3.0-or-later | authored: moved main-menu buttons (MODS 10) |
| crates/sf-mod/tests/fixtures/campaigns/figure_template/starterkit/sk_greyfell_demo.des | fixture | OpenForce project | GPL-3.0-or-later | authored text (411 bytes): the test campaign's starter kit, two building plans and a worker rune; the one text file in a game format the gate lets through by registration |
| crates/sf-testkit/tests/fixtures/noop.scenario.json | fixture | OpenForce project | MIT OR Apache-2.0 | authored: the minimmal replay scenario (seed + 2 noop steps) |
| crates/sf-audio/tests/fixtures/tone_mono_22k_ogg.sample | fixture | OpenForce project | GPL-3.0-or-later | generated: 0.25 s 440 Hz mono sine at 22050 Hz, Ogg Vorbis written by ffmpeg/libvorbis (3,817 B); the OGG import decode test |
| apps/openforce/scenarios/fixtures/mods_r59/mods.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the load list of the two fixture mods for the in-game Mods page scenario |
| apps/openforce/scenarios/fixtures/mods_r59/mod/balance/sfmod.json | fixture | OpenForce project | GPL-3.0-or-later | authored: a fixture mod manifest with options (bool, int, choice) for the Mods page |
| apps/openforce/scenarios/fixtures/mods_r59/mod/greyfell_extended/sfmod.json | fixture | OpenForce project | GPL-3.0-or-later | authored: a second fixture mod manifest for the Mods page |
| apps/openforce/scenarios/fixtures/mods_hooks12/mods.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the load list of the mod-script fixture mod |
| apps/openforce/scenarios/fixtures/mods_hooks12/mod/hooks12/sfmod.json | fixture | OpenForce project | GPL-3.0-or-later | authored: a fixture mod manifest naming one event script for every platform |
| apps/openforce/scenarios/fixtures/mods_hooks12/mod/hooks12/script/mod/hooks12.lua | fixture | OpenForce project | GPL-3.0-or-later | authored: a four-line mod script that sets a global flag the scenario reads |
| apps/openforce/scenarios/fixtures/mods_sfsf12/mods.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the load list of the SFSF-layout fixture mod (sfsf_building_blocks, SFSF-DATA) |
| apps/openforce/scenarios/fixtures/mods_sfsf12/mod/sfsf_buildings/sfmod.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the manifest of a fixture mod carrying an SFSF `sfsf/` tree (SFSF-DATA) |
| apps/openforce/scenarios/fixtures/mods_sfsf12/mod/sfsf_buildings/sfsf/sfsf_buildings/buildings/beast_hut.json | fixture | OpenForce project | GPL-3.0-or-later | authored: a minimal SFSF building JSON (id 215, one outline) whose outline must block cells (sfsf_building_blocks) |
| apps/openforce/scenarios/fixtures/mods_sfsf12/mod/sfsf_buildings/sfsf/sfsf_buildings/buildings/beast_warhall.json | fixture | OpenForce project | GPL-3.0-or-later | authored: a second minimal SFSF building JSON (id 214) for the SFSF building reader (SFSF-DATA) |
| apps/openforce/scenarios/fixtures/mods_screen26/mods.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the load list of the one-mod loading-screen fixture |
| apps/openforce/scenarios/fixtures/mods_screen26/mod/loadscreen26/sfmod.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the manifest of the fixture mod carrying one `sfsf/screens.json` |
| apps/openforce/scenarios/fixtures/mods_screen26/mod/loadscreen26/sfsf/screens.json | fixture | OpenForce project | GPL-3.0-or-later | authored: an SFSF custom loading screen naming the installed add-on picture for Greyfell |
| assets/mods/restored-content/script/p111/restore_flag_aliases.lua | mod script | OpenForce project | GPL-3.0-or-later | authored: the restored-content mod's add-on definition for platform 111; our own Lua, no original text |
| assets/mods/restored-content/script/p10/restore_coldmark.lua | mod script | OpenForce project | GPL-3.0-or-later | authored: the restored-content mod's add-on definition for platform 10; our own Lua, no original text |
| assets/mods/restored-content/script/p10/restore_traders.lua | mod script | OpenForce project | GPL-3.0-or-later | authored: the restored-content mod's add-on definition for platform 10; our own Lua, no original text |
| assets/mods/restored-content/script/p102/restore_mage_war.lua | mod script | OpenForce project | GPL-3.0-or-later | authored: the restored-content mod's add-on definition for platform 102; our own Lua, no original text |
| assets/mods/restored-content/script/p15/restore_homunculus.lua | mod script | OpenForce project | GPL-3.0-or-later | authored: the restored-content mod's add-on definition for platform 15; our own Lua, no original text |
| assets/mods/restored-content/script/p202/restore_hirin.lua | mod script | OpenForce project | GPL-3.0-or-later | authored: the restored-content mod's add-on definition for platform 202; our own Lua, no original text |
| assets/mods/restored-content/script/p207/restore_skerg_path.lua | mod script | OpenForce project | GPL-3.0-or-later | authored: the restored-content mod's add-on definition for platform 207; our own Lua, no original text |
| assets/mods/restored-content/script/p209/restore_uru.lua | mod script | OpenForce project | GPL-3.0-or-later | authored: the restored-content mod's add-on definition for platform 209; our own Lua, no original text |
| assets/mods/restored-content/script/p21/restore_traders.lua | mod script | OpenForce project | GPL-3.0-or-later | authored: the restored-content mod's add-on definition for platform 21; our own Lua, no original text |
| assets/mods/restored-content/script/p6/restore_traders.lua | mod script | OpenForce project | GPL-3.0-or-later | authored: the restored-content mod's add-on definition for platform 6; our own Lua, no original text |
| assets/mods/restored-content/sfmod.json | mod manifest | OpenForce project | GPL-3.0-or-later | authored: the restored-content mod's manifest (ten options, the overlay binding); our own text |
| assets/mods/restored-content/data/wares/2003.json | mod data | OpenForce project | GPL-3.0-or-later | authored: the restored-wares option's data overlay for chunk 2003: ids, numbers, the game's own item names and a few texts of our own, no original file (guard: sf-mod included_guard) |
| assets/mods/restored-content/data/wares/2012.json | mod data | OpenForce project | GPL-3.0-or-later | authored: the restored-wares option's data overlay for chunk 2012: ids, numbers, the game's own item names and a few texts of our own, no original file (guard: sf-mod included_guard) |
| assets/mods/restored-content/data/wares/2013.json | mod data | OpenForce project | GPL-3.0-or-later | authored: the restored-wares option's data overlay for chunk 2013: ids, numbers, the game's own item names and a few texts of our own, no original file (guard: sf-mod included_guard) |
| assets/mods/restored-content/data/wares/2014.json | mod data | OpenForce project | GPL-3.0-or-later | authored: the restored-wares option's data overlay for chunk 2014: ids, numbers, the game's own item names and a few texts of our own, no original file (guard: sf-mod included_guard) |
| assets/mods/restored-content/data/wares/2016.json | mod data | OpenForce project | GPL-3.0-or-later | authored: the restored-wares option's data overlay for chunk 2016: ids, numbers, the game's own item names and a few texts of our own, no original file (guard: sf-mod included_guard) |
| assets/mods/restored-content/data/wares/2017.json | mod data | OpenForce project | GPL-3.0-or-later | authored: the restored-wares option's data overlay for chunk 2017: ids, numbers, the game's own item names and a few texts of our own, no original file (guard: sf-mod included_guard) |
| assets/mods/restored-content/data/wares/2018.json | mod data | OpenForce project | GPL-3.0-or-later | authored: the restored-wares option's data overlay for chunk 2018: ids, numbers, the game's own item names and a few texts of our own, no original file (guard: sf-mod included_guard) |
| assets/mods/restored-content/data/wares/2042.json | mod data | OpenForce project | GPL-3.0-or-later | authored: the restored-wares option's data overlay for chunk 2042: ids, numbers, the game's own item names and a few texts of our own, no original file (guard: sf-mod included_guard) |
| assets/mods/restored-content/data/wares/2054.json | mod data | OpenForce project | GPL-3.0-or-later | authored: the restored-wares option's data overlay for chunk 2054: ids, numbers, the game's own item names and a few texts of our own, no original file (guard: sf-mod included_guard) |
| assets/mods/restored-content/data/wares/2058.json | mod data | OpenForce project | GPL-3.0-or-later | authored: the restored-wares option's data overlay for chunk 2058: ids, numbers, the game's own item names and a few texts of our own, no original file (guard: sf-mod included_guard) |
| apps/openforce/scenarios/fixtures/mods_restore26/mods.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the mods list the restore26b scenarios mount |
| apps/openforce/scenarios/fixtures/mods_restore26c/mods.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the mods list the restore26c scenarios mount (the one restored-content mod) |
| apps/openforce/scenarios/fixtures/restore26_layers.cfg.txt | fixture | OpenForce project | GPL-3.0-or-later | authored: settings switching the restore26b layers on |
| apps/openforce/scenarios/fixtures/restore26c_layers.cfg.txt | fixture | OpenForce project | GPL-3.0-or-later | authored: settings switching the restore26c layers on |
| apps/openforce/scenarios/fixtures/restore26c_quests.cfg.txt | fixture | OpenForce project | GPL-3.0-or-later | authored: settings switching the two quest-record layers on |
| apps/openforce/scenarios/fixtures/restore27_wares.cfg.txt | fixture | OpenForce project | GPL-3.0-or-later | authored: settings switching the restored-wares option on, for the scenarios that sell its scrolls |
| assets/mods/sample-nightfall-spells/script/mod/nightfall.lua | mod script | OpenForce project | GPL-3.0-or-later | authored: the sample mod's spell script - seven own lines (three of them borrow a vanilla job), two orbs; our own Lua, no third-party mod text |
| apps/openforce/scenarios/fixtures/mods_sample14/mods.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the load list naming the repository's sample mod (`assets/mods/sample-nightfall-spells`) for the sample-mod scenario |
| apps/editor/assets/fonts/openforce-icons.ttf | embedded UI font | Lucide contributors + OpenForce project | ISC AND MIT AND GPL-3.0-or-later | generated 66-glyph subset of official Lucide 1.77.0 plus 15 original SpellForce paths; source and full notices in `apps/editor/assets/fonts/` |
| apps/editor/assets/fonts/LICENSE-Lucide.txt | licence text | Lucide contributors / Cole Bemis | ISC AND MIT | verbatim official Lucide 1.77.0 licence |
| apps/editor/assets/fonts/spellforce/*.svg | original icon paths | OpenForce project | GPL-3.0-or-later | authored 24 px grid glyphs: faction, spell, rune, monument, race crest, worker, hero, unit, building, item, mana, gold, wood, food, portal |
| apps/editor/assets/glossary.json | UI glossary | OpenForce project | GPL-3.0-or-later | game-data meanings and spec citations for property-row tooltips |
| apps/openforce/scenarios/fixtures/settingsload20/owner.cfg.txt | scenario fixture (settings) | OpenForce project | GPL-3.0-or-later | authored text: a player's 2026-11-26 settings (Facial Off, Lighting High, ...) as the settings-load scenario reads them; no game data |
| apps/openforce/scenarios/fixtures/mods_factionai26/mod/ai/profiles.json | fixture | OpenForce project | GPL-3.0-or-later | authored: an AI profile of the fixture mod |
| apps/openforce/scenarios/fixtures/mods_factionai26/mod/sfmod.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the manifest of the fixture mod |
| apps/openforce/scenarios/fixtures/mods_factionai26/mods.json | fixture | OpenForce project | GPL-3.0-or-later | authored: the mods list of the faction editor's AI scenario |
| apps/editor/scenarios/fixtures/movie/videos/tile_fixture.h264 | fixture | OpenForce project | GPL-3.0-or-later | authored: one 128 x 72 picture of colour bars, encoded by `write_movie_tile_fixture` (no game data) |
| apps/openforce/scenarios/fixtures/water_blend_r26.cfg.txt | scenario fixture (settings) | OpenForce project | GPL-3.0-or-later | authored text: the settings that touch the water (`water_blend_r26`) |
| apps/openforce/scenarios/fixtures/sun21_classic.cfg.txt | scenario fixture (settings) | OpenForce project | GPL-3.0-or-later | authored text: the Classic light preset the sun scenario plays; no game data |
| apps/openforce/scenarios/fixtures/chase29/avatar_off.cfg.txt | scenario fixture (settings) | OpenForce project | GPL-3.0-or-later | authored text: the avatar auto-attack setting its chase scenario plays; no game data |
| apps/openforce/scenarios/fixtures/weather25/adorn0.cfg.txt | scenario fixture (settings) | OpenForce project | GPL-3.0-or-later | authored text: the object-fade / plant-density settings its weather capture plays; no game data |
| apps/openforce/scenarios/fixtures/extreme33/saved_extreme.cfg.txt | scenario fixture (settings) | OpenForce project | GPL-3.0-or-later | authored text: a player's file holding Model quality Extreme (figure_segments_extreme32/33); no game data |
| apps/openforce/scenarios/fixtures/weather25/adorn3.cfg.txt | scenario fixture (settings) | OpenForce project | GPL-3.0-or-later | authored text: the object-fade / plant-density settings its weather capture plays; no game data |
| apps/openforce/scenarios/fixtures/weather25/objectfade100.cfg.txt | scenario fixture (settings) | OpenForce project | GPL-3.0-or-later | authored text: the object-fade / plant-density settings its weather capture plays; no game data |
| apps/openforce/scenarios/fixtures/weather25/objectfade53.cfg.txt | scenario fixture (settings) | OpenForce project | GPL-3.0-or-later | authored text: the object-fade / plant-density settings its weather capture plays; no game data |

The committed icon font is the one registered exception to the old “no fonts or icons” policy: it
is a small, pinned, licensed UI subset embedded in the editor, not game data. Its source paths and
licence are committed beside it; `tools/editor_icons.py` rebuilds it.

The corpora that the corpus tests read live outside the repository at `SPELLFORCE_INSTALL` /
`SPELLFORCE_CORPUS`; nothing from them is committed, and a corpus test skips when its
variables are unset.
