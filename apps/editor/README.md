# `editor` — the OpenForce modding suite

The editor application (`openforce-editor`): an egui + wgpu window beside the game that edits a
`.sfedit` project and packs the result as a mod. One project is the mod's folder; a start page
shows the recent projects, the templates and the game folder. Its
sections are **Maps** (terrain, tiles, water, the minimap, placing entities), **Campaign**,
**Cutscenes**, **Game data** (units, items, spells, buildings, factions), **Factions**, **Spells**,
**Effects**, **Scripts** (code or blocks), **Assets** (import) and **Project** (id, name, version,
dependencies, content files, package); **Settings** holds the game folder, interface scale,
autosave and the recent projects.

**How to use it: [`docs/EDITOR-GUIDE.md`](../../docs/EDITOR-GUIDE.md).** A project is a `.sfedit`
file and a map is a `.sfmap` file; the guide's "Working with a project" (section 7) covers both.
The section list and its per-section state are `src/sections.rs` and the tabs under `src/`
(`terrain/`, `dbedit/`, `place/`, `campaign/`, `cinematic/`, `script/`, `package/`, …).

## Running

```powershell
cargo run -p editor
cargo run -p editor -- --project path/to/demo.sfedit
cargo run -p editor -- --capture shell.png --frames 3            # bounded capture, then close
cargo run -p editor -- --capture shell.png --section Terrain     # a section's view
cargo run -p editor -- --capture shell.png --width 1920 --height 1080
# A scripted run: one step per frame, then the capture (open/save round-trip proof)
cargo run -p editor -- --capture saved.png --frames 6 --script "save:out/demo.sfedit;confirm"
cargo run -p editor -- --capture opened.png --frames 6 --script "open:out/demo.sfedit;confirm"
```

Steps are `open:PATH`, `save:PATH`, `confirm` (a dialog's OK or Create), `saveproject` (the one
Save, Ctrl+S: everything dirty and every staged file), `close` (Close the project),
`quit` (Close the editor), `windowclose` (a platform window-close request),
`guard:save|discard|cancel` (the save-first question's three answers), `section:NAME`, `start`
(the start page), `newproject[:NAME,FOLDER[,TEMPLATE]]`, `settings[:snapshots]`, `autosave` and
`restore:STAMP`, separated by `;`. `--settings FILE` points a run at its own settings file, so a
capture can show a restored session. The steps drive the same code the buttons run, so a scripted
run cannot disagree with a click. `--help` lists the whole vocabulary (map, data, catalog, place,
cinematic, script, check, export, install, …).

A scripted run also drives the shell's own windows, which is how the editor's shell captures are made:

```powershell
# The command palette, filtered and picked
--script "palette:type=save;palette:pick=0"
# Go to anything: type a row's name, open it in Game data
--script "goto:type=Orc Grunt;goto:pick=0"
# The F1 overlay
--script "keys:open"
# Rebind Save to F6, then press F6 as the keyboard would (a real egui key event)
--script "keys:rebind=project.save,F6;press:F6"
```

`palette:` and `goto:` take `open`, `close`, `type=TEXT`, `up`, `down`, `pick=N`; `keys:` takes
`open`, `close`, `rebind=ID,CHORD`, `reset=ID`, `reset-all`; `press:CHORD` hands the next frame a
key event. Set `OPENFORCE_EDITOR_SETTINGS` to a file under `target\` so a scripted rebind does not
edit your own settings.

## The archive-only install (0.1.6)

Since 0.1.6 an installation holds `.ofpak` archives only (`base.ofpak`, the folder packs,
`patches/`, `mods/`) beside the loose `data/`, `script/` and `modding/`. The editor reads all of
it through the game's resolver (`src/install.rs`: `sf_install`'s search, the game's curated-folder
pointer, `sf_assets::gamedata::mount_install_base`, `sf_mod`'s layers), and a scenario can prove
it in the real window:

```powershell
# SPELLFORCE_INSTALL names the archive-only install; no SPELLFORCE_CORPUS.
cargo run -p editor -- --capture map.png --frames 10 `
  --script "map:<install>/map/campaign/000_Greyfell.map;wait:2"
cargo run -p editor -- --capture data.png --frames 14 --section Data `
  --script "data:load=<install>;data:kind=units;data:row=117;wait:2"
cargo run -p editor -- --capture cine.png --frames 20 --section Cinematics `
  --script "cinematic:<install>;cinematic:open=p63/n0_CutsceneTheBeginning.lua;cinematic:map=63;cinematic:time=1.2;cinematic:play;wait:4"
cargo run -p editor -- --capture script.png --frames 8 --section Scripts `
  --script "script:<install>/modding/Original Scripts/script/p63/n0_CutsceneTheBeginning.lua"
cargo run -p editor -- --capture package.png --frames 10 --section "Mod settings" `
  --script "check:<mod>;export:<mod>,<out>;install:<out>/<id>-<version>.ofpak,<install>/mods;wait:1"
```

The headless counterpart is `install::tests::every_editor_reader_finds_a_packed_install_alone`
(and the scan `crates/sf-assets/tests/packed_layout.rs::the_editors_reads_go_through_the_install_resolver`).

## Fonts and the window

egui's bundled fonts come from the `default_fonts` feature; without it every family is empty and
every character draws as a box. `shell::editor_context` lays out a probe string before the window
opens and refuses a context whose glyphs are all the same synthetic box (the test
`a_context_without_fonts_is_refused` keeps the guard honest). The window setup mirrors the
renderer's windowed front (`sf-render::window`, `sf-render::live_window`), and `--capture` reads the
**presented** surface back, so the picture is the window's own.
