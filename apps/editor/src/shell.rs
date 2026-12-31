// SPDX-License-Identifier: GPL-3.0-or-later
//! The window: a `winit` window with a `wgpu` surface, the editor's panels on top.
//!
//! The setup mirrors the renderer's windowed front (`sf-render::window`, `sf-render::live_window`)
//! line for line where it can: one `GpuContext` (`sf_render::GpuContext::create`), the surface
//! configured from the adapter's capabilities (sRGB, FIFO present, the surface's own alpha mode),
//! the size clamped to the device's maximum texture dimension, and a resize that reconfigures the
//! surface. What differs is the content: the editor draws its panels with `egui` over a dark
//! background, and later milestones draw the map's 3D preview behind them through the same
//! `GpuRenderer` the game uses.
//!
//! # Input
//!
//! `egui-winit` translates the window events (pointer, keys, text, wheel, focus, clipboard, IME)
//! into egui's own input; the editor only keeps the events egui does not own (close, resize,
//! redraw). The surface, the device and the present path stay the editor's own.
//!
//! # Fonts
//!
//! egui's bundled fonts come from the `default_fonts` feature. Without it every family is empty
//! and every character draws as the synthetic "tofu" box; [`check_fonts`] refuses to open a window
//! that would show nothing but boxes.
//!
//! # Bounded capture
//!
//! `--capture PATH [--frames N] [--section NAME]` draws the shell, writes the window to `PATH` as a
//! PNG (the same `sf_render::write_png` the capture path uses) and closes. That is how the shell
//! is proven in the real window: the picture is read back from the presented surface, not drawn
//! by a separate offscreen path. `--capture-dir DIR` with `capture:NAME` steps takes several
//! pictures of one scripted run, and `--frames` counts the settle frames after the script's last
//! step (`EDITOR-PROOF-1`: a `wait:` holds as many frames as the wall clock
//! gives it, so a frame count from the start ended the run before its later steps ran).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui_wgpu::{Renderer as EguiRenderer, ScreenDescriptor};
use egui_winit::State as EguiWinit;
use sf_render::{err, ErrorKind, GpuContext, R};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::app::{window_title, Action, Editor, Notice};
use crate::sections::{locate, Route, Tab};

/// The window the editor opens with: 1600x900 logical pixels, a 1080p screen's working area.
pub const DEFAULT_WIDTH: u32 = 1600;
pub const DEFAULT_HEIGHT: u32 = 900;

/// How the editor was started.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// A project to open at start.
    pub project: Option<PathBuf>,
    /// Build the Undead example into this folder at start and open the project it writes
    /// (GAMEDATA-UNDEAD item 3b, the command-line entrance).
    pub undead_example: Option<PathBuf>,
    /// The settings file to use instead of the machine's own (a scripted run's session file).
    pub settings: Option<PathBuf>,
    /// Write the shell to this PNG and close.
    pub capture: Option<PathBuf>,
    /// Frames to draw before the capture (default 3: the panels are laid out and settled). With a
    /// `--script`, the settle frames are counted after the script's last step, never from the
    /// start: a `wait:` holds as many frames as the wall clock gives it, and counting from the
    /// start ended the run before its later steps ran (`EDITOR-PROOF-1`).
    pub frames: Option<u64>,
    /// Where a `capture:NAME` step writes `NN_NAME.png` (a scenario run's own folder). A scripted
    /// run can take several pictures, unlike the single `--capture` at the end.
    pub capture_dir: Option<PathBuf>,
    /// The tab to show at start (a tab name, or an old navigation name).
    pub section: Option<String>,
    /// The window size in logical pixels.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// A scripted run's steps, carried out one per frame before the capture; the run ends with the
    /// last step and its settle frames, never at a frame count a `wait:` happened to fill.
    pub script: Vec<Step>,
    /// `--fps N`: run a free-running window (no capture) for N seconds and report the frame
    /// rate, then close. The measurement the report's viewport cost comes from.
    pub fps_seconds: Option<f32>,
}

/// Every scripted-run step word with its argument shape: one list for `--help` and for the
/// unknown-step error, so the two cannot drift apart.
macro_rules! step_words {
    () => {
        "open:PATH, save:PATH, confirm, tab:NAME (also section:NAME), map:PATH, openmap[:PATH], \
         start, newproject[:NAME,FOLDER[,TEMPLATE]], newmap[:open|create|cancel|side=,tile=,height=,climate=,path=], settings[:snapshots|keys|page=ID|search=TEXT], autosave, restore:STAMP, \
         brush:KIND,RADIUS,STRENGTH, paint:X,Y[,SECONDS], stroke, undo, redo, \
         view:textured|tiles, savemap:PATH, play, playstop, playmenu, saveproject, close, quit, windowclose, \
         guard:save|discard|cancel, wait:SECONDS, capture:NAME, probe:KEY, \
         terrain:STEP (tool=height|paint|water|measure, view=textured|tiles, overlay=none|passability, \
         ground=, tile=N, paintsize=, paint=X,Y, measure=X,Y|none, lintmarks=on|off, lint, hover=, water=...), \
         strip:TOOL (select|sculpt|paint|water|measure|place|startpoints|portals), \
         data:STEP (load=, kind=, row=, jump=CHUNK,KEY, search=, placed=, changed=, family=all, newfaction=SOURCE[:NAME]|blank[:NAME]), \
         faction:STEP (load=, race=, tab=overview|roster|buildings|economy|relations|ai, select=[unit:]ID, search=, wizard=, new=SOURCE[:NAME]|blank[:NAME], place-start-kit[=SEAT], scroll=N), undead:open[=FOLDER] (build the Undead example from your install and open it), \
         catalog:STEP (load=, kind=, search=, category=, placed=), \
         place:STEP (pick:, drag:, drop, favourite:, select:, selectfirst:, at:, rotate:, delete, copy, paste:X,Y, duplicate, undo, redo, focus:, hover:), \
         particles:STEP (install=, copy=, cue=, new=, play, select=, count=, open=, dialog[=], confirm), \
         database:INSTALL, row:KEY, dock:TAB[,HEIGHT] (problems|history|output), \
         history:jump=INDEX, problems:go=SOURCE,INDEX (map|package|quest|script|faction), \
         problems:fix=SOURCE,INDEX, portrait:PATH, campaign:INSTALL, chain:FOLDER, npc:ID, savegame:PATH, \
         quests:STEP (map=, new=, select=, objective=, npc=, after=, flow, list, write, page=), \
         savequest:QUEST,STATE, linkunit, import:STEP (mesh=, path=), \
         assets:STEP (page=browse|import|skins|layouts|packs, kind=, source=mod|all, search=, select=N, \
         choose=N, extend=N, favourite, favonly=on|off, licence=LICENCE,AUTHOR[,ATTRIBUTION], \
         applylicence, usage, jump=N, gate=LICENCE,AUTHOR[,ATTRIBUTION], accept, add=PATH, import, \
         skins=KEY, layouts=STEM, remove=TARGET, pack=PATH, packselect=N, packremove, \
         packreplace=PATH, packadd=NAME,PATH, packextract=DIR, packsave=PATH), \
         media:STEP (open, page=, search=, category=, play=, stop, loop=, volume=, video=, pause, resume, seek=), original:STEP (open, close, out=, folder=, convert=, gamedata=, stub=, run, check=on|off), spells:STEP (load=, line=, set=SPELL,FIELD,VALUE, cue=LINE,KIND,NAME, effect=LINE,KIND, preview=LINE,KIND[,SECONDS|peak], stop), layout:STEP (open, screen=, select=, move=, size=, bind=, reset=, save), \
         cinematic:INSTALL, cutscene:PLATFORM/NAME, script:PATH (block view), \
         scripts:STEP (open=, type=, check, save, mode=code|blocks, filter=, undo, redo), \
         check:DIR, export:DIR,OUT_DIR, publish:STEP (publisher=, out=, originals=, password=, \
         createkey, name=, summary=, description=, authors=, licence=, redistributable=, kind=, \
         tags=, homepage=, urls=, requires=, changelog=, focus=, release), \
         install:PKG,MODS_DIR, palette:STEP (open, close, type=, up, down, pick=N), \
         goto:STEP (the same, for Ctrl+P), keys:STEP (open, close, rebind=ID,CHORD, reset=ID, \
         reset-all), press:CHORD, type:TEXT, hold:CHORD, release:CHORD, pointer:X,Y|none, click:X,Y, zoom:FACTOR"
    };
}

/// One step of a scripted run: the shell's own actions, so a capture can show a dialog, a save
/// and the project it wrote without a person at the keyboard.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// File → Open…, with the dialog's path field pre-filled.
    OpenDialog(String),
    /// File → Save as…, with the dialog's path field pre-filled.
    SaveDialog(String),
    /// Press the dialog's OK button.
    Confirm,
    /// Select a tab: `tab:NAME` (a tab's own name, or an old navigation name).
    Tab(String),
    /// File → Open map…, with the dialog's path field pre-filled, then its OK.
    Map(String),
    /// File → Open map…, with the dialog's path field pre-filled when given, and no OK: the
    /// picker stays open for a capture of what it lists.
    OpenMapDialog(Option<String>),
    /// The brush: `brush:KIND,RADIUS,STRENGTH` (raise, lower, smooth, flatten).
    Brush(String),
    /// One brush step at a cell: `paint:X,Y,SECONDS`.
    Paint(u16, u16, f32),
    /// End the stroke (what releasing the pointer does).
    Stroke,
    /// Ctrl+Z.
    Undo,
    /// Ctrl+Y.
    Redo,
    /// The view mode: `view:textured` or `view:tiles`.
    View(String),
    /// The terrain panel's Save map button.
    SaveMap(String),
    /// The terrain panel's Play in game button.
    Play,
    /// End the game the Play button started (a scripted run never leaves one behind).
    PlayStop,
    /// The Play split button's arrow menu (the same state the arrow's click sets): `playmenu`,
    /// then `wait 1s; capture play_menu` shows the popup at the arrow (EDT-11).
    PlayMenu,
    /// The one Save (Ctrl+S): the project, every editor's typed-in edits and the files they
    /// staged into the project's folder (UX-07).
    SaveProject,
    /// Answer the save-first question: `guard:save`, `guard:discard` or `guard:cancel` (UX-07).
    Guard(crate::app::GuardAnswer),
    /// Close the open project (the chip menu's Close the project): asks first when edits wait.
    Close,
    /// Close the editor (the chip menu's Close the editor): asks first when edits wait.
    Quit,
    /// A platform window-close request, through the same question (`App::close_requested`).
    WindowClose,
    /// Wait: `wait:SECONDS` (the run holds the frame until the wall clock passes it).
    Wait(f32),
    /// Write the window as `NN_NAME.png` into the run's `--capture-dir` folder:
    /// `capture:spells_view`. The frame it names is the one drawn after this step's state changes,
    /// so a scenario can take several pictures of one run.
    Capture(String),
    /// Print a state value as `editor-probe: KEY = VALUE` on stdout: `probe:tab`. A scenario
    /// runner reads the lines and checks them (`expect` in `apps/editor/scenarios`).
    Probe(String),
    /// One step of the terrain panel's own vocabulary: `terrain:tool=paint`, `terrain:overlay=
    /// passability`, `terrain:tile=N`, `terrain:paint=X,Y`, `terrain:measure=X,Y`,
    /// `terrain:lintmarks=on`, `terrain:lint`
    /// (`crate::terrain::ui::TerrainEditor::apply_step` lists them).
    Terrain(String),
    /// One step of the tool strip's vocabulary: `strip:paint`, `strip:startpoints`, `strip:select`
    /// (`crate::terrain::tool_strip::MapTool::from_name`), carried out exactly as a click is
    /// (UX-15).
    Strip(String),
    /// One step of the Data tab's own vocabulary: `data:load=INSTALL`, `data:kind=units`,
    /// `data:row=117`, `data:search=orc`, `data:placed=1`, `data:changed=1`
    /// (`crate::dbedit::DataState::apply_step` lists them).
    Data(String),
    /// One step of the faction editor's vocabulary (UX-11): `faction:load=INSTALL`,
    /// `faction:race=1`, `faction:tab=roster`, `faction:select=BUILDING`, `faction:search=elf`,
    /// `faction:wizard=SOURCE[:NAME]`, `faction:new=SOURCE[:NAME]` or `faction:new=blank[:NAME]`
    /// (`crate::app::Editor::faction_step`).
    Faction(String),
    /// The Undead example's entrance (GAMEDATA-UNDEAD item 3): `undead:open` opens the folder
    /// ask (a script answers it with `confirm`), `undead:open=FOLDER` names the folder, like a
    /// person's OK.
    Undead(String),
    /// One step of the catalogue's vocabulary: `catalog:load=INSTALL`, `catalog:kind=buildings`,
    /// `catalog:search=orc`, `catalog:category=race:human`, `catalog:placed=1`
    /// (`crate::catalog::apply_step`).
    Catalog(String),
    /// One step of the placement records' vocabulary: `place:pick:buildings:30`,
    /// `place:at:X,Y`, `place:select:X,Y`, `place:rotate:DEGREES`, `place:delete`,
    /// `place:undo` … (`crate::place::script_step` lists them all).
    Place(String),
    /// One step of the particle editor's vocabulary: `particles:install=INSTALL`,
    /// `particles:copy=NAME`, `particles:cue=LINE,KIND`, `particles:new=NAME`, `particles:play`,
    /// `particles:select=PATH` (`crate::particles::ParticlesState::apply_step`).
    Particles(String),
    /// Load `<INSTALL>/data/GameData.cff` into the Data tab: `database:INSTALL`.
    Database(String),
    /// Load the campaign editor from `<INSTALL>` (and the project's mod): `campaign:INSTALL`.
    Campaign(String),
    /// Show a campaign folder's chain in the campaign editor (after `campaign:INSTALL`):
    /// `chain:EmberRoad`.
    Chain(String),
    /// Open an NPC's dialog in the campaign editor (after `campaign:INSTALL`): `npc:ID`.
    Npc(u32),
    /// One step of the quest editor and map progression pages (after `campaign:INSTALL`):
    /// `quests:map=901`, `quests:new=Name`, `quests:page=progression` (`QuestUi::apply_step`).
    Quests(String),
    /// Open a save game's quest book under the campaign editor: `savegame:PATH` (use a copy
    /// under `target\`; the editor writes edits to a new file, never over the source).
    Savegame(String),
    /// Stage a quest state change in the open save (preview only, nothing applied):
    /// `savequest:QUEST,STATE` (states as QUEST-01-2: 0 unknown .. 4 solved).
    Savequest(u32, u32),
    /// The Campaign tab's "Select the unit on the map" button (the link-unit form): `linkunit`.
    /// The next Campaign frame shows the Map tab and focuses the unit's Story character field.
    LinkUnit,
    /// One step of the import panel's vocabulary: `import:mesh=KIND,ID[,FIELD[,STEM]]`,
    /// `import:path=FILE` (`crate::import::view::ImportState::apply_step`).
    Import(String),
    /// One step of the Assets hub's vocabulary (UX-20): `assets:page=import`, `assets:kind=sounds`,
    /// `assets:gate=CC0,Author`, `assets:accept`, `assets:add=FILE`, `assets:import`,
    /// `assets:skins=main-menu` (`crate::assets::AssetsState::apply_step`).
    Assets(String),
    /// One step of the media window's vocabulary: `media:open`, `media:play=step_titan_01`,
    /// `media:video=intro`, `media:seek=30` (`crate::media::MediaState::apply_step`).
    Media(String),
    /// One step of the export-for-the-original window: `original:open`, `original:out=DIR`,
    /// `original:gamedata=1`, `original:run`, `original:check=on`
    /// (`crate::original::OriginalState::apply_step`).
    Original(String),
    /// One step of the spell editor's vocabulary: `spells:load=INSTALL`, `spells:line=ID`,
    /// `spells:set=SPELL,FIELD,VALUE`, `spells:cue=LINE,KIND,NAME`, `spells:effect=LINE,KIND`,
    /// `spells:preview=LINE,KIND[,SECONDS|peak]`, `spells:stop`
    /// (`crate::spells::SpellEditState::apply_step`).
    Spells(String),
    /// One step of the UI layout panel's vocabulary: `layout:open`, `layout:move=NAME,X,Y`,
    /// `layout:bind=NAME,COMMAND`, `layout:save` (`crate::uilayout::LayoutState::apply_step`).
    Layout(String),
    /// Load the cutscene timeline from `<INSTALL>`'s scripts: `cinematic:INSTALL`.
    Cinematic(String),
    /// Open one cutscene of the loaded install: `cutscene:PLATFORM/NAME`
    /// (e.g. `cutscene:p63/n0_CutsceneTheBeginning.lua`).
    Cutscene(u32, String),
    /// Open a script in the script editor, in block view: `script:PATH`.
    Script(String),
    /// One step of the block view's own vocabulary: `blocks:filter=TEXT`, `blocks:insert=NAME`,
    /// `blocks:preset=TITLE`, `blocks:pick=FIELD`, `blocks:rename=OLD,NEW`
    /// (`crate::script::view::ScriptEditState::apply_blocks_step` lists them).
    Blocks(String),
    /// One step of the script editor's own vocabulary (UX-19): `scripts:open=PATH`,
    /// `scripts:type=TEXT`, `scripts:check`, `scripts:save`, `scripts:mode=code|blocks`,
    /// `scripts:filter=TEXT`, plus `scripts:undo` and `scripts:redo`, which go through the project
    /// History exactly as Ctrl+Z does (`crate::script::view::ScriptEditState::apply_step`).
    Scripts(String),
    /// Write the Data tab's 3-D preview as a portrait PNG: `portrait:PATH` (after a frame with
    /// the row shown, e.g. `row:117;wait:1;portrait:...`).
    Portrait(String),
    /// Check the mod folder (or `.sfedit` file) as the package panel's Check does: `check:DIR`.
    /// The install for the conflict check is the editor's (`SPELLFORCE_INSTALL`).
    Check(String),
    /// Pack the mod as an `.ofpak` into a folder (under `target\`): `export:DIR,OUT_DIR`.
    Export(String, String),
    /// Install an `.ofpak` into a mods folder (the panel's Install button): `install:PKG,MODS_DIR`.
    Install(String, String),
    /// One step of the package panel's publish vocabulary (`publish:STEP` in the editor script:
    /// `publisher=`, `out=`, `originals=`, `password=`, `createkey`, the release fields
    /// `name=`, `summary=`, …, `focus=`, and `release` for the Publish release action;
    /// `crate::package::PackageState::apply_step` lists them).
    Publish(String),
    /// The dock's tab was picked by a script (`dock:output`), with an optional pinned height
    /// (`dock:problems,280`) so a capture shows more than the default three rows.
    Dock(String),
    /// A click on a step of the project History: `history:jump=INDEX` (0-based, the step becomes
    /// the last applied one).
    History(String),
    /// A Problems row's button was pressed by a script: `problems:go=map,0` (the first map row's
    /// Go), `problems:fix=package,0` (the first package row's Fix).
    Problems(String),
    /// One step of the Project hub's own vocabulary (UX-22): `hub:refresh`, `hub:check`,
    /// `hub:target=map|campaign|free-game`, `hub:map=PATH`, `hub:install=PATH`,
    /// `hub:language=N` (`crate::hub::Editor::hub_step`).
    Hub(String),
    /// Select a row of the Data tab's shown category by its key: `row:KEY`.
    Row(i64),
    /// One step of the palette's vocabulary: `palette:open`, `palette:type=TEXT`, `palette:down`,
    /// `palette:up`, `palette:pick=N`, `palette:close` (`crate::app::Editor::palette_step`).
    Palette(String),
    /// The same vocabulary for Go to anything (Ctrl+P).
    Goto(String),
    /// One step of the shortcut overlay's vocabulary: `keys:open`, `keys:close`,
    /// `keys:rebind=ID,CHORD`, `keys:reset=ID`, `keys:reset-all`
    /// (`crate::app::Editor::keys_step`).
    Keys(String),
    /// Press a key the way the keyboard would: `press:F6`, `press:Ctrl+K`
    /// (`crate::ui::shortcuts::Chord::parse`). The next frame gets it as an input event, so a
    /// scripted run proves the same key path a person uses.
    Press(String),
    /// Type text into the focused field: `type:orc`. The next frame gets it as egui's own text
    /// event, as a keyboard's typing arrives.
    Type(String),
    /// Hold a key down from now on (`hold:W`): every frame gets its press event, until
    /// `release:W`. A scenario uses it to prove held camera keys while a field is focused.
    Hold(String),
    /// Let a held key go (`release:W`).
    Release(String),
    /// Put the pointer at `X,Y` (window points) for the rest of the run: `pointer:672,174`. The
    /// pointer sits there, so a capture can show a hover, a tooltip or a window under it. It is
    /// released by `pointer:none`.
    Pointer(String),
    /// Click the widget under `X,Y` (window points): `click:672,174`. The press and the release
    /// arrive as ordinary pointer events in one frame, so the widget is clicked exactly as a
    /// person's press would click it.
    Click(egui::Pos2),
    /// Zoom the map's camera: `zoom:2.5` multiplies the eye-to-target distance by the factor
    /// (so `zoom:0.2` is a close capture of one placed building, not the whole map).
    Zoom(f32),
    /// Show the start page (UX-03): recent projects, templates, the game folder.
    StartPage,
    /// The New-project dialog: `newproject` opens it, `newproject:NAME,FOLDER[,TEMPLATE]` fills
    /// it and presses Create (through the dialog's own check, like `confirm`), and writes the
    /// project, so no following `confirm` is needed.
    NewProject(Option<String>),
    /// The New map dialog (EDAUD-47): `newmap:open`, `newmap:side=512,tile=9,height=40,
    /// climate=3,path=FILE` for its fields, `newmap:create` presses Create (the dialog's own
    /// check) and `newmap:cancel` closes it.
    NewMap(String),
    /// The Settings tab (UX-03): its snapshot list and/or shortcut list opened, optionally on a
    /// named page and with a search query: `settings:snapshots`, `settings:keys`,
    /// `settings:page=autosave`, `settings:search=language`.
    Settings {
        snapshots: bool,
        keys: bool,
        page: Option<String>,
        search: Option<String>,
    },
    /// Write an autosave snapshot now (the timer's own action).
    Autosave,
    /// Restore the snapshot with this folder name from the project's `.autosave`.
    Restore(String),
}

impl Step {
    fn parse(text: &str) -> Result<Step, String> {
        let (verb, rest) = text.split_once(':').unwrap_or((text, ""));
        let rest = rest.trim();
        let number = |s: &str, what: &str| -> Result<f32, String> {
            s.parse::<f32>()
                .map_err(|_| format!("{verb} needs a number for {what}: '{s}'"))
        };
        match verb.trim() {
            "open" if !rest.is_empty() => Ok(Step::OpenDialog(rest.to_string())),
            "save" if !rest.is_empty() => Ok(Step::SaveDialog(rest.to_string())),
            "confirm" => Ok(Step::Confirm),
            "section" if !rest.is_empty() => Ok(Step::Tab(rest.to_string())),
            "tab" if !rest.is_empty() => Ok(Step::Tab(rest.to_string())),
            "map" if !rest.is_empty() => Ok(Step::Map(rest.to_string())),
            "openmap" => Ok(Step::OpenMapDialog(
                (!rest.is_empty()).then(|| rest.to_string()),
            )),
            "brush" if !rest.is_empty() => Ok(Step::Brush(rest.to_string())),
            "paint" => {
                let parts: Vec<&str> = rest.split(',').map(str::trim).collect();
                let (Some(x), Some(y)) = (parts.first(), parts.get(1)) else {
                    return Err(format!("paint needs X,Y[,SECONDS]: {text}"));
                };
                let x: u16 = x.parse().map_err(|_| format!("paint: bad x '{x}'"))?;
                let y: u16 = y.parse().map_err(|_| format!("paint: bad y '{y}'"))?;
                let dt = match parts.get(2) {
                    Some(s) => number(s, "seconds")?,
                    None => 0.1,
                };
                Ok(Step::Paint(x, y, dt))
            }
            "stroke" => Ok(Step::Stroke),
            "undo" => Ok(Step::Undo),
            "redo" => Ok(Step::Redo),
            "view" if !rest.is_empty() => Ok(Step::View(rest.to_string())),
            "savemap" if !rest.is_empty() => Ok(Step::SaveMap(rest.to_string())),
            "play" => Ok(Step::Play),
            "playstop" => Ok(Step::PlayStop),
            "playmenu" => Ok(Step::PlayMenu),
            "saveproject" => Ok(Step::SaveProject),
            "guard" => match rest.to_ascii_lowercase().as_str() {
                "save" => Ok(Step::Guard(crate::app::GuardAnswer::Save)),
                "discard" => Ok(Step::Guard(crate::app::GuardAnswer::Discard)),
                "cancel" => Ok(Step::Guard(crate::app::GuardAnswer::Cancel)),
                other => Err(format!("guard takes save, discard or cancel: '{other}'")),
            },
            "close" => Ok(Step::Close),
            "quit" => Ok(Step::Quit),
            "windowclose" => Ok(Step::WindowClose),
            "wait" if !rest.is_empty() => Ok(Step::Wait(number(rest, "seconds")?)),
            "capture" if !rest.is_empty() => Ok(Step::Capture(rest.to_string())),
            "probe" if !rest.is_empty() => Ok(Step::Probe(rest.to_string())),
            "terrain" if !rest.is_empty() => Ok(Step::Terrain(rest.to_string())),
            "strip" if !rest.is_empty() => Ok(Step::Strip(rest.to_string())),
            "data" if !rest.is_empty() => Ok(Step::Data(rest.to_string())),
            "faction" if !rest.is_empty() => Ok(Step::Faction(rest.to_string())),
            // The Undead example's entrance in a script (GAMEDATA-UNDEAD item 3): `undead:open`
            // opens the folder ask (a script answers it with `confirm`), `undead:open=FOLDER`
            // presses it with FOLDER typed in, like a person's OK.
            "undead" if !rest.is_empty() => Ok(Step::Undead(rest.to_string())),
            "catalog" if !rest.is_empty() => Ok(Step::Catalog(rest.to_string())),
            "place" if !rest.is_empty() => Ok(Step::Place(rest.to_string())),
            "particles" if !rest.is_empty() => Ok(Step::Particles(rest.to_string())),
            "database" if !rest.is_empty() => Ok(Step::Database(rest.to_string())),
            "dock" if !rest.is_empty() => Ok(Step::Dock(rest.to_string())),
            "history" if !rest.is_empty() => Ok(Step::History(rest.to_string())),
            "problems" if !rest.is_empty() => Ok(Step::Problems(rest.to_string())),
            "hub" if !rest.is_empty() => Ok(Step::Hub(rest.to_string())),
            "campaign" if !rest.is_empty() => Ok(Step::Campaign(rest.to_string())),
            "chain" if !rest.is_empty() => Ok(Step::Chain(rest.to_string())),
            "quests" if !rest.is_empty() => Ok(Step::Quests(rest.to_string())),
            "portrait" if !rest.is_empty() => Ok(Step::Portrait(rest.to_string())),
            "row" if !rest.is_empty() => rest
                .parse::<i64>()
                .map(Step::Row)
                .map_err(|_| format!("row needs a whole-number key: '{rest}'")),
            "npc" if !rest.is_empty() => rest
                .parse::<u32>()
                .map(Step::Npc)
                .map_err(|_| format!("npc needs a whole-number id: '{rest}'")),
            "savegame" if !rest.is_empty() => Ok(Step::Savegame(rest.to_string())),
            "start" => Ok(Step::StartPage),
            "newproject" => Ok(Step::NewProject(
                (!rest.is_empty()).then(|| rest.to_string()),
            )),
            "newmap" => Ok(Step::NewMap(rest.to_string())),
            "settings" => {
                let mut snapshots = false;
                let mut keys = false;
                let mut page = None;
                let mut search = None;
                for part in rest.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    if part.eq_ignore_ascii_case("snapshots") {
                        snapshots = true;
                    } else if part.eq_ignore_ascii_case("keys") {
                        keys = true;
                    } else if let Some(value) = part.strip_prefix("page=") {
                        page = Some(value.trim().to_string());
                    } else if let Some(value) = part.strip_prefix("search=") {
                        search = Some(value.trim().to_string());
                    } else if rest.is_empty() {
                        break;
                    } else {
                        return Err(format!(
                            "settings takes snapshots, keys, page=ID or search=TEXT: '{part}'"
                        ));
                    }
                }
                Ok(Step::Settings {
                    snapshots,
                    keys,
                    page,
                    search,
                })
            }
            "snapshots" => Ok(Step::Settings {
                snapshots: true,
                keys: false,
                page: None,
                search: None,
            }),
            "autosave" => Ok(Step::Autosave),
            "restore" if !rest.is_empty() => Ok(Step::Restore(rest.to_string())),
            "check" if !rest.is_empty() => Ok(Step::Check(rest.to_string())),
            "export" => match rest.split_once(',') {
                Some((dir, out)) if !dir.trim().is_empty() && !out.trim().is_empty() => {
                    Ok(Step::Export(dir.trim().to_string(), out.trim().to_string()))
                }
                _ => Err(format!("export needs DIR,OUT_DIR: {text}")),
            },
            "install" => match rest.split_once(',') {
                Some((package, dir)) if !package.trim().is_empty() && !dir.trim().is_empty() => Ok(
                    Step::Install(package.trim().to_string(), dir.trim().to_string()),
                ),
                _ => Err(format!("install needs PKG,MODS_DIR: {text}")),
            },
            "publish" if !rest.is_empty() => Ok(Step::Publish(rest.to_string())),
            "import" if !rest.is_empty() => Ok(Step::Import(rest.to_string())),
            "assets" if !rest.is_empty() => Ok(Step::Assets(rest.to_string())),
            "palette" if !rest.is_empty() => Ok(Step::Palette(rest.to_string())),
            "goto" if !rest.is_empty() => Ok(Step::Goto(rest.to_string())),
            "keys" if !rest.is_empty() => Ok(Step::Keys(rest.to_string())),
            "press" if !rest.is_empty() => Ok(Step::Press(rest.to_string())),
            "type" if !rest.is_empty() => Ok(Step::Type(rest.to_string())),
            "hold" if !rest.is_empty() => Ok(Step::Hold(rest.to_string())),
            "release" if !rest.is_empty() => Ok(Step::Release(rest.to_string())),
            "pointer" if !rest.is_empty() => Ok(Step::Pointer(rest.to_string())),
            "click" if !rest.is_empty() => {
                let parts: Vec<&str> = rest.split(',').map(str::trim).collect();
                let x = parts.first().and_then(|x| x.parse::<f32>().ok());
                let y = parts.get(1).and_then(|y| y.parse::<f32>().ok());
                match (x, y) {
                    (Some(x), Some(y)) if x.is_finite() && y.is_finite() => {
                        Ok(Step::Click(egui::pos2(x, y)))
                    }
                    _ => Err(format!("click needs X,Y in window points: {text}")),
                }
            }
            "zoom" if !rest.is_empty() => rest
                .parse::<f32>()
                .ok()
                .filter(|f| f.is_finite() && *f > 0.0)
                .map(Step::Zoom)
                .ok_or_else(|| format!("zoom needs a positive factor: {text}")),
            "media" if !rest.is_empty() => Ok(Step::Media(rest.to_string())),
            "original" if !rest.is_empty() => Ok(Step::Original(rest.to_string())),
            "spells" if !rest.is_empty() => Ok(Step::Spells(rest.to_string())),
            "layout" if !rest.is_empty() => Ok(Step::Layout(rest.to_string())),
            "cinematic" if !rest.is_empty() => Ok(Step::Cinematic(rest.to_string())),
            "script" if !rest.is_empty() => Ok(Step::Script(rest.to_string())),
            "blocks" if !rest.is_empty() => Ok(Step::Blocks(rest.to_string())),
            "scripts" if !rest.is_empty() => Ok(Step::Scripts(rest.to_string())),
            "cutscene" => {
                let parsed = rest.split_once('/').and_then(|(platform, name)| {
                    let platform = platform.trim();
                    let digits = platform.strip_prefix(['p', 'P']).unwrap_or(platform);
                    let name = name.trim();
                    (!name.is_empty())
                        .then(|| Some((digits.parse().ok()?, name.to_string())))
                        .flatten()
                });
                match parsed {
                    Some((platform, name)) => Ok(Step::Cutscene(platform, name)),
                    None => Err(format!("cutscene needs PLATFORM/NAME: {text}")),
                }
            }
            "savequest" => {
                let parsed = rest
                    .split_once(',')
                    .and_then(|(q, s)| Some((q.trim().parse().ok()?, s.trim().parse().ok()?)));
                match parsed {
                    Some((quest, state)) => Ok(Step::Savequest(quest, state)),
                    None => Err(format!("savequest needs QUEST,STATE: {text}")),
                }
            }
            "linkunit" => Ok(Step::LinkUnit),
            "open" | "save" | "section" | "tab" | "map" | "brush" | "view" | "savemap" | "wait"
            | "terrain" | "data" | "faction" | "catalog" | "place" | "particles" | "database"
            | "undead" | "campaign" | "chain" | "portrait" | "row" | "npc" | "savegame"
            | "import" | "assets" | "media" | "original" | "spells" | "layout" | "cinematic"
            | "script" | "check" | "dock" | "history" | "problems" | "hub" | "palette" | "goto"
            | "keys" | "press" | "type" | "hold" | "release" | "pointer" | "click" | "zoom"
            | "restore" | "capture" | "probe" => {
                Err(format!("step '{verb}' needs a value: {text}"))
            }
            other => Err(format!(
                "unknown step '{other}'; known steps: {}",
                step_words!()
            )),
        }
    }
}

impl Options {
    /// Parse the command line (the arguments after the program name).
    pub fn parse(args: &[String]) -> Result<Options, String> {
        let mut options = Options::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let mut value = || {
                it.next()
                    .cloned()
                    .ok_or_else(|| format!("{arg} needs a value"))
            };
            match arg.as_str() {
                "--project" | "--open" => options.project = Some(PathBuf::from(value()?)),
                "--undead-example" => options.undead_example = Some(PathBuf::from(value()?)),
                "--settings" => options.settings = Some(PathBuf::from(value()?)),
                "--capture" => options.capture = Some(PathBuf::from(value()?)),
                "--capture-dir" => options.capture_dir = Some(PathBuf::from(value()?)),
                "--frames" => {
                    let n: u64 = value()?
                        .parse()
                        .map_err(|_| "--frames needs a whole number".to_string())?;
                    options.frames = Some(n.max(1));
                }
                "--section" => options.section = Some(value()?),
                "--script" => {
                    let text = value()?;
                    for step in text.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                        options.script.push(Step::parse(step)?);
                    }
                }
                "--width" => {
                    options.width = Some(
                        value()?
                            .parse()
                            .map_err(|_| "--width needs a whole number".to_string())?,
                    )
                }
                "--height" => {
                    options.height = Some(
                        value()?
                            .parse()
                            .map_err(|_| "--height needs a whole number".to_string())?,
                    )
                }
                "--fps" => {
                    options.fps_seconds = Some(
                        value()?
                            .parse::<f32>()
                            .map_err(|_| "--fps needs a number of seconds".to_string())?,
                    )
                }
                "--help" | "-h" => return Err(HELP.to_string()),
                other => return Err(format!("unknown option '{other}'\n\n{HELP}")),
            }
        }
        // A capture that names no frame count would wait for one that never comes.
        if (options.capture.is_some() || options.capture_dir.is_some()) && options.frames.is_none()
        {
            options.frames = Some(DEFAULT_CAPTURE_FRAMES);
        }
        Ok(options)
    }

    /// The tab named on the command line, if any (an old navigation name points at the tab that
    /// carries it now).
    fn section(&self) -> Option<Route> {
        let name = self.section.as_deref()?;
        locate(name)
    }
}

/// Frames drawn before a `--capture` that names no `--frames` (the panels are laid out by then).
pub const DEFAULT_CAPTURE_FRAMES: u64 = 3;

pub const HELP: &str = concat!(
    "openforce-editor — the modding suite shell (M-E0)\n\
     \n\
     USAGE:\n\
     \x20 openforce-editor [OPTIONS]\n\
     \n\
     OPTIONS:\n\
     \x20 --project FILE   open a .sfedit project at start\n\
     \x20 --undead-example DIR\n\
     \x20                  build the Undead example mod from your install into the (empty) folder\n\
     \x20                  DIR and open the project it writes\n\
     \x20 --settings FILE  use this settings file (game folder, session, autosave) instead of\n\
     \x20                  the machine's own\n\
     \x20 --section NAME   show a section at start (Maps, Campaign, Cutscenes, Game data,\n\
     \x20                  Factions, Spells, Effects, Scripts, Assets, Project; an old tab or\n\
     \x20                  navigation name such as Data, Cinematics, Mod settings or Terrain\n\
     \x20                  points at the section that carries it now)\n\
     \x20 --width N --height N  the window size in logical pixels (default 1600x900)\n\
     \x20 --capture FILE   draw the shell, write the window to FILE (PNG) and close\n\
     \x20 --frames N       frames to draw before the capture (default 3); with --script the N\n\
     \x20                  frames are drawn after the script's last step\n\
     \x20 --capture-dir DIR  where a scripted `capture:NAME` step writes NN_NAME.png; the run\n\
     \x20                  ends when its script has carried out every step\n\
     \x20 --script STEPS   a scripted run, one step per frame; steps are\n\
     \x20                  separated by ';':\n",
    step_words!(),
    "\n\
     \x20 --fps SECONDS    run the window free for SECONDS and report the frame rate, then close\n\
     \x20 --help"
);

/// The text the font check lays out: the editor's own words, not a test string.
pub const FONT_PROBE: &str = "OpenForce Editor — Mod settings";

/// Run the editor: the window until it closes, or the bounded capture.
pub fn run() -> R<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let options = match Options::parse(&argv) {
        Ok(options) => options,
        Err(text) => {
            println!("{text}");
            return Ok(());
        }
    };
    let event_loop =
        EventLoop::new().map_err(|e| err(ErrorKind::Io, format!("event loop: {e}")))?;
    let mut app = App::new(options);
    event_loop
        .run_app(&mut app)
        .map_err(|e| err(ErrorKind::Io, format!("winit run: {e}")))?;
    if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
        // Which tier the pictures came from (the renderer's own counters): the proof that a
        // packed install's converted textures and refined models were read.
        eprintln!(
            "editor: textures: {} HD, {} converted, {} raw; {} HD model{}",
            sf_render::curated::hd_loads(),
            sf_render::curated::converted_loads(),
            sf_render::curated::raw_loads(),
            sf_render::hd_models::hd_models_loaded(),
            crate::ui::widgets::plural_suffix(sf_render::hd_models::hd_models_loaded())
        );
    }
    match app.failure.take() {
        Some(message) => Err(err(ErrorKind::Io, message)),
        None => Ok(()),
    }
}

/// Build the egui context the editor draws with: the dark theme and a font check.
///
/// The check lays out [`FONT_PROBE`] and refuses a context whose fonts cannot draw it — an
/// empty family draws a box per character, and a window of boxes is worse than a loud error.
pub fn editor_context() -> R<egui::Context> {
    let ctx = egui::Context::default();
    ctx.set_visuals(egui::Visuals::dark());
    check_fonts(&ctx)?;
    Ok(ctx)
}

/// Whether the context's fonts can draw [`FONT_PROBE`] at the default body size.
///
/// The fonts exist only after a pass has started, so the probe runs as the first pass's body.
pub fn check_fonts(ctx: &egui::Context) -> R<()> {
    let mut missing = Vec::new();
    let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| {
        ctx.fonts_mut(|fonts| {
            let galley = fonts.layout_no_wrap(
                FONT_PROBE.to_owned(),
                egui::FontId::proportional(14.0),
                crate::ui::style::EMBER_FORGE.white,
            );
            for row in &galley.rows {
                // A family with no font at all lays every character out as one identical
                // synthetic box: the same atlas rectangle, the same advance. A real font's
                // glyphs never share both (the space has its own advance).
                let mut first: Option<([u16; 2], [u16; 2], f32)> = None;
                for glyph in &row.row.glyphs {
                    if glyph.chr.is_whitespace() {
                        continue;
                    }
                    let uv = (glyph.uv_rect.min, glyph.uv_rect.max);
                    let boxed = match first {
                        None => {
                            first = Some((uv.0, uv.1, glyph.advance_width));
                            false
                        }
                        Some((min, max, advance)) => {
                            uv == (min, max) && glyph.advance_width == advance
                        }
                    };
                    if boxed {
                        missing.push(glyph.chr);
                    }
                }
            }
        });
    });
    // The probe pass's textures are never uploaded; the delta set must be emptied to be dropped.
    output.textures_delta.clear();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(err(
            ErrorKind::Unsupported,
            format!(
                "the editor's fonts cannot draw {} character{} of {FONT_PROBE:?} (first: {:?}); \
                 build with egui's `default_fonts` feature",
                missing.len(),
                crate::ui::widgets::plural_suffix(missing.len()),
                missing.first()
            ),
        ))
    }
}

struct State {
    /// When egui's delayed repaint is due (`about_to_wait`).
    wake_at: Option<std::time::Instant>,
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    context: GpuContext,
    config: wgpu::SurfaceConfiguration,
    egui: egui::Context,
    /// The winit event translation.
    egui_winit: EguiWinit,
    renderer: EguiRenderer,
    /// `COPY_SRC` on the surface: the capture reads the presented picture back.
    can_capture: bool,
    /// The terrain editor's viewport: the game's renderer over the map's scene, drawn into the
    /// surface's colour and depth before egui's panels go on top.
    viewport: Option<Viewport>,
    /// The object library the built viewport's scene was made with (the editor's, or the
    /// build's own when the re-read had not landed yet): a re-read that landed after the build
    /// (the monument repair wrote the mod's sql_object.lua) drops the viewport, so the scene is
    /// built again with the fresh library (FACTION-01-6).
    built_library: Option<std::sync::Arc<sf_render::objects::ObjectLibrary>>,
}

/// The terrain editor's 3D viewport.
///
/// The scene is drawn into its own offscreen picture the size of the viewport's rectangle and
/// then blitted into that rectangle. `GpuRenderer::render_to` clears the whole target it is
/// given, so drawing it straight into the surface would wipe the panels (and the capture would
/// show the scene's clear colour wherever the panels leave nothing); the offscreen picture keeps
/// the scene inside its rectangle and leaves every other pixel alone.
struct Viewport {
    /// The game's renderer for the map's scene.
    renderer: sf_render::GpuRenderer,
    /// The scene the renderer was built from (its meshes are re-uploaded as the brush moves).
    scene: sf_render::Scene,
    /// The viewport's picture and its depth buffer, sized with the viewport's rectangle.
    target: Option<ViewportTarget>,
    /// The rectangle the picture was sized for, in physical pixels.
    size: (u32, u32),
    /// The frame rate's accounting (`--fps`).
    fps: FpsMeter,
    /// The tile layer the ground's cell textures were last written from, and the tile → texel
    /// table of the built surface: a tile stroke is written cell by cell, not rebuilt.
    ground: crate::ui::tile_watch::GroundWatch,
    /// What the built scene was made of, apart from the tile layer ([`scene_identity`]): a
    /// rebuild is skipped for a tile stroke only while this is unchanged.
    built_rest: u64,
    /// What registering a ground on its first use needs: the book of the build's ground, kept in
    /// step with the renderer's layers ([`register_missing_grounds`]).
    book: Option<crate::terrain::scene::GroundBook>,
    /// The object library a live placement draws new objects from, loaded on first use
    /// ([`crate::place::scene::refresh`]).
    place_library: Option<sf_render::objects::ObjectLibrary>,
    /// The version of the red refusal marks last written into the scene
    /// ([`crate::terrain::ui::TerrainEditor::refusal_marks`]).
    refusal_seen: u64,
}

/// The viewport's offscreen colour and depth, and the blit that puts them on the surface.
struct ViewportTarget {
    texture: wgpu::Texture,
    colour: wgpu::TextureView,
    depth: wgpu::TextureView,
    /// The blit: a full-rect triangle sampling the picture, drawn into the surface with the
    /// surface's own format.
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
}

impl ViewportTarget {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, width: u32, height: u32) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        let colour = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("editor viewport colour"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let texture = colour;
        let colour = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = create_depth(device, width, height);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("editor viewport blit"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("editor viewport blit"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("editor viewport blit"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&colour),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("editor viewport blit"),
            source: wgpu::ShaderSource::Wgsl(BLIT_SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("editor viewport blit"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("editor viewport blit"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        ViewportTarget {
            texture,
            colour,
            depth,
            pipeline,
            bind_group,
        }
    }
}

/// The blit's shader: one triangle covering the rectangle, sampling the picture 1:1.
const BLIT_SHADER: &str = "\
struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) index: u32) -> VertexOut {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    var out: VertexOut;
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var picture_sampler: sampler;

@fragment
fn fs(in: VertexOut) -> @location(0) vec4<f32> {
    return textureSample(picture, picture_sampler, in.uv);
}
";

/// The frame rate of a free-running window: frames and wall time since the first one.
#[derive(Default)]
struct FpsMeter {
    frames: u64,
    started: Option<std::time::Instant>,
    last: Option<std::time::Instant>,
    worst_ms: f64,
    sum_ms: f64,
}

impl FpsMeter {
    fn frame(&mut self) {
        let now = std::time::Instant::now();
        let started = *self.started.get_or_insert(now);
        if let Some(last) = self.last {
            let ms = now.saturating_duration_since(last).as_secs_f64() * 1000.0;
            self.sum_ms += ms;
            self.worst_ms = self.worst_ms.max(ms);
        }
        self.last = Some(now);
        self.frames = self.frames.saturating_add(1);
        let _ = started;
    }

    /// `(frames, seconds, fps, mean ms, worst ms)`.
    fn report(&self) -> (u64, f64, f64, f64, f64) {
        let seconds = self.started.map_or(0.0, |s| s.elapsed().as_secs_f64());
        let fps = if seconds > 0.0 {
            self.frames as f64 / seconds
        } else {
            0.0
        };
        let mean = if self.frames > 1 {
            self.sum_ms / (self.frames - 1) as f64
        } else {
            0.0
        };
        (self.frames, seconds, fps, mean, self.worst_ms)
    }
}

/// A depth buffer for the surface's size.
fn create_depth(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("editor viewport depth"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

/// The viewport's depth format (the game's own window path uses the same).
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

impl State {
    fn resize(&mut self, width: u32, height: u32) {
        let max = self.context.device.limits().max_texture_dimension_2d.max(1);
        self.config.width = width.clamp(1, max);
        self.config.height = height.clamp(1, max);
        self.surface.configure(&self.context.device, &self.config);
        // The viewport's picture is sized from its rectangle when it is drawn, not from the
        // surface: a resize only drops it.
        if let Some(viewport) = self.viewport.as_mut() {
            viewport.target = None;
            viewport.size = (0, 0);
        }
    }
}

struct App {
    options: Options,
    editor: Editor,
    state: Option<State>,
    frames: u64,
    /// The window could not be opened or drawn: reported after the loop ends.
    failure: Option<String>,
    /// The game the Play button launched.
    play: crate::terrain::play::Play,
    /// A `wait:` step's deadline: the run holds its next step until then.
    hold_until: Option<std::time::Instant>,
    /// The index of the scripted run's next step. One step runs per drawn frame, but the frames
    /// a `wait:` holds do not consume steps, so the cursor is its own count, not `frames`.
    next_step: usize,
    /// A `press:` step's key: the next drawn frame receives it as an input event, exactly as a
    /// keyboard's press arrives.
    pending_key: Option<crate::ui::shortcuts::Chord>,
    /// A `type:` step's text: the next drawn frame receives it as an egui text event.
    pending_text: Option<String>,
    /// A `click:` step's position: the next drawn frame receives the press and the release as
    /// ordinary pointer events there, then this is consumed.
    pending_click: Option<egui::Pos2>,
    /// The keys a `hold:` step holds down, pressed again every frame until `release:`.
    held_keys: Vec<crate::ui::shortcuts::Chord>,
    /// The keys released this frame: one release event goes out so `key_down` turns false.
    pending_release: Vec<crate::ui::shortcuts::Chord>,
    /// A `pointer:X,Y` step's position: every later frame gets the pointer there, so a capture can
    /// show a hover or a tooltip.
    scripted_pointer: Option<egui::Pos2>,
    /// The save-first question asked for a Save on a project that has no file yet: its Save dialog
    /// is up, and the question goes on once the file is written (UX-07).
    save_then_guard: bool,
    /// How many `capture:` steps wrote a picture: the `NN` order prefix of the next one.
    captures: u32,
    /// The capture a `capture:` step asked for, written by the frame that follows it.
    pending_capture: Option<PathBuf>,
    /// Frames drawn since the script's last step ran: the settle frames a scripted run draws
    /// before its final `--capture` (never counted from the start, or a `wait:` would end the run).
    settle: u64,
    /// Scripted steps whose own words reported a failure: the run ends non-zero and names them.
    script_failures: Vec<String>,
}

impl App {
    fn new(options: Options) -> Self {
        let editor = match &options.settings {
            Some(file) => crate::app::Editor::with_settings(
                crate::ui::settings::EditorSettings::load_from(file),
                Some(file.clone()),
            ),
            None => crate::app::Editor::new(),
        };
        // The curated game folder (the setup's converted textures, HD models, faces and audio,
        // packed into `<folder>.ofpak`) before anything opens art, and the game's own HD settings:
        // the same two calls the game's boot makes.
        crate::install::point_at_gamedata(editor.install_dir().as_deref());
        crate::install::apply_graphics(None);
        let mut app = Self {
            options,
            editor,
            state: None,
            frames: 0,
            failure: None,
            play: crate::terrain::play::Play::default(),
            hold_until: None,
            next_step: 0,
            pending_key: None,
            pending_text: None,
            pending_click: None,
            held_keys: Vec::new(),
            pending_release: Vec::new(),
            scripted_pointer: None,
            save_then_guard: false,
            captures: 0,
            pending_capture: None,
            settle: 0,
            script_failures: Vec::new(),
        };
        app.restore_at_start();
        app
    }

    /// What the first frame shows: the project named on the command line, else the session the
    /// settings remember (project, map, camera, tab), else the start page. A `--section` then
    /// overrides the tab, as it always did.
    fn restore_at_start(&mut self) {
        // The command-line entrance (GAMEDATA-UNDEAD item 3b): build the Undead example into the
        // named folder and open the project it writes when the build's job has ended.
        if let Some(dir) = self.options.undead_example.clone() {
            if let Err(e) = self.editor.undead_example_start(&dir) {
                eprintln!("editor: {e}");
                self.editor.failed(e);
            }
        }
        if let Some(path) = self.options.project.clone() {
            self.handle_action(Action::OpenPath(path));
        } else if self.editor.settings.restore_session {
            let session = self.editor.session();
            self.restore_session(&session);
        }
        if self.editor.path.is_none() && !self.editor.start_open && self.options.section.is_none() {
            self.editor.show_start_page();
        }
        if let Some(route) = self.options.section() {
            match route {
                Route::Tab(..) => self.editor.open_route(route),
                Route::ImportWindow => self.editor.import_open = true,
                // Play needs a map; the flag alone does nothing until one is open, so a start
                // with `--section Play` shows the Map tab and says what it needs.
                Route::Play => {
                    self.editor.notice = Some(Notice::Info(
                        "Play is the title bar's Play button (F5): open a map first".to_string(),
                    ));
                }
            }
        }
    }

    /// Reopen the session's project, map, camera and tab. A project that is gone leaves the start
    /// page up and says so.
    fn restore_session(&mut self, session: &crate::ui::settings::Session) {
        let Some(path) = session.project.clone().filter(|path| path.is_file()) else {
            return;
        };
        self.handle_action(Action::OpenPath(path));
        if self.editor.path.is_none() {
            self.editor.show_start_page();
            return;
        }
        if let Some(map) = session.map.clone().filter(|map| map.is_file()) {
            self.open_map(&map);
        }
        if let Some(camera) = session.camera {
            self.editor.restore_camera(&camera);
        }
        if let Some(route) = session
            .tab
            .as_deref()
            .and_then(crate::sections::locate)
            .filter(|route| route.tab_of().is_some())
        {
            self.editor.open_route(route);
        }
    }

    /// Carry out one action; `true` when the editor should close.
    fn handle_action(&mut self, action: Action) -> bool {
        match action {
            // Closing the editor asks first when edits would be lost (UX-07).
            Action::Quit => {
                if self.editor.ask_guard(crate::app::Guarded::Quit) {
                    return false;
                }
                return true;
            }
            Action::NewProject => {
                if self.editor.ask_guard(crate::app::Guarded::NewProject) {
                    return false;
                }
                self.editor
                    .open_new_project(crate::ui::start::Template::Blank);
            }
            Action::CreateProject(request) => self.create_project(*request),
            Action::OpenProject => {
                if self.editor.ask_guard(crate::app::Guarded::OpenProject) {
                    return false;
                }
                self.editor.ask_open();
            }
            // Save is the title bar's one button: the project and, when a map is open, the map.
            Action::SaveProject => {
                self.save_everything();
            }
            Action::SaveProjectAs => self.editor.ask_save(),
            Action::Select(_) => {}
            Action::CloseProject => self.editor.close_project(),
            Action::SetGameFolder(folder) => self.editor.set_game_folder(folder),
            Action::Autosave => self.autosave(),
            Action::RestoreSnapshot(dir) => self.restore_snapshot(&dir),
            Action::OpenPath(path) => {
                if self
                    .editor
                    .ask_guard(crate::app::Guarded::OpenPath(path.clone()))
                {
                    return false;
                }
                self.open_path_now(path);
            }
            Action::SavePath(path) => {
                let saved = self.save_to(path);
                if saved && self.save_then_guard {
                    self.save_then_guard = false;
                    if let Some(then) = self.editor.take_guard() {
                        return self.continue_guarded(then);
                    }
                }
            }
            Action::OpenMap => self.editor.ask_open_map(),
            // Opening or creating a map asks about the open map's own edits first (review
            // F1): every road to a map change comes through these two arms.
            Action::OpenMapPath(path) => {
                if self
                    .editor
                    .ask_map_guard(crate::app::Guarded::OpenMap(path.clone()))
                {
                    return false;
                }
                self.open_map(&path);
            }
            Action::CreateMap(request) => {
                if self
                    .editor
                    .ask_map_guard(crate::app::Guarded::CreateMap(request.clone()))
                {
                    return false;
                }
                self.create_map(*request);
            }
            Action::Play => self.play_map(),
            Action::TryFaction(request) => self.try_faction(request),
            // "Open the Undead example" (GAMEDATA-UNDEAD item 3): the ask (the folder dialog)
            // and the chosen folder (the build on a job, then the project opens).
            Action::UndeadExample => {
                if let Err(e) = self.editor.undead_example_ask() {
                    self.editor.failed(e);
                }
            }
            Action::UndeadExampleFolder(dir) => {
                if let Err(e) = self.editor.undead_example_start(&dir) {
                    self.editor.failed(e);
                }
            }
            Action::CheckMod => self.check_mod(),
            Action::ApplyFix(fix) => self.apply_fix(fix),
            Action::MonumentRepairConfirm { race } => match self.editor.run_monument_repair(race) {
                Ok(lines) => {
                    self.editor.notice = Some(crate::app::Notice::Info(lines.join(" · ")));
                    // The open map's object library is stale now: the repair wrote the mod's
                    // sql_object.lua (the shipped row back at the legacy key, the monument's
                    // meshes at the new kind). Read it again off the UI thread; when it lands,
                    // the viewport's scene is built with it (FACTION-01-6).
                    self.editor.start_map_library_reload();
                    self.check_mod();
                }
                Err(e) => self
                    .editor
                    .failed(format!("The monument was not moved: {e}")),
            },
            Action::ImportOpened => {}
            Action::Guard(answer) => return self.answer_guard(answer),
        }
        false
    }

    /// Answer the save-first question (UX-07): Save writes everything then goes on, Discard drops
    /// the work then goes on, Cancel does nothing. `true` when the editor should close now.
    fn answer_guard(&mut self, answer: crate::app::GuardAnswer) -> bool {
        use crate::app::GuardAnswer;
        match answer {
            GuardAnswer::Cancel => {
                self.editor.cancel_guard();
                false
            }
            GuardAnswer::Discard => {
                // A map question (EDITOR-MAP-LOSS) throws away only what the map change would have
                // lost, and that is the replacement itself: the open or create that follows
                // reads the other map and its records wholesale. The other pages keep their
                // edits. A project-wide question discards everything, as before.
                let map_only = self
                    .editor
                    .guard()
                    .is_some_and(|guard| guard.then.map_only());
                if !map_only {
                    self.editor.discard_edits();
                }
                match self.editor.take_guard() {
                    Some(then) => self.continue_guarded(then),
                    None => false,
                }
            }
            GuardAnswer::Save => {
                // The Save needs a project file; a question about a project that has none asks
                // the Save dialog, and its answer comes back as `Action::SavePath` (which saves
                // everything and carries the question on).
                if self.editor.path.is_none() {
                    // The project has no file yet: the Save dialog names one, and its answer
                    // writes everything and carries the question on (`Action::SavePath`).
                    self.save_then_guard = true;
                    self.editor.ask_save();
                    return false;
                }
                if !self.save_everything() {
                    // The Save failed: the question stays up, so the user can discard or cancel.
                    return false;
                }
                match self.editor.take_guard() {
                    Some(then) => self.continue_guarded(then),
                    None => false,
                }
            }
        }
    }

    /// Go on with what the question guarded.
    fn continue_guarded(&mut self, then: crate::app::Guarded) -> bool {
        use crate::app::Guarded;
        match then {
            Guarded::NewProject => {
                self.editor
                    .open_new_project(crate::ui::start::Template::Blank);
                false
            }
            Guarded::OpenProject => {
                self.editor.ask_open();
                false
            }
            Guarded::OpenPath(path) => {
                self.open_path_now(path);
                false
            }
            Guarded::CloseProject => {
                self.editor.close_project_now();
                false
            }
            Guarded::Quit => true,
            // The editor was saved or discarded: the asked-for script opens now (EDAUD-05).
            Guarded::OpenScript(path) => {
                self.editor.script.open_now(&path);
                false
            }
            // The mirror for the Effects editor's second document (EDAUD-05).
            Guarded::OpenEffect(name) => {
                self.editor.particles.open_effect_now(&name);
                false
            }
            // The map question's answer (EDITOR-MAP-LOSS): the asked-for map opens now, the old
            // one's edits going with the replacement (Discard) or written first (Save).
            Guarded::OpenMap(path) => {
                self.open_map(&path);
                false
            }
            Guarded::CreateMap(request) => {
                self.create_map(*request);
                false
            }
        }
    }

    /// Open a project file (or a campaign pack, which unpacks into one first).
    fn open_path_now(&mut self, path: PathBuf) {
        // A campaign pack (`.ofpak`) opens by unpacking into a project folder beside it
        // (CAMPAIGN-PACK-3); the project it makes opens like any other.
        let path = if sf_mod::is_pack_path(&path) {
            let dest = path.parent().map(std::path::Path::to_path_buf);
            match crate::package::unpack::unpack_campaign(&path, &dest.unwrap_or_default()) {
                Ok(done) => done.project_file,
                Err(e) => {
                    self.editor
                        .failed(format!("open campaign {}: {e}", path.display()));
                    return;
                }
            }
        } else {
            path
        };
        match crate::project::Project::load(&path) {
            Ok(project) => self.editor.opened(project, path),
            Err(e) => self.editor.failed(format!("open {}: {e}", path.display())),
        }
    }

    /// Write the project the New-project dialog checked, then open it on its template's section.
    /// The template seeds its content first (UX-22): a sample map with a unit, and the area the
    /// template is about (a quest, a copied race, a spell edit or a copied unit).
    fn create_project(&mut self, request: crate::ui::start::NewProjectRequest) {
        if let Err(e) = std::fs::create_dir_all(&request.folder) {
            self.editor
                .project_create_failed(format!("cannot create {}: {e}", request.folder.display()));
            return;
        }
        let path = request.path();
        let install = self.editor.install_dir();
        let seeded = crate::hub::seed::seed(&request, install.as_deref());
        let mut project = request.project.clone();
        for (content, kind) in &seeded.content {
            project.add_content(content.clone(), kind.clone());
        }
        if let Some(map) = &seeded.map {
            project.play.set_map(Some(map), Some(&request.folder));
        }
        if let Some(install) = &install {
            project.play.install = install.display().to_string();
        }
        project.play.language = Some(self.editor.settings.language);
        project.session = crate::project::ProjectSession {
            tab: request
                .template
                .route()
                .tab_of()
                .unwrap_or(Tab::Map)
                .id()
                .to_string(),
            selection: String::new(),
        };
        if let Err(e) = project.save(&path) {
            self.editor
                .project_create_failed(format!("cannot write {}: {e}", path.display()));
            return;
        }
        self.editor.opened(project, path);
        self.editor.project_created(&request);
        if !seeded.notes.is_empty() {
            self.editor.notice = Some(Notice::Info(format!(
                "Created {} (the starter kit is incomplete: {})",
                request.project.display_name,
                seeded.notes.join("; ")
            )));
        }
        self.editor.persist_settings();
    }

    /// Write an autosave snapshot of the project and its text files into the mod's `.autosave`.
    /// The snapshot holds what waits for the one Save, not the last saved files (B1).
    fn autosave(&mut self) {
        let Some(dir) = self.editor.project_dir() else {
            self.editor
                .failed("Autosave needs a saved project: press Save first");
            return;
        };
        let name = self.editor.project.display_name.clone();
        let keep = self.editor.settings.autosave.keep;
        match crate::ui::settings::write_snapshot(
            &dir,
            &name,
            crate::ui::settings::now_secs(),
            keep,
        ) {
            Ok(snapshot) => {
                let when = crate::ui::settings::stamp_label(snapshot.meta.created);
                let waiting = crate::staged::pending_count();
                let line = format!(
                    "Autosaved {when}: {} file{}{} in {}/{}",
                    snapshot.meta.files,
                    crate::ui::widgets::plural_suffix(snapshot.meta.files),
                    if waiting > 0 {
                        format!(" ({waiting} waiting for Save)")
                    } else {
                        String::new()
                    },
                    crate::ui::settings::AUTOSAVE_DIR,
                    snapshot.name
                );
                self.editor.snapshot_note = Some(line.clone());
                self.editor.notice = Some(Notice::Info(line));
                self.editor.refresh_snapshots();
            }
            Err(e) => self.editor.failed(format!("Autosave: {e}")),
        }
        self.editor.persist_settings();
    }

    /// Restore a snapshot over the mod folder, then re-read the project and the open map.
    fn restore_snapshot(&mut self, dir: &std::path::Path) {
        let Some(mod_dir) = self.editor.project_dir() else {
            self.editor
                .failed("The project has no folder: there is nothing to restore into");
            return;
        };
        let Some(snapshot) = crate::ui::settings::snapshots(&mod_dir)
            .into_iter()
            .find(|snapshot| snapshot.dir == dir)
        else {
            self.editor
                .failed("That snapshot is not in the project's .autosave folder any more");
            return;
        };
        let map = self.editor.terrain.saved_path.clone().or_else(|| {
            self.editor
                .terrain
                .map
                .as_ref()
                .map(|map| map.source.clone())
        });
        match crate::ui::settings::restore_snapshot(&snapshot, &mod_dir) {
            Ok(count) => {
                // The restored files replace what the editors keep in memory: re-read the project
                // and the map, drop what waited for a Save, and let the tables load on the next
                // entry.
                crate::staged::discard();
                self.editor.reset_editors();
                if let Some(path) = self.editor.path.clone() {
                    match crate::project::Project::load(&path) {
                        Ok(project) => self.editor.opened(project, path.clone()),
                        Err(e) => self
                            .editor
                            .failed(format!("restored, but {}: {e}", path.display())),
                    }
                }
                if let Some(map) = map.filter(|map| map.is_file()) {
                    self.open_map(&map);
                }
                let when = crate::ui::settings::stamp_label(snapshot.meta.created);
                let line = format!(
                    "Restored {count} file{} from the snapshot of {when}",
                    crate::ui::widgets::plural_suffix(count)
                );
                self.editor.snapshot_note = Some(line.clone());
                self.editor.notice = Some(Notice::Info(line));
                self.editor.refresh_snapshots();
                self.editor.persist_settings();
            }
            Err(e) => self.editor.failed(format!("Restore: {e}")),
        }
    }

    /// The one Save (UX-07): the project file, the editors' typed-in buffers, the tables, the map
    /// and the script, then every file an editor staged for it. `false` when something failed;
    /// the status line names the first failure and the rest of what waits stays waiting.
    fn save_everything(&mut self) -> bool {
        let Some(path) = self.editor.path.clone() else {
            // A project that was never written: the Save dialog names its file, and its answer
            // comes back as `Action::SavePath`, which saves everything.
            self.editor.ask_save();
            return false;
        };
        if let Err(e) = self.editor.project.validate() {
            self.editor.failed(format!("save: {e}"));
            return false;
        }
        // Where the project was left goes into the file with everything else (UX-22).
        self.editor.record_project_session();
        if let Err(e) = self.editor.project.save(&path) {
            self.editor.failed(format!("save: {e}"));
            return false;
        }
        self.editor.saved(path.clone());
        self.editor.hub.invalidate();
        let Some(dir) = self.editor.project_dir() else {
            return false;
        };
        crate::staged::set_root(Some(dir.clone()));
        self.editor.campaign.set_mod_dir(Some(&dir));
        self.editor.savequest.set_mod_dir(Some(&dir));

        let mut errors: Vec<String> = Vec::new();
        // The campaign's typed-in buffers first: the quest book and the dialog lock write through
        // the same staged files the tables do.
        self.editor.campaign.save_pending();
        if let Some(e) = self.editor.campaign.take_error() {
            errors.push(format!("campaign: {e}"));
        }
        // The saved-game book's edits: the panel's own write, under the one Save (EDAUD-01).
        if self.editor.savequest.has_unsaved() {
            if let Err(e) = self.editor.savequest.write_now() {
                errors.push(format!("save game: {e}"));
            }
        }
        // The map (its placements and the units' own stats), then the tables: the map's save
        // garbage-collects the instance variants the table write then drops.
        if self.editor.terrain.has_map() {
            let map = self.editor.terrain.saved_path.clone().unwrap_or_else(|| {
                let project = self.editor.project_dir();
                self.editor.terrain.default_save_path(project.as_deref())
            });
            if let Err(e) = self.save_map(&map) {
                errors.push(map_failure(&e));
            }
        }
        if let Err(e) = self.editor.data.save_tables(&dir) {
            errors.push(format!("tables: {e}"));
        }
        if let Err(e) = self.editor.data.dbedit.flush_faction_artifacts(&dir) {
            errors.push(format!("faction rows: {e}"));
        }
        // The script editor's buffer.
        let script_waited = self.editor.script.waits_for_save();
        if self.editor.script.buffer.is_dirty() && !self.editor.script.readonly {
            self.editor.script.save();
            if self.editor.script.buffer.is_dirty() {
                errors.push(format!("script: {}", self.editor.script.status));
            }
        }
        // The effect the particle editor holds and the UI layouts the layout panel moved.
        if self.editor.particles.has_unsaved() {
            if let Err(e) = self.editor.particles.save() {
                errors.push(format!("effects: {e}"));
            }
        }
        if let Err(e) = self.editor.uilayout.save_changed() {
            errors.push(format!("UI layout: {e}"));
        }
        // The race AI profiles, a document of their own (EDITOR-FACTION-14): its pending bytes
        // join the staged files the flush below writes.
        if let Err(e) = self.editor.faction.ai.save_into(&dir) {
            errors.push(format!("AI profiles: {e}"));
        }
        // Everything the editors staged (dialogs, quest scripts, cutscenes, splines, cues,
        // overlays) reaches the disk here, after every buffer contributed its part.
        let staged = match crate::staged::flush() {
            Ok(count) => {
                self.editor.faction.ai.saved();
                count
            }
            Err(e) => {
                errors.push(format!("staged files: {e}"));
                0
            }
        };
        if errors.is_empty() {
            if script_waited {
                self.editor.script.written_by_project_save();
            }
            self.editor.notice = Some(Notice::Info(format!(
                "Saved {} ({staged} staged file{} written)",
                path.display(),
                crate::ui::widgets::plural_suffix(staged)
            )));
            true
        } else {
            self.editor.failed(save_failure_line(&errors));
            false
        }
    }

    /// The title bar's Check mod: check the saved project and fill the Problems dock. The
    /// validation runs off the UI thread (EDAUD-46); the frame applies its result.
    fn check_mod(&mut self) {
        let Some(dir) = self.editor.project_dir() else {
            self.editor
                .failed("Check mod: save the project first, the check reads its files");
            return;
        };
        let install = self.editor.install_dir();
        self.editor.start_check(dir, install);
    }

    /// Carry out a Problems row's **Fix**: the edit the row names, then the check that showed it.
    fn apply_fix(&mut self, fix: crate::ui::problems::Fix) {
        match fix {
            crate::ui::problems::Fix::RepairMonument { race } => {
                // The plan reads every map of the mod, so a map that places the old kind but
                // cannot be read or written refuses here, before anything is staged.
                let plan = match self.editor.plan_monument_repair(race) {
                    Ok(plan) => plan,
                    Err(e) => {
                        self.editor.failed(e);
                        return;
                    }
                };
                // A map the editor holds open is the one thing the repair must not write under:
                // its open copy would write the old kind back.
                if let Some(sentence) = crate::faction::repair::open_map_conflict(
                    &plan,
                    self.editor.open_map_path().as_deref(),
                ) {
                    self.editor.failed(sentence);
                    return;
                }
                self.editor.ask_monument_repair(race);
            }
            crate::ui::problems::Fix::SyncManifest => {
                let Some(path) = self.editor.path.clone() else {
                    self.editor
                        .failed("Save the project once: the manifest is written beside it");
                    return;
                };
                match self.editor.project.save(&path) {
                    Ok(()) => {
                        self.editor.notice = Some(crate::app::Notice::Info(
                            "Wrote sfmod.json from the project".to_string(),
                        ));
                        self.check_mod();
                    }
                    Err(e) => self
                        .editor
                        .failed(format!("The manifest could not be written: {e}")),
                }
            }
        }
    }

    /// Open a map in the editor and show the Map tab.
    fn open_map(&mut self, path: &std::path::Path) {
        // A map the install keeps only in its `map.ofpak` is read by name (unpacked once into
        // the cache); a save never goes back there.
        let install = self.editor.terrain.install.clone().unwrap_or_default();
        let resolved = crate::platform::resolve_map_file(path, &install);
        let path = resolved.as_deref().unwrap_or(path);
        match self.editor.terrain.open(path) {
            Ok(()) => {
                self.editor.select_tab(Tab::Map);
                // The map's placement records and the game's catalogue (e-place's palettes and
                // the Data tab's list share the one catalogue).
                let install = self.editor.terrain.install.clone();
                let mod_dir = self.editor.project_dir();
                if let Some(map) = self.editor.terrain.map.as_ref() {
                    crate::place::state(
                        &mut self.editor.place,
                        map,
                        install.as_deref(),
                        mod_dir.as_deref(),
                    );
                }
                self.editor.prepare_catalog();
                self.editor.journal.forget();
                self.editor.forget_map_history();
                // The placements the map carries, for the log (a scripted capture picks one).
                if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                    let place = &self.editor.place;
                    let first: Vec<String> = place
                        .unit_records()
                        .iter()
                        .take(6)
                        .map(|unit| format!("({}, {}) type {}", unit.x, unit.y, unit.unit))
                        .collect();
                    eprintln!(
                        "editor: place: {} unit{}, {} start point{}; first units: {}",
                        place.unit_records().len(),
                        crate::ui::widgets::plural_suffix(place.unit_records().len()),
                        place.start_point_records().len(),
                        crate::ui::widgets::plural_suffix(place.start_point_records().len()),
                        first.join(", ")
                    );
                }
                self.editor.notice = self.editor.terrain.notice.clone().map(Notice::Info);
                self.editor.map_opened();
            }
            Err(e) => self
                .editor
                .failed(format!("open map {}: {e}", path.display())),
        }
    }

    /// Write a New map dialog's map, list it as the project's content and open it (EDAUD-47).
    fn create_map(&mut self, request: crate::terrain::new_map::NewMapRequest) {
        if let Err(e) = crate::terrain::new_map::write(&request) {
            self.editor.failed(format!("new map: {e}"));
            return;
        }
        let path = request.path;
        if let Some(dir) = self.editor.project_dir() {
            if let Ok(relative) = path.strip_prefix(&dir) {
                self.editor
                    .project
                    .add_content(relative.to_string_lossy().replace('\\', "/"), "map");
                self.editor.dirty = true;
            }
        }
        self.open_map(&path);
        self.editor.notice = Some(Notice::Info(format!(
            "Created {}: {} × {}, saved as the project's",
            path.display(),
            request.side,
            request.side
        )));
    }

    /// Save the terrain editor's map (and its placements) to `path` and say so. `Err` carries the
    /// reason the map could not be written, so a caller joining several failures keeps it (B7).
    fn save_map(&mut self, path: &std::path::Path) -> Result<(), String> {
        // e-place writes its records into the map's views; the save re-encodes the chunks it owes.
        if let Some(map) = self.editor.terrain.map.as_mut() {
            self.editor.place.sync(map);
        }
        match self.editor.terrain.save(path) {
            Ok(()) => {
                self.editor.place.mark_saved();
                self.editor.notice = self.editor.terrain.notice.clone().map(Notice::Info);
                // A placed unit's own stats live in the mod's data files (EDITOR-PLACE-02).
                let doc = self.editor.data.dbedit.doc.as_mut();
                if let Err(e) =
                    crate::place::overrides::save(&mut self.editor.place, doc, Some(path))
                {
                    return Err(format!("the units' own stats: {e}"));
                }
                // The quest editor's character pickers follow a story character linked here.
                self.editor.campaign.map_saved(path);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// The Play button (F5): the one Save first, then the game - on the chosen map, or (UX-22)
    /// the game itself at its campaign/free-game menu - killing the previous instance.
    fn play_map(&mut self) {
        if self.editor.play_starts_shell() {
            if !self.save_everything() {
                return;
            }
            let install = self.editor.terrain.install.clone();
            self.play.set_mod_folder(self.editor.project_dir());
            let what = self.editor.project.play.summary();
            match self.play.launch_shell(install.as_deref()) {
                Ok(launch) => {
                    let line = format!("playing {what} (pid {})", launch.pid);
                    self.editor.terrain.play_line = Some(line.clone());
                    self.editor.notice = Some(Notice::Info(line));
                }
                Err(e) => {
                    self.editor.terrain.play_line = Some(format!("play failed: {e}"));
                    self.editor.failed(format!("play: {e}"));
                }
            }
            return;
        }
        if self.editor.play_target().is_none() {
            self.editor
                .failed("play: open a map, or pick one on the Play button");
            return;
        }
        if !self.save_everything() {
            return;
        }
        let Some(path) = self.editor.play_target() else {
            self.editor.failed("play: no saved map");
            return;
        };
        let install = self.editor.terrain.install.clone();
        // The project's folder is its mod (docs/MODS.md 3a): the game starts with it mounted, so
        // the database overlays, scripts and imports made in the editor are what it plays.
        self.play.set_mod_folder(self.editor.project_dir());
        match self.play.launch(&path, install.as_deref()) {
            Ok(launch) => {
                let line = format!("playing {} (pid {})", launch.map.display(), launch.pid);
                self.editor.terrain.play_line = Some(line.clone());
                self.editor.notice = Some(Notice::Info(line));
            }
            Err(e) => {
                self.editor.terrain.play_line = Some(format!("play failed: {e}"));
                self.editor.failed(format!("play: {e}"));
            }
        }
    }

    /// "Try on a skirmish map" (EDT-04): write the faction's free-game copy, then (when the
    /// dialog asked for it) start the game on it. The write is the editor's; the launch is the
    /// same [`Play`] the map Play uses, with the project mounted as the mod.
    fn try_faction(&mut self, request: crate::faction::try_map::TryRequest) {
        let stem = request.stem.clone();
        let launch = request.launch;
        let target = request.target.clone();
        // A launch plays what the mod folder holds, so the one Save runs first: the faction's
        // tables must be on disk for the game's database (the seat's race, the kit's plans) and
        // for the free-game list's seat lookup.
        if launch && !self.save_everything() {
            return;
        }
        match crate::faction::try_map::write_try_map(&request) {
            Ok(bytes) => {
                let line = format!(
                    "try map {} ({} bytes, seat label {})",
                    target.display(),
                    bytes,
                    request.label
                );
                self.editor.faction.try_map.prepared = Some((target.clone(), line.clone()));
                self.editor.notice = Some(Notice::Info(line));
                if !launch {
                    return;
                }
                self.play.set_mod_folder(self.editor.project_dir());
                let install = self.editor.install_dir();
                match self.play.launch_free_game(&stem, install.as_deref()) {
                    Ok(launched) => {
                        let line = format!("playing {} free game (pid {})", stem, launched.pid);
                        self.editor.notice = Some(Notice::Info(line));
                    }
                    Err(e) => self.editor.failed(format!("try: {e}")),
                }
            }
            Err(e) => self.editor.failed(format!("try: {e}")),
        }
    }

    /// Carry out the scripted step for this frame, if the run has one left.
    fn run_step(&mut self) {
        let Some(step) = self.options.script.get(self.next_step).cloned() else {
            return;
        };
        self.next_step += 1;
        // A step that fails says so in the status line; a scenario must not pass on a step that
        // did nothing, so a new error notice ends the run non-zero and names the step.
        let before = self
            .editor
            .notice
            .as_ref()
            .filter(|n| n.is_error())
            .map(|n| n.text().to_string());
        match step {
            Step::OpenDialog(path) => self.editor.ask_open_at(path),
            Step::SaveDialog(path) => self.editor.ask_save_at(path),
            Step::Confirm => {
                // The dialog's own rule decides the path and the action (the same code the OK
                // button runs), so a scripted run cannot disagree with a person's click. The
                // New-project dialog's Create button is the second dialog a confirm can press.
                let action = self
                    .editor
                    .confirm_dialog()
                    .or_else(|| self.editor.confirm_new_project())
                    // The monument repair's confirmation (FACTION-01-6): the modal's Move.
                    .or_else(|| self.editor.confirm_monument_repair());
                match action {
                    Some(action) => {
                        self.handle_action(action);
                    }
                    None => self.editor.failed(
                        "scripted confirm: no dialog is open, or its field is empty / refused",
                    ),
                }
            }
            Step::Tab(name) => match locate(&name) {
                Some(route) => self.editor.open_route(route),
                None => self.editor.failed(format!("scripted tab: no tab '{name}'")),
            },
            Step::Map(path) => {
                // Through the dialog's own rule (the OK button), so a scripted run cannot
                // disagree with a person's click.
                self.editor.ask_open_map_at(path);
                match self.editor.confirm_dialog() {
                    Some(action) => {
                        self.handle_action(action);
                    }
                    None => self.editor.failed("scripted map: the dialog has no path"),
                }
            }
            Step::OpenMapDialog(path) => match path {
                Some(path) => self.editor.ask_open_map_at(path),
                None => self.editor.ask_open_map(),
            },
            Step::Brush(spec) => {
                let parts: Vec<&str> = spec.split(',').map(str::trim).collect();
                let terrain = &mut self.editor.terrain;
                if let Some(kind) = parts.first().and_then(|k| {
                    crate::terrain::brush::BrushKind::ALL
                        .into_iter()
                        .find(|b| b.label().eq_ignore_ascii_case(k))
                }) {
                    terrain.brush.kind = kind;
                } else {
                    self.editor
                        .failed(format!("scripted brush: no kind in '{spec}'"));
                    return;
                }
                if let Some(r) = parts.get(1).and_then(|s| s.parse::<f32>().ok()) {
                    terrain.brush.radius = r;
                }
                if let Some(s) = parts.get(2).and_then(|s| s.parse::<f32>().ok()) {
                    terrain.brush.strength = s;
                }
                self.editor.select_tab(Tab::Map);
            }
            Step::Paint(x, y, dt) => {
                self.editor.terrain.brush_step(x, y, dt);
            }
            Step::Stroke => self.editor.terrain.end_stroke(),
            Step::Undo => {
                // The tab's own history (the journal routes it); on the Map tab that is the map's
                // last edit, which e-mapview's journal knows.
                self.editor.undo();
            }
            Step::Redo => {
                self.editor.redo();
            }
            Step::View(mode) => {
                let terrain = &mut self.editor.terrain;
                let next = if mode.eq_ignore_ascii_case("tiles") {
                    crate::terrain::ui::ViewMode::Tiles
                } else if mode.eq_ignore_ascii_case("textured") {
                    crate::terrain::ui::ViewMode::Textured
                } else {
                    self.editor
                        .failed(format!("scripted view: no mode '{mode}'"));
                    return;
                };
                if terrain.mode != next {
                    terrain.mode = next;
                    // The shell rebuilds the scene from the mode when it draws.
                }
            }
            Step::SaveMap(path) => {
                if let Err(e) = self.save_map(std::path::Path::new(&path)) {
                    self.editor.failed(format!("save map: {e}"));
                }
            }
            Step::Play => self.play_map(),
            Step::PlayStop => {
                self.play.kill();
            }
            Step::PlayMenu => self.editor.open_play_menu(),
            Step::SaveProject => {
                self.save_everything();
            }
            Step::Guard(answer) => {
                self.handle_action(Action::Guard(answer));
            }
            Step::Close => {
                self.handle_action(Action::CloseProject);
            }
            Step::Quit => {
                let _ = self.handle_action(Action::Quit);
            }
            Step::WindowClose => {
                let _ = self.close_requested();
            }
            Step::Terrain(step) => {
                self.editor.select_tab(Tab::Map);
                let result = self.editor.terrain.apply_step(&step);
                if let Err(e) = &result {
                    self.editor.failed(format!("scripted terrain: {e}"));
                }
                // A scripted run's steps report through the status line; the log line is what
                // tells a capture's author why a stroke did nothing.
                if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                    let outcome = match &result {
                        Ok(()) => "ok".to_string(),
                        Err(e) => e.clone(),
                    };
                    let notice = self
                        .editor
                        .terrain
                        .notice
                        .clone()
                        .unwrap_or_else(|| "(no notice)".to_string());
                    eprintln!("editor: terrain step '{step}': {outcome} · {notice}");
                }
            }
            Step::Strip(step) => {
                self.editor.select_tab(Tab::Map);
                self.editor.strip_step(&step);
                if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                    let tool = self
                        .editor
                        .notice
                        .as_ref()
                        .map(|notice| notice.text().to_string())
                        .unwrap_or_else(|| "(no notice)".to_string());
                    eprintln!("editor: strip step '{step}': {tool}");
                }
            }
            // `data:jump=CHUNK,KEY` is the Problems dock's Go on a game-data row.
            Step::Data(step) if step.starts_with("jump=") => {
                let row = step
                    .strip_prefix("jump=")
                    .and_then(|rest| rest.split_once(','))
                    .and_then(|(chunk, key)| {
                        Some(crate::ui::problems::Jump::Row {
                            chunk: chunk.trim().parse().ok()?,
                            key: key.trim().parse().ok()?,
                        })
                    });
                match row {
                    Some(jump) => self.editor.go_to_problem(&jump),
                    None => self.editor.failed(format!(
                        "scripted data: expected jump=CHUNK,KEY, got '{step}'"
                    )),
                }
            }
            Step::Data(step) => {
                self.editor.select_tab(Tab::Data);
                self.editor.data_tab.family = crate::ui::data_tab::Family::Data;
                let result = match step.strip_prefix("load=") {
                    Some(install) => {
                        self.editor.data.load(std::path::Path::new(install.trim()));
                        // The run's next steps need the document: wait for the load's
                        // thread (EDAUD-46), like the shell's database step does.
                        self.editor.data.follow_load_blocking();
                        Ok(())
                    }
                    None => self.editor.data.apply_step(&step),
                };
                // `family=all` shows the All tables view; every other data step the Data family.
                if self.editor.data.take_all_tables_request() {
                    self.editor.data_tab.family = crate::ui::data_tab::Family::AllTables;
                }
                if let Err(e) = result {
                    self.editor.failed(format!("scripted data: {e}"));
                }
            }
            Step::Faction(step) => {
                // The editor's own words, plus `load=`/`new=`; the tab is entered first so its
                // database is loaded before the step names a race.
                self.editor.select_tab(Tab::Factions);
                self.editor.prepare_tab();
                if let Err(e) = self.editor.faction_step(&step) {
                    self.editor.failed(format!("scripted faction: {e}"));
                }
            }
            Step::Undead(step) => {
                // The Undead example's entrance (GAMEDATA-UNDEAD item 3), through the same
                // dialog the start page's and the Factions page's button opens, so a scripted
                // run cannot disagree with a person's click.
                let (verb, rest) = step.split_once('=').unwrap_or((step.as_str(), ""));
                match verb.trim() {
                    "open" if rest.trim().is_empty() => {
                        if let Err(e) = self.editor.undead_example_ask() {
                            self.editor.failed(e);
                        }
                    }
                    "open" => {
                        self.editor.ask_undead_example_at(rest.trim());
                        match self.editor.confirm_dialog() {
                            Some(action) => {
                                self.handle_action(action);
                            }
                            None => self.editor.failed("scripted undead: no folder named"),
                        }
                    }
                    other => self
                        .editor
                        .failed(format!("scripted undead: no verb '{other}'")),
                }
            }
            Step::Catalog(step) => {
                // The palettes live in the Map tab's right bar; the list shares the same filter.
                self.editor.select_tab(Tab::Map);
                self.editor.prepare_catalog();
                if let Err(e) = crate::catalog::apply_step(&mut self.editor.catalog, &step) {
                    self.editor.failed(format!("scripted catalog: {e}"));
                }
            }
            Step::Place(step) if matches!(step.trim(), "undo" | "redo") => {
                // The placement history is part of the project History (UX-06): an undo here must
                // move its cursor too, so a scripted run and Ctrl+Z never drive two lists apart.
                self.editor.select_tab(Tab::Map);
                if step.trim() == "undo" {
                    self.editor.undo();
                } else {
                    self.editor.redo();
                }
            }
            Step::Place(step) => {
                self.editor.select_tab(Tab::Map);
                let Some(map) = self.editor.terrain.map.as_mut() else {
                    self.editor.failed("scripted place: no map is open");
                    return;
                };
                let result = match step.strip_prefix("stat:") {
                    Some(stat) => crate::place::script_stat(
                        &mut self.editor.place,
                        map,
                        self.editor.data.dbedit.doc.as_mut(),
                        stat,
                    ),
                    None => crate::place::script_step(&mut self.editor.place, map, &step),
                };
                match result {
                    Ok(()) => {
                        // A record edit is what the map's next undo should take.
                        let quiet = step.starts_with("hover")
                            || step.starts_with("focus")
                            || step.starts_with("select")
                            || step.starts_with("cycle");
                        if !quiet {
                            self.editor
                                .journal
                                .note(crate::ui::journal::MapEdit::Placements);
                        }
                    }
                    Err(e) => self.editor.failed(format!("scripted place: {e}")),
                }
                if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                    let status = self
                        .editor
                        .place
                        .status
                        .clone()
                        .unwrap_or_else(|| "(no status)".to_string());
                    let selection =
                        crate::place::details::selection_line(self.editor.place.selection);
                    eprintln!("editor: place step '{step}': {selection} · {status}");
                }
            }
            Step::Particles(step) => {
                self.editor.select_tab(Tab::Particles);
                if let Err(e) = self.editor.particles.apply_step(&step) {
                    self.editor.failed(format!("scripted particles: {e}"));
                }
            }
            Step::Database(install) => {
                self.editor.select_tab(Tab::Data);
                self.editor.data_tab.family = crate::ui::data_tab::Family::Data;
                self.editor.data.load(std::path::Path::new(&install));
                // A scripted run's next steps need the document: wait for the load's thread
                // (EDAUD-46); the interactive Load button stays async.
                self.editor.data.follow_load_blocking();
            }
            Step::History(step) => {
                let index = step
                    .trim()
                    .strip_prefix("jump=")
                    .and_then(|rest| rest.trim().parse::<usize>().ok());
                match index {
                    Some(index) if self.editor.jump_to_step(index) => {}
                    Some(index) => self.editor.failed(format!(
                        "scripted history: no step {index} (the list has {})",
                        self.editor.history.len()
                    )),
                    None => self.editor.failed(format!(
                        "scripted history: expected jump=INDEX, got '{step}'"
                    )),
                }
            }
            Step::Dock(value) => {
                let (name, height) = match value.split_once(',') {
                    Some((name, height)) => (name.trim(), height.trim().parse::<f32>().ok()),
                    None => (value.trim(), None),
                };
                match crate::ui::dock::DockTab::from_name(name) {
                    Some(tab) => {
                        self.editor.show_dock_tab(tab);
                        if let Some(height) = height {
                            self.editor.show_dock_height(Some(height));
                        }
                    }
                    None => self.editor.failed(format!(
                        "scripted dock: no tab '{name}' (problems, history, output)"
                    )),
                }
            }
            Step::Problems(value) => {
                let Some((verb, rest)) = value.split_once('=') else {
                    self.editor.failed(format!(
                        "scripted problems: name a button and a row ({value})"
                    ));
                    return;
                };
                let parts: Vec<&str> = rest.split(',').map(str::trim).collect();
                let (Some(source), Some(index)) = (parts.first(), parts.get(1)) else {
                    self.editor.failed(format!(
                        "scripted problems: {verb} needs SOURCE,INDEX ({value})"
                    ));
                    return;
                };
                let Some(source) = crate::ui::problems::Source::from_id(source) else {
                    self.editor
                        .failed(format!("scripted problems: no source '{source}'"));
                    return;
                };
                let index: usize = match index.parse() {
                    Ok(index) => index,
                    Err(_) => {
                        self.editor
                            .failed(format!("scripted problems: '{index}' is no row index"));
                        return;
                    }
                };
                let Some(row) = self.editor.problems.row_of(source, index).cloned() else {
                    self.editor.failed(format!(
                        "scripted problems: {} has no row {index}",
                        source.id()
                    ));
                    return;
                };
                match verb.trim() {
                    "go" => match row.jump.clone() {
                        Some(jump) => {
                            self.editor.go_to_problem(&jump);
                        }
                        None => self
                            .editor
                            .failed("scripted problems: this row has nowhere to go"),
                    },
                    "fix" => match row.fix.clone() {
                        Some(fix) => self.apply_fix(fix),
                        None => self.editor.failed("scripted problems: this row has no fix"),
                    },
                    other => self
                        .editor
                        .failed(format!("scripted problems: no button '{other}'")),
                }
            }
            Step::Hub(step) => {
                if let Err(why) = self.editor.hub_step(&step) {
                    self.editor.failed(format!("scripted hub: {why}"));
                }
            }
            Step::Campaign(install) => {
                // The tab first: entering it hands the campaign editor the project's mod folder.
                self.editor.select_tab(Tab::Campaign);
                self.editor.prepare_tab();
                self.editor.campaign.load(std::path::Path::new(&install));
                // A scripted run's next steps need the data: wait for the load's thread
                // (EDAUD-46); the panel's Load button stays async.
                self.editor.campaign.follow_load_blocking();
            }
            Step::Chain(folder) => {
                self.editor.select_tab(Tab::Campaign);
                if !self.editor.campaign.pick_campaign(&folder) {
                    self.editor
                        .failed(format!("scripted chain: no campaign folder {folder}"));
                }
            }
            Step::Npc(npc) => {
                self.editor.select_tab(Tab::Campaign);
                self.editor.campaign.open_npc(npc);
            }
            Step::Quests(step) => {
                self.editor.select_tab(Tab::Campaign);
                if let Err(e) = self.editor.campaign.apply_quest_step(&step) {
                    self.editor.failed(format!("scripted quests: {e}"));
                }
            }
            Step::Savegame(path) => {
                self.editor.select_tab(Tab::Campaign);
                if let Err(e) =
                    crate::savegame::open(&mut self.editor.savequest, std::path::Path::new(&path))
                {
                    self.editor.failed(format!("scripted savegame: {e}"));
                }
            }
            Step::Import(step) => {
                self.editor.open_import();
                if let Err(e) = self.editor.import.apply_step(&step) {
                    self.editor.failed(format!("scripted import: {e}"));
                }
            }
            Step::Assets(step) => {
                self.editor.select_tab(Tab::Assets);
                if let Err(e) = self
                    .editor
                    .assets
                    .apply_step(&step, &mut self.editor.import)
                {
                    self.editor.failed(format!("scripted assets: {e}"));
                }
            }
            Step::Media(step) => {
                let install = self.editor.install_dir();
                let mod_dir = self.editor.project_dir();
                if let Err(e) =
                    self.editor
                        .media
                        .apply_step(&step, install.as_deref(), mod_dir.as_deref())
                {
                    self.editor.failed(format!("scripted media: {e}"));
                }
            }
            Step::Original(step) => match step.as_str() {
                "run" => {
                    let install = self.editor.install_dir();
                    let mod_dir = self.editor.project_dir();
                    self.editor
                        .original
                        .run(mod_dir.as_deref(), install.as_deref());
                }
                "check=on" => self.editor.set_original_check(true),
                "check=off" => self.editor.set_original_check(false),
                other => {
                    if let Err(e) = self.editor.original.apply_step(other) {
                        self.editor.failed(format!("scripted original: {e}"));
                    }
                }
            },
            Step::Layout(step) => {
                if step.starts_with("doc.") {
                    // The whole-UI editor is the Layouts page of the Assets hub (UX-20): its
                    // steps take the run there, unlike the old button tool's Project route.
                    self.editor
                        .open_route(crate::sections::Route::tab(Tab::Assets));
                    self.editor.assets.open_page(crate::assets::Page::Layouts);
                } else {
                    self.editor.select_tab(Tab::ModSettings);
                }
                if let Err(e) = self.editor.uilayout.apply_step(&step) {
                    self.editor.failed(format!("scripted layout: {e}"));
                }
            }
            Step::Spells(step) => {
                // UX-16: the spell editor is its own rail view. Its steps are that editor's own
                // (`load=`, `line=`, `set=`, `cue=`, `effect=`, `preview=`, `stop`); the old
                // `spells:line=` script step keeps working and now lands on the rail view.
                self.editor.select_tab(Tab::Spells);
                let load = step
                    .strip_prefix("load=")
                    .map(|install| install.trim().to_string());
                let result = match load {
                    Some(install) => {
                        self.editor
                            .data
                            .spells_mut()
                            .load(std::path::Path::new(&install));
                        Ok(())
                    }
                    None => self.editor.data.spells_mut().apply_step(&step),
                };
                if let Err(e) = result {
                    self.editor.failed(format!("scripted spells: {e}"));
                }
            }
            Step::Cinematic(install) => {
                self.editor.select_tab(Tab::Cinematics);
                // `cinematic:INSTALL` or one of the view's own steps (`install=`, `open=`,
                // `scene=`, `select=`, `flight=`, `point=`).
                if let Err(e) = self.editor.cinematic.apply_step_or_install(&install) {
                    self.editor.cinematic.note_error(e);
                }
            }
            Step::Cutscene(platform, name) => {
                self.editor.select_tab(Tab::Cinematics);
                let install = std::path::PathBuf::from(self.editor.cinematic.install());
                if let Err(e) = crate::cinematic::open_cutscene(
                    &mut self.editor.cinematic,
                    &install,
                    platform,
                    &name,
                ) {
                    self.editor.failed(format!("scripted cutscene: {e}"));
                }
            }
            Step::Script(path) => {
                self.editor.select_tab(Tab::Scripts);
                if self.editor.script.open(std::path::Path::new(&path)) {
                    self.editor.script.mode = crate::script::blocks::Mode::Blocks;
                } else {
                    self.editor
                        .failed(format!("scripted script: cannot open '{path}'"));
                }
            }
            Step::Blocks(text) => {
                self.editor.select_tab(Tab::Scripts);
                if let Err(e) = self.editor.script.apply_blocks_step(&text) {
                    self.editor.failed(format!("scripted blocks: {e}"));
                }
            }
            Step::Scripts(step) => {
                self.editor.select_tab(Tab::Scripts);
                self.editor.prepare_tab();
                // Undo and redo are the project History's, exactly as Ctrl+Z is; every other word
                // is the section's own (`apply_step`).
                let verb = step
                    .split_once('=')
                    .map_or(step.as_str(), |(key, _)| key)
                    .trim();
                if verb.eq_ignore_ascii_case("undo") {
                    self.editor.undo();
                } else if verb.eq_ignore_ascii_case("redo") {
                    self.editor.redo();
                } else if let Err(e) = self.editor.script.apply_step(&step) {
                    self.editor.failed(format!("scripted scripts: {e}"));
                }
                if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                    let file = self
                        .editor
                        .script
                        .buffer
                        .path()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "(untitled)".to_string());
                    eprintln!(
                        "editor: scripts step '{step}': {file} · readonly={} · history {} · {}",
                        self.editor.script.readonly,
                        self.editor.history.len(),
                        self.editor.script.status,
                    );
                }
            }
            Step::Savequest(quest, state) => {
                self.editor.select_tab(Tab::Campaign);
                self.editor
                    .savequest
                    .stage_words(sf_gamesave::scripts::HUMAN_PLAYER, quest, state);
            }
            Step::LinkUnit => {
                // The next Campaign frame takes it: the Map tab, with the unit's NPC field focused.
                self.editor.select_tab(Tab::Campaign);
                self.editor.campaign.ask_select_on_map();
            }
            Step::Portrait(path) => {
                match self
                    .editor
                    .data
                    .dbedit
                    .save_portrait(std::path::Path::new(&path))
                {
                    Ok(written) => eprintln!("editor: portrait {}", written.display()),
                    Err(e) => self.editor.failed(format!("scripted portrait: {e}")),
                }
            }
            Step::Check(dir) => {
                self.editor.select_tab(Tab::ModSettings);
                let install = self.editor.install_dir();
                // The same job the title bar's Check mod starts, waited for: a run's next
                // steps (problems:, publish:) need the report (EDAUD-46).
                self.editor
                    .start_check(std::path::PathBuf::from(&dir), install);
                self.editor
                    .check_finish(self.editor.settings.original_check);
            }
            Step::Export(dir, out) => {
                self.editor.select_tab(Tab::ModSettings);
                match crate::package::steps::export_project(
                    std::path::Path::new(&dir),
                    std::path::Path::new(&out),
                ) {
                    Ok(written) => {
                        eprintln!("editor: exported {}", written.display());
                        self.editor.notice = Some(crate::app::Notice::Info(format!(
                            "Exported {}",
                            written.display()
                        )));
                    }
                    Err(e) => self.editor.failed(format!("scripted export: {e}")),
                }
            }
            Step::Publish(step) => {
                self.editor.select_tab(Tab::ModSettings);
                if step == "release" {
                    match self.editor.path.clone() {
                        Some(path) => self.editor.package.publish_release(&path),
                        None => self
                            .editor
                            .failed("scripted publish: no project is open".to_string()),
                    }
                } else if let Err(e) = self.editor.package.apply_step(&step) {
                    self.editor.failed(format!("scripted publish: {e}"));
                }
            }
            Step::Install(package, dir) => {
                self.editor.select_tab(Tab::ModSettings);
                match crate::package::install::install(
                    std::path::Path::new(&package),
                    std::path::Path::new(&dir),
                ) {
                    Ok(done) => {
                        eprintln!("editor: installed {} into {}", done.path.display(), dir);
                        self.editor.notice = Some(crate::app::Notice::Info(format!(
                            "Installed {}",
                            done.path.display()
                        )));
                    }
                    Err(e) => self.editor.failed(format!("scripted install: {e}")),
                }
            }
            Step::Row(key) => {
                self.editor.select_tab(Tab::Data);
                if let Err(e) = self.editor.data.apply_step(&format!("row={key}")) {
                    self.editor.failed(format!("scripted row: {e}"));
                }
            }
            Step::Palette(step) => {
                if let Err(e) = self
                    .editor
                    .palette_step(crate::ui::palette::Mode::Commands, &step)
                {
                    self.editor.failed(format!("scripted palette: {e}"));
                }
            }
            Step::Goto(step) => {
                if let Err(e) = self
                    .editor
                    .palette_step(crate::ui::palette::Mode::GoTo, &step)
                {
                    self.editor.failed(format!("scripted goto: {e}"));
                }
            }
            Step::Keys(step) => {
                if let Err(e) = self.editor.keys_step(&step) {
                    self.editor.failed(format!("scripted keys: {e}"));
                }
            }
            Step::Press(text) => match crate::ui::shortcuts::Chord::parse(&text) {
                Ok(chord) => self.pending_key = Some(chord),
                Err(e) => self.editor.failed(format!("scripted press: {e}")),
            },
            Step::Type(text) => self.pending_text = Some(text),
            Step::Hold(text) => match crate::ui::shortcuts::Chord::parse(&text) {
                Ok(chord) => {
                    if !self.held_keys.contains(&chord) {
                        self.held_keys.push(chord);
                    }
                }
                Err(e) => self.editor.failed(format!("scripted hold: {e}")),
            },
            Step::Release(text) => match crate::ui::shortcuts::Chord::parse(&text) {
                Ok(chord) => {
                    self.held_keys.retain(|held| *held != chord);
                    self.pending_release.push(chord);
                }
                Err(e) => self.editor.failed(format!("scripted release: {e}")),
            },
            Step::Pointer(text) => {
                if text.trim().eq_ignore_ascii_case("none") {
                    self.scripted_pointer = None;
                } else {
                    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
                    let x = parts.first().and_then(|x| x.parse::<f32>().ok());
                    let y = parts.get(1).and_then(|y| y.parse::<f32>().ok());
                    match (x, y) {
                        (Some(x), Some(y)) if x.is_finite() && y.is_finite() => {
                            self.scripted_pointer = Some(egui::pos2(x, y));
                        }
                        _ => self.editor.failed(format!(
                            "scripted pointer: expected X,Y in window points, got '{text}'"
                        )),
                    }
                }
            }
            Step::Click(pos) => {
                self.scripted_pointer = Some(pos);
                self.pending_click = Some(pos);
            }
            Step::Zoom(factor) => self.editor.terrain.camera.zoom(factor),
            Step::Wait(seconds) => {
                self.hold_until = Some(
                    std::time::Instant::now()
                        + std::time::Duration::from_secs_f32(seconds.max(0.0)),
                );
            }
            Step::StartPage => self.editor.show_start_page(),
            Step::NewProject(spec) => match spec {
                None => {
                    // The menu's New: the save-first question comes first (UX-07).
                    self.handle_action(Action::NewProject);
                }
                Some(spec) => {
                    // Fill the dialog and press its Create button (the same check a person's click
                    // runs), then write the project as the button's action does.
                    match self.editor.script_new_project(&spec) {
                        Some(action) => {
                            self.handle_action(action);
                        }
                        None => {
                            let why = self
                                .editor
                                .new_project_problem()
                                .unwrap_or_else(|| "the dialog is not open".to_string());
                            self.editor.failed(format!("scripted newproject: {why}"));
                        }
                    }
                }
            },
            Step::NewMap(spec) => {
                if let Err(e) = self.editor.new_map_step(&spec) {
                    self.editor.failed(format!("scripted newmap: {e}"));
                }
            }
            Step::Settings {
                snapshots,
                keys,
                page,
                search,
            } => {
                self.editor.open_settings();
                if snapshots {
                    self.editor.settings_state.snapshots_open = true;
                    self.editor.settings_state.page = crate::ui::settings::SettingsPage::Autosave;
                }
                if keys {
                    self.editor.settings_state.keys_open = true;
                    self.editor.settings_state.page = crate::ui::settings::SettingsPage::Editor;
                }
                if let Some(page) = page {
                    match crate::ui::settings::SettingsPage::from_id(&page) {
                        Some(parsed) => self.editor.settings_state.page = parsed,
                        None => self
                            .editor
                            .failed(format!("scripted settings: no settings page '{page}'")),
                    }
                }
                if let Some(search) = search {
                    self.editor.settings_state.search = search;
                }
            }
            Step::Autosave => self.autosave(),
            Step::Restore(name) => {
                let found = self.editor.project_dir().and_then(|dir| {
                    crate::ui::settings::snapshots(&dir)
                        .into_iter()
                        .find(|snapshot| snapshot.name == name)
                        .map(|snapshot| snapshot.dir)
                });
                match found {
                    Some(dir) => self.restore_snapshot(&dir),
                    None => self
                        .editor
                        .failed(format!("scripted restore: no snapshot '{name}'")),
                }
            }
            Step::Capture(name) => match self.options.capture_dir.clone() {
                Some(dir) => {
                    let clean: String = name
                        .chars()
                        .map(|c| {
                            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                                c
                            } else {
                                '_'
                            }
                        })
                        .collect();
                    self.captures = self.captures.saturating_add(1);
                    self.pending_capture =
                        Some(dir.join(format!("{:02}_{clean}.png", self.captures)));
                }
                None => self
                    .editor
                    .failed("scripted capture: the run names no --capture-dir"),
            },
            Step::Probe(path) => match self.fresh_probe_value(&path) {
                Ok(value) => println!("editor-probe: {path} = {value}"),
                Err(why) => {
                    println!("editor-probe: {path} = ?");
                    self.editor.failed(format!("scripted probe: {why}"));
                }
            },
        }
        if let Some(notice) = self.editor.notice.as_ref().filter(|n| n.is_error()) {
            let text = notice.text().to_string();
            if before.as_ref() != Some(&text) {
                self.script_failures
                    .push(format!("step {}: {text}", self.next_step));
            }
        }
    }

    /// [`Self::probe_value`] after the Effects editor has read the mod's lists again (a probe may
    /// run on another tab, where no frame of the editor has read them).
    fn fresh_probe_value(&mut self, key: &str) -> Result<String, String> {
        if key.starts_with("effects.") {
            self.editor.particles.refresh_mod();
        }
        if key.trim() == "play.running" {
            return Ok(if self.play.running() { "yes" } else { "no" }.to_string());
        }
        if key.trim() == "play.report" {
            return Ok(crate::terrain::play::Play::report());
        }
        self.probe_value(key)
    }

    /// One state value a `probe:KEY` step prints and a scenario's `expect` checks. The editor is
    /// the only place that knows these; the runner has no way into another process's memory.
    fn probe_value(&self, key: &str) -> Result<String, String> {
        let yes_no = |b: bool| if b { "yes" } else { "no" }.to_string();
        let editor = &self.editor;
        Ok(match key.trim() {
            "tab" => editor.tab.title().to_string(),
            "project.open" => yes_no(!editor.no_project()),
            "project.name" => editor.project.display_name.clone(),
            // The same state the title bar's project chip and the window title read: every
            // editor whose work waits for Save, not only the project file's own flag.
            "project.dirty" => yes_no(editor.has_unsaved()),
            "project.saved" => yes_no(editor.path.as_ref().is_some_and(|p| p.is_file())),
            // The OS window title the shell sets, marker included: the same unsaved state the
            // project chip shows (round 25: a title that said unsaved over a saved header).
            "title" => window_title(
                &editor.project,
                editor.path.as_deref(),
                editor.has_unsaved(),
                !editor.no_project(),
            ),
            "history.len" => editor.history.len().to_string(),
            "history.cursor" => editor.history.cursor().to_string(),
            "history.last" => editor
                .history
                .steps()
                .last()
                .map(|s| s.name().to_string())
                .unwrap_or_default(),
            "history.lastowner" => editor
                .history
                .steps()
                .last()
                .map(|s| s.owner().id().to_string())
                .unwrap_or_default(),
            "script.file" => editor.script.buffer.file_name(),
            "script.dirty" => yes_no(editor.script.buffer.is_dirty()),
            "script.readonly" => yes_no(editor.script.readonly),
            "script.lines" => editor.script.buffer.line_count().to_string(),
            "script.commits" => editor.script.buffer.commits().to_string(),
            "script.status" => editor.script.status.clone(),
            "quests.count" => editor.campaign.quest_ui.book.quests.len().to_string(),
            "quests.selected" => editor
                .campaign
                .quest_ui
                .selected
                .map(|id| id.to_string())
                .unwrap_or_default(),
            "quests.pending" => {
                yes_no(editor.campaign.quest_ui.book != editor.campaign.quest_ui.saved)
            }
            "quests.name" => editor
                .campaign
                .quest_ui
                .selected
                .and_then(|id| editor.campaign.quest_ui.book.quest(id))
                .map(|q| q.name.clone())
                .unwrap_or_default(),
            "quests.objectives" => editor
                .campaign
                .quest_ui
                .selected
                .and_then(|id| editor.campaign.quest_ui.book.quest(id))
                .map(|q| q.objectives.len().to_string())
                .unwrap_or_default(),
            "quests.objective-remove" => editor
                .campaign
                .quest_ui
                .objective_remove_at
                .map_or_else(
                    || "not drawn".to_string(),
                    |pos| format!("{:.0},{:.0}", pos.x, pos.y),
                ),
            publish if publish.starts_with("publish.") => editor
                .package
                .probe(publish.trim_start_matches("publish."))
                .ok_or_else(|| format!("unknown probe '{publish}'"))?,
            "spells.loaded" => yes_no(self.editor.data.spells().doc().is_some()),
            effects if effects.starts_with("effects.") => self
                .editor
                .particles
                .probe(effects.trim_start_matches("effects."))
                .ok_or_else(|| format!("unknown probe '{effects}'"))?,
            "assets.page" => editor.assets.page.id().to_string(),
            "assets.kind" => editor
                .assets
                .category
                .map_or_else(|| "all".to_string(), |kind| kind.id().to_string()),
            "assets.selected" => editor.assets.chosen_count().to_string(),
            "assets.favourites" => editor.assets.favourite_count().to_string(),
            "assets.favourites_only" => yes_no(editor.assets.favourites_only),
            "assets.usages" => editor.assets.usage_count().to_string(),
            "assets.usages.scanning" => yes_no(
                editor
                    .assets
                    .selected()
                    .and_then(|asset| editor.assets.usages_of(asset))
                    .is_some_and(|set| set.scanning),
            ),
            "assets.licence" => editor
                .assets
                .selected()
                .and_then(|asset| asset.provenance_line())
                .unwrap_or_default(),
            "assets.shown" => editor.assets.visible_count().to_string(),
            "assets.pack_entries" => editor.assets.pack.entry_count().to_string(),
            "assets.pack_selected" => editor.assets.pack.selected_name().to_string(),
            "assets.pack_zip" => yes_no(editor.assets.pack.zip_readable()),
            "assets.pack_preview" => editor.assets.pack.preview_kind().to_string(),
            "assets.movietiles" => editor.assets.movie_tiles().to_string(),
            "newmap.ground" => editor
                .new_map
                .as_ref()
                .map(|state| state.ground_label_text(editor.terrain.art.as_deref()))
                .unwrap_or_default(),
            "dock.tab" => editor.dock.tab.id().to_string(),
            "settings.page" => editor.settings_state.page.id().to_string(),
            // The start page's "Open the Undead example" button, its centre in window points
            // the last frame drew (a click at it presses the button itself, GAMEDATA-UNDEAD).
            "start.undead-button" => editor.start_undead_button.map_or_else(
                || "not drawn".to_string(),
                |pos| format!("{:.0},{:.0}", pos.x, pos.y),
            ),
            // The Undead example's folder ask is up (the click on the start page's button
            // opened it; Esc or Cancel takes it down).
            "dialog.undead" => yes_no(editor.undead_dialog()),
            "settings.search" => editor.settings_state.search.clone(),
            layout if layout.starts_with("layout.doc.") => {
                let doc = editor.uilayout.doc_editor();
                match layout.trim_start_matches("layout.doc.") {
                    "screens" => doc.document().screens.len().to_string(),
                    "screen" => doc.screen().map(|s| s.key.clone()).unwrap_or_default(),
                    "elements" => doc.screen().map_or(0, |s| s.elements.len()).to_string(),
                    "selected" => doc.selected().map(|e| e.name.clone()).unwrap_or_default(),
                    "dirty" => yes_no(doc.is_dirty()),
                    "undo" => doc.undo_depth().to_string(),
                    "resolution" => {
                        let (w, h) = doc.resolution();
                        format!("{w}x{h}")
                    }
                    "handlers" => doc.handlers().len().to_string(),
                    "backdrop" => doc.backdrop_luma().to_string(),
                    "saved" => yes_no(doc.file().is_some_and(|f| crate::staged::is_file(&f))),
                    "message" => doc.message().unwrap_or_default().to_string(),
                    other => return Err(format!("unknown probe 'layout.doc.{other}'")),
                }
            }
            "campaign.view" => editor.campaign.view.label().to_string(),
            "script.cursor_line" => editor.script.cursor_line().to_string(),
            "script.first_line" => editor.script.code_view.map_or(0, |v| v.visible().0).to_string(),
            "script.last_line" => editor.script.code_view.map_or(0, |v| v.visible().1).to_string(),
            "script.reveals" => {
                let caret = editor.script.cursor_line();
                yes_no(editor.script.code_view.is_some_and(|v| v.shows(caret)))
            }
            "script.scroll" => editor.script.code_view.map_or_else(
                || "none".to_string(),
                |v| {
                    format!("offset {:.1}, height {:.1}, row {:.1}, content {:.1}, {} line{}", 
                        v.offset,  v.height,  v.row,  v.content,  v.lines
                    , crate::ui::widgets::plural_suffix(v.lines))
                },
            ),
            // UX-22: the Project hub, its Play settings and the session the project keeps.
            "hub.maps" => editor.hub_census_probe().maps.to_string(),
            "hub.units" => editor.hub_census_probe().units.to_string(),
            "hub.spells" => editor.hub_census_probe().spells.to_string(),
            "hub.scripts" => editor.hub_census_probe().scripts.to_string(),
            "hub.quests" => editor.hub_census_probe().quests.to_string(),
            "hub.assets" => editor.hub_census_probe().assets.to_string(),
            "hub.check.errors" => editor.problems.counts().errors.to_string(),
            "hub.check.warnings" => editor.problems.counts().warnings.to_string(),
            "hub.check.infos" => editor.problems.counts().infos.to_string(),
            "hub.check.rows" => editor.problems.rows().len().to_string(),
            "play.target" => match editor.project.play.target {
                crate::project::PlayTarget::Map => "map",
                crate::project::PlayTarget::Campaign => "campaign",
                crate::project::PlayTarget::FreeGame => "free-game",
            }
            .to_string(),
            "play.map" => editor.project.play.map.clone(),
            "play.install" => editor.project.play.install.clone(),
            "play.language" => editor
                .project
                .play
                .language
                .unwrap_or(editor.settings.language)
                .to_string(),
            "session.tab" => editor.project.session.tab.clone(),
            "session.selection" => editor.project.session.selection.clone(),
            "catalog.search" => editor.catalog.search_text().to_string(),
            "place.selection" => crate::place::details::selection_line(editor.place.selection),
            "place.cell" => editor
                .terrain
                .map
                .as_ref()
                .and_then(|map| editor.place.cell_of(map, editor.place.selection))
                .map_or_else(|| "none".to_string(), |(x, y)| format!("{x},{y}")),
            "place.total" => {
                let mut total = editor
                    .terrain
                    .map
                    .as_ref()
                    .map_or(0, |map| map.start_buildings().len());
                for family in crate::place::Family::ALL {
                    if family != crate::place::Family::Building {
                        total += editor.place.count(family);
                    }
                }
                total.to_string()
            }
            // The meshes the selected placement draws with, from the map tab's object library
            // (the monument repair's probe, FACTION-01-6): the kind's row in the library the
            // viewport holds, else the editor's re-read one.
            "place.meshes" => {
                let kind = editor
                    .terrain
                    .map
                    .as_ref()
                    .and_then(|map| editor.place.kind_of(map, editor.place.selection));
                let library = self
                    .state
                    .as_ref()
                    .and_then(|state| state.viewport.as_ref())
                    .and_then(|viewport| viewport.place_library.as_ref())
                    .or(editor.map_library.as_deref());
                kind.and_then(|kind| library.and_then(|library| library.object(kind)))
                    .map(|art| art.meshes.join(","))
                    .ok_or_else(|| "the selected placement draws no library row".to_string())?
            }
            "cinematic.eye" => {
                let eye = editor.cinematic.free_fly_eye();
                format!("{:.2},{:.2},{:.2}", eye[0], eye[1], eye[2])
            }
            "cinematic.filter" => editor.cinematic.filter_text().to_string(),
            "problems.effect" => editor
                .problems
                .rows_of(crate::ui::problems::Source::Effect)
                .len()
                .to_string(),
            "problems.asset" => editor
                .problems
                .rows_of(crate::ui::problems::Source::Asset)
                .len()
                .to_string(),
            "problems.faction" => editor
                .problems
                .rows_of(crate::ui::problems::Source::Faction)
                .len()
                .to_string(),
            "problems.fix" => editor.problems_fix_at.map_or_else(
                || "not drawn".to_string(),
                |pos| format!("{:.0},{:.0}", pos.x, pos.y),
            ),
            "captures" => self.captures.to_string(),
            "status" => editor
                .notice
                .as_ref()
                .map(|n| n.text().to_string())
                .unwrap_or_default(),
            // The Factions editor's own values (EDT-03/EDT-04): one route, in the app.
            key if key.starts_with("faction.") => {
                return editor.faction_probe(key);
            }
            other => {
                return Err(format!(
                    "no probe '{other}' (tab, title, project.open|name|dirty|saved, history.len|cursor|last|lastowner, \
                     script.file|dirty|readonly|lines|commits|status|cursor_line|first_line|last_line|reveals, \
                     quests.count|selected|pending|name|objectives|objective-remove, campaign.view, dock.tab, \
                     settings.page|search, \
                     hub.maps|units|spells|scripts|quests|assets, hub.check.errors|warnings|infos|rows, \
                     play.target|map|install|language|running|report, session.tab|selection, effects.*, \
                     catalog.search, place.selection|cell|total|meshes, cinematic.eye|filter, problems.faction|effect|asset|fix, \
                     assets.page|kind|selected|favourites|favourites_only|usages|usages.scanning|licence|shown|movietiles, \
                     publish.key|keyid|keyfile|message|message.failed|published|release_json|signature|publisher|originals, \
                     spells.loaded, faction.*, captures, status)"
                ))
            }
        })
    }

    /// The picture this frame writes: a `capture:` step's own, else the final `--capture` once a
    /// scripted run has carried out every step and drawn its settle frames.
    fn capture_for_frame(&self) -> Option<PathBuf> {
        if let Some(path) = self.pending_capture.as_ref() {
            return Some(path.clone());
        }
        let script_done = self.script_done();
        final_capture_due(&self.options, self.frames, self.settle, script_done)
            .then(|| self.options.capture.clone())
            .flatten()
    }

    /// Whether every scripted step has run and no `wait:` holds the run.
    fn script_done(&self) -> bool {
        !self.options.script.is_empty()
            && self.next_step >= self.options.script.len()
            && self.hold_until.is_none()
    }

    /// Validate and write the project to `path`, then everything else the one Save writes.
    /// Whether the window may close now: the save-first question comes first (UX-07). The
    /// platform's close request (`WindowEvent::CloseRequested`) and the menu's Quit end here.
    fn close_requested(&mut self) -> bool {
        !self.editor.ask_guard(crate::app::Guarded::Quit)
    }

    /// Write the project (and everything the one Save writes) to `path`. `false` when the project
    /// was refused or a write failed.
    fn save_to(&mut self, path: PathBuf) -> bool {
        self.editor.path = Some(path);
        self.save_everything()
    }
}

/// The frames a run draws after its script is done (and before the final capture); `None` when the
/// run names neither `--frames` nor a capture, so it ends with its script.
fn settle_target(options: &Options) -> Option<u64> {
    if let Some(frames) = options.frames {
        return Some(frames.max(1));
    }
    (options.capture.is_some() || options.capture_dir.is_some()).then_some(DEFAULT_CAPTURE_FRAMES)
}

/// Whether the run is over once `frames_drawn` frames and `settle` settle frames have been drawn:
/// a plain frame count, or a script's last step and its settle frames. A scripted run is never cut
/// short by frames a `wait:` held (`EDITOR-PROOF-1`: `wait:` lasts as many
/// frames as the wall clock gives it, so counting from the start ended the run before its later
/// steps ran).
fn run_over_at(options: &Options, frames_drawn: u64, settle: u64, script_done: bool) -> bool {
    if options.script.is_empty() {
        return options.frames.is_some_and(|n| frames_drawn >= n);
    }
    script_done && settle_target(options).is_none_or(|n| settle >= n)
}

/// Whether the final `--capture` is written on this frame: the last of the run's frames.
fn final_capture_due(options: &Options, frames_drawn: u64, settle: u64, script_done: bool) -> bool {
    let Some(target) = settle_target(options) else {
        return false;
    };
    if options.script.is_empty() {
        return frames_drawn.saturating_add(1) >= target;
    }
    script_done && settle.saturating_add(1) >= target
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        match build_state(event_loop, &self.options) {
            Ok(state) => {
                // A capture asks for physical pixels: one egui point per pixel. The interface
                // scale multiplies that base, so the scale setting is applied from it.
                let native = (state.window.scale_factor() as f32).max(0.1);
                self.editor.set_base_zoom(
                    if self.options.capture.is_some() || self.options.capture_dir.is_some() {
                        1.0 / native
                    } else {
                        1.0
                    },
                );
                state.window.request_redraw();
                self.state = Some(state);
            }
            Err(e) => {
                self.failure = Some(format!("create window: {e}"));
                event_loop.exit();
            }
        }
    }

    /// The window sleeps between requests, but not past a repaint that is due.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        let flow = match state.wake_at {
            Some(due) if due <= std::time::Instant::now() => {
                state.wake_at = None;
                state.window.request_redraw();
                ControlFlow::Wait
            }
            Some(due) => ControlFlow::WaitUntil(due),
            None => ControlFlow::Wait,
        };
        event_loop.set_control_flow(flow);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if self.state.is_none() {
            return;
        }
        // A scripted run's step for this frame comes before the frame it changes; a `wait:` step
        // holds the run until its deadline passes.
        if matches!(event, WindowEvent::RedrawRequested) {
            let held = self
                .hold_until
                .is_some_and(|until| std::time::Instant::now() < until);
            if held {
                if let Some(state) = self.state.as_ref() {
                    state.window.request_redraw();
                }
            } else {
                self.hold_until = None;
                self.run_step();
            }
        }
        // A platform close request asks the save-first question before the window may close
        // (UX-07): the question is set here and the frame after this one draws it.
        if let WindowEvent::CloseRequested = &event {
            if self.editor.ask_guard(crate::app::Guarded::Quit) {
                if let Some(state) = self.state.as_ref() {
                    state.window.request_redraw();
                }
                return;
            }
        }
        // The bounded run's bookkeeping for this frame, read before the window state is borrowed:
        // a scripted run's end counts the settle frames this frame is about to draw.
        let scripted = !self.options.script.is_empty();
        let script_done_now = self.script_done();
        let run_ends_now = run_over_at(
            &self.options,
            self.frames.saturating_add(1),
            self.settle.saturating_add(u64::from(script_done_now)),
            script_done_now,
        );
        let owes_frames = if scripted {
            !run_ends_now
        } else {
            self.options
                .frames
                .is_some_and(|frames| self.frames < frames)
        };
        let capture_this_frame = self.capture_for_frame();
        let Some(state) = self.state.as_mut() else {
            return;
        };
        // egui sees every event it can use; the shell keeps the ones egui does not own (close,
        // resize, redraw).
        let response = state.egui_winit.on_window_event(&state.window, &event);
        let mut close = false;
        match event {
            // A platform close request asks the same save-first question as the menu's Quit
            // (UX-07): a question that is up keeps the window open until it is answered.
            WindowEvent::CloseRequested => close = true,
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    state.resize(size.width, size.height);
                    state.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                let size = state.window.inner_size();
                if size.width > 0 && size.height > 0 {
                    state.resize(size.width, size.height);
                    state.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = draw_frame(
                    state,
                    &mut self.editor,
                    capture_this_frame.as_deref(),
                    &mut self.pending_key,
                    &mut self.pending_text,
                    &self.held_keys,
                    &mut self.pending_release,
                    self.scripted_pointer,
                    &mut self.pending_click,
                ) {
                    self.failure = Some(format!("draw: {e}"));
                    close = true;
                } else {
                    self.pending_capture = None;
                    let title = window_title(
                        &self.editor.project,
                        self.editor.path.as_deref(),
                        self.editor.has_unsaved(),
                        !self.editor.no_project(),
                    );
                    if state.window.title() != title {
                        state.window.set_title(&title);
                    }
                    self.frames = self.frames.saturating_add(1);
                    // A scripted run counts its settle frames only once its last step has run:
                    // `--frames` never ends a run before its later steps (`wait:` included).
                    if script_done_now {
                        self.settle = self.settle.saturating_add(1);
                    }
                    if run_ends_now {
                        close = true;
                    }
                    // `--fps`: the free-running measurement ends after its seconds.
                    if let Some(viewport) = state.viewport.as_mut() {
                        viewport.fps.frame();
                    }
                    if let Some(seconds) = self.options.fps_seconds {
                        if let Some(viewport) = state.viewport.as_ref() {
                            let (_, elapsed, ..) = viewport.fps.report();
                            if elapsed >= f64::from(seconds) {
                                let (frames, elapsed, fps, mean, worst) = viewport.fps.report();
                                println!(
                                    "fps {:.1} over {frames} frame{} in {elapsed:.2} s \
                                     (mean {mean:.2} ms, worst {worst:.2} ms) at {}x{}",
                                    fps,
                                    crate::ui::widgets::plural_suffix(frames),
                                    state.config.width,
                                    state.config.height
                                );
                                close = true;
                            }
                        }
                    }
                    // Repaint on demand: egui asks for the next frame when an animation or an
                    // interaction needs one, and the window sleeps between requests. A bounded
                    // run also draws every frame it still owes, and a held `wait:` step keeps
                    // the window awake.
                    let measuring = self.options.fps_seconds.is_some();
                    if owes_frames
                        || measuring
                        || self.hold_until.is_some()
                        || state.egui.has_requested_repaint()
                    {
                        state.window.request_redraw();
                    }
                }
            }
            _ => {
                if response.repaint {
                    state.window.request_redraw();
                }
            }
        }
        // The panels' requests, carried out after the frame that made them.
        let actions = self.editor.take_actions();
        if let Some(action) = actions.last() {
            close |= self.handle_action(action.clone());
            // A request changes what the panels show (a saved marker, a notice): draw it now.
            if let Some(state) = self.state.as_ref() {
                state.window.request_redraw();
            }
        }
        // The settings file follows a change at the next frame boundary (the recent list, the
        // session, the game folder): cheap while nothing changed.
        if self.editor.settings_dirty() {
            self.editor.persist_settings();
        }
        // The Map tab's own keys the registry does not hold (`ui::map_tab::view_keys`).
        let map_tab = self.editor.tab == Tab::Map;
        let keys = self.state.as_ref().map(|state| {
            if map_tab {
                crate::ui::map_tab::view_keys(&state.egui)
            } else {
                Default::default()
            }
        });
        if let Some(keys) = keys {
            keys.apply(&mut self.editor.terrain);
            if keys != Default::default() {
                if let Some(state) = self.state.as_ref() {
                    state.window.request_redraw();
                }
            }
        }
        if close {
            // A scripted step that reported a failure is the run's failure: a scenario must not
            // pass on a step that did nothing (the runner reads the exit status).
            if self.failure.is_none() && !self.script_failures.is_empty() {
                self.failure = Some(format!(
                    "scripted run failed: {}",
                    self.script_failures.join("; ")
                ));
            }
            // The session (project, tab, map and camera) is written with the settings, so the
            // next start puts the modder back where they were.
            self.editor.persist_settings();
            // Release the GPU state (surface, device, renderer) while the window and the event
            // loop are still alive, so it is torn down in a defined order instead of during
            // process exit (an exit-time teardown has flaked on this machine's driver: a silent
            // `STATUS_STACK_BUFFER_OVERRUN` after the last frame).
            // The catalogue's icon worker owns a GPU device of its own: it leaves first.
            self.editor.catalog.shutdown();
            self.state = None;
            event_loop.exit();
        }
    }
}

/// One failed editor of the Save, named as the status line names it. The map keeps its own reason
/// (`map: <why>`), so a locked or unwritable file is reported instead of the bare word (B7).
fn map_failure(reason: &str) -> String {
    format!("map: {reason}")
}

/// The status line of a Save that met failures: one line that starts with `save:` and names every
/// reason, so the first failure's own words are kept (B7).
fn save_failure_line(errors: &[String]) -> String {
    format!("save: {}", errors.join("; "))
}

/// One frame of the window: run the panels, tessellate, draw, present, and write `capture` when
/// this frame has one.
#[allow(clippy::too_many_arguments)]
fn draw_frame(
    state: &mut State,
    editor: &mut Editor,
    capture: Option<&Path>,
    pending_key: &mut Option<crate::ui::shortcuts::Chord>,
    pending_text: &mut Option<String>,
    held_keys: &[crate::ui::shortcuts::Chord],
    pending_release: &mut Vec<crate::ui::shortcuts::Chord>,
    scripted_pointer: Option<egui::Pos2>,
    pending_click: &mut Option<egui::Pos2>,
) -> R<()> {
    draw_frame_to(
        state,
        editor,
        capture,
        pending_key,
        pending_text,
        held_keys,
        pending_release,
        scripted_pointer,
        pending_click,
    )
}

/// Draw one frame; when `capture` is set, read the presented picture back to that PNG first.
#[allow(clippy::too_many_arguments)]
fn draw_frame_to(
    state: &mut State,
    editor: &mut Editor,
    capture: Option<&Path>,
    pending_key: &mut Option<crate::ui::shortcuts::Chord>,
    pending_text: &mut Option<String>,
    held_keys: &[crate::ui::shortcuts::Chord],
    pending_release: &mut Vec<crate::ui::shortcuts::Chord>,
    scripted_pointer: Option<egui::Pos2>,
    pending_click: &mut Option<egui::Pos2>,
) -> R<()> {
    let mut raw_input = state.egui_winit.take_egui_input(&state.window);
    // A `pointer:` step's position arrives as an ordinary pointer event every frame, so the
    // widget under it is hovered and egui's tooltip machinery runs on it.
    if let Some(pos) = scripted_pointer {
        raw_input.events.push(egui::Event::PointerMoved(pos));
    }
    // A `click:` step's press and release arrive as ordinary pointer events at the position,
    // so the widget under it is clicked exactly as a person's press would click it.
    if let Some(pos) = pending_click.take() {
        raw_input.events.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            raw_input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
        }
    }
    // A `type:` step's text arrives as an ordinary typing event, so a focused field edits as it
    // does from a keyboard.
    if let Some(text) = pending_text.take() {
        raw_input.events.push(egui::Event::Text(text));
    }
    // A `release:` step's key gives one release event, so `key_down` turns false again.
    for chord in pending_release.drain(..) {
        raw_input.events.push(egui::Event::Key {
            key: chord.key,
            physical_key: Some(chord.key),
            pressed: false,
            repeat: false,
            modifiers: chord.modifiers(),
        });
    }
    // A `hold:` step's keys are down every frame until released.
    for chord in held_keys {
        raw_input.events.push(egui::Event::Key {
            key: chord.key,
            physical_key: Some(chord.key),
            pressed: true,
            repeat: true,
            modifiers: chord.modifiers(),
        });
    }
    // A `press:` step's key arrives as an ordinary key event, so the frame consumes it through
    // the same input the keyboard sends. The release follows in the same frame: a scripted press
    // is one tap, not a key left held down.
    if let Some(chord) = pending_key.take() {
        for pressed in [true, false] {
            raw_input.events.push(egui::Event::Key {
                key: chord.key,
                physical_key: Some(chord.key),
                pressed,
                repeat: false,
                modifiers: chord.modifiers(),
            });
        }
    }
    let full_output = state.egui.run_pass(raw_input, |ctx| editor.ui(ctx));
    // The terrain editor's viewport: the map's scene under the panels, from the rectangle the
    // panels left for it.
    let wanted = editor.terrain.take_wanted();
    sync_viewport(state, editor, &wanted)?;
    state
        .egui_winit
        .handle_platform_output(&state.window, full_output.platform_output.clone());
    let pixels_per_point = state.egui.pixels_per_point();
    let screen = ScreenDescriptor {
        size_in_pixels: [state.config.width, state.config.height],
        pixels_per_point,
    };
    let primitives = state.egui.tessellate(full_output.shapes, pixels_per_point);
    for (id, deltas) in &full_output.textures_delta.set {
        for delta in deltas {
            state
                .renderer
                .update_texture(&state.context.device, &state.context.queue, *id, delta);
        }
    }
    let texture = match state.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
        _ => return Ok(()),
    };
    let view = texture
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    // The frame's first pass: the background egui's panels stand on, cleared over the whole
    // surface. It goes out before the scene, so the scene's own render pass can load it.
    let mut background =
        state
            .context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("editor background"),
            });
    {
        let _pass = background.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("editor background"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.09,
                        g: 0.095,
                        b: 0.105,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }
    state.context.queue.submit([background.finish()]);
    // The viewport's 3-D scene is drawn into its own picture and put on the surface *before* the
    // egui pass. Every panel, window, popup and tooltip egui draws then lands on top of the map,
    // and the Map tab's central panel paints no fill over the viewport rectangle
    // (`Editor::centre`), so the scene is not covered. The blit stays scissored to the viewport's
    // rectangle, which is exactly the ground the terrain view leaves for it.
    let scissor = viewport_scissor(editor, state);
    if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
        let ppp = state.egui.pixels_per_point();
        eprintln!(
            "editor: viewport rect {:?} (ppp {ppp}) -> scissor {scissor:?}, surface {}x{}",
            editor.terrain.viewport_rect, state.config.width, state.config.height
        );
    }
    if let (Some(viewport), Some((_, _, w, h))) = (state.viewport.as_mut(), scissor) {
        // The picture is the viewport's own size: the scene is drawn into it (the renderer
        // clears the whole picture, which is the rectangle and nothing else).
        if viewport.size != (w, h) || viewport.target.is_none() {
            viewport.target = Some(ViewportTarget::new(
                &state.context.device,
                state.config.format,
                w,
                h,
            ));
            viewport.size = (w, h);
            viewport.renderer.set_camera(viewport_camera(editor, w, h));
        }
        if let Some(target) = viewport.target.as_ref() {
            viewport.renderer.render_to(
                &state.context.device,
                &state.context.queue,
                &viewport.scene,
                &target.colour,
                &target.depth,
                w,
                h,
            );
        }
    }
    if let (Some(viewport), Some((x, y, w, h))) = (state.viewport.as_ref(), scissor) {
        if let Some(target) = viewport.target.as_ref() {
            let mut blit =
                state
                    .context
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("editor viewport blit"),
                    });
            {
                let mut pass = blit.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("editor viewport blit"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
                pass.set_scissor_rect(x, y, w, h);
                pass.set_pipeline(&target.pipeline);
                pass.set_bind_group(0, &target.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            state.context.queue.submit([blit.finish()]);
        }
    }
    // The egui pass loads the picture the scene left; it is recorded once the vertex data it
    // reads is written (egui refuses a draw before `update_buffers`). Everything egui draws —
    // panels, windows, popups, tooltips — is above the map.
    let mut encoder =
        state
            .context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("editor egui"),
            });
    let user_cmd = state.renderer.update_buffers(
        &state.context.device,
        &state.context.queue,
        &mut encoder,
        &primitives,
        &screen,
    );
    {
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("editor egui"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let mut pass = pass.forget_lifetime();
        state.renderer.render(&mut pass, &primitives, &screen);
    }
    state
        .context
        .queue
        .submit(user_cmd.into_iter().chain([encoder.finish()]));
    if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
        let _ = state
            .context
            .device
            .poll(wgpu::PollType::wait_indefinitely());
        if let Some(viewport) = state.viewport.as_ref() {
            if let Some(target) = viewport.target.as_ref() {
                let rgba = sf_render::gpu::read_texture_rgba8(
                    &state.context.device,
                    &state.context.queue,
                    &target.texture,
                    viewport.size.0,
                    viewport.size.1,
                )?;
                sf_render::write_png(
                    &std::env::temp_dir().join("openforce-editor-picture.png"),
                    &sf_render::GpuFrame {
                        width: viewport.size.0,
                        height: viewport.size.1,
                        rgba8: rgba,
                    },
                )?;
            }
        }
    }
    for id in &full_output.textures_delta.free {
        state.renderer.free_texture(id);
    }
    // Every set delta is uploaded above; the delta set refuses to be dropped unapplied.
    let mut textures_delta = full_output.textures_delta;
    textures_delta.set.clear();
    textures_delta.clear();
    // The capture reads the picture back before it is presented: the surface texture is still
    // ours until `present`.
    if let Some(path) = capture {
        write_capture(state, &texture.texture, path)?;
    }
    state.context.queue.present(texture);
    // Repaint when egui asked for it (an animation, a hover, a click's feedback).
    if full_output
        .viewport_output
        .values()
        .any(|v| v.repaint_delay.is_zero())
    {
        state.window.request_redraw();
    }
    // A later repaint (a load on its thread, a preview's next pose) wakes the window by itself.
    state.wake_at = full_output
        .viewport_output
        .values()
        .map(|v| v.repaint_delay)
        .min()
        .and_then(wake_time);
    Ok(())
}

/// When a repaint egui asked for after `delay` is due: none for an immediate one (the caller
/// redraws at once) and for "no repaint" (egui says so with an endless delay).
fn wake_time(delay: std::time::Duration) -> Option<std::time::Instant> {
    const ENDLESS: std::time::Duration = std::time::Duration::from_secs(3600);
    (!delay.is_zero() && delay < ENDLESS).then(|| std::time::Instant::now() + delay)
}

/// Read the presented surface back and write it as a PNG (the capture path's own writer).
fn write_capture(state: &State, texture: &wgpu::Texture, path: &Path) -> R<()> {
    if !state.can_capture {
        return Err(err(
            ErrorKind::Unsupported,
            "the surface cannot be read back (no COPY_SRC)",
        ));
    }
    let (width, height) = (state.config.width, state.config.height);
    let mut rgba8 = sf_render::gpu::read_texture_rgba8(
        &state.context.device,
        &state.context.queue,
        texture,
        width,
        height,
    )?;
    if matches!(
        state.config.format,
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
    ) {
        for px in rgba8.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
    }
    for px in rgba8.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    sf_render::write_png(
        path,
        &sf_render::GpuFrame {
            width,
            height,
            rgba8,
        },
    )?;
    eprintln!("editor: wrote {} ({width}x{height})", path.display());
    Ok(())
}

/// The viewport's rectangle in physical pixels: `(x, y, width, height)`, clamped to the surface.
fn viewport_scissor(editor: &Editor, state: &State) -> Option<(u32, u32, u32, u32)> {
    // A hidden tab draws no map, but the scene stays loaded (only the drawing is skipped).
    if !editor.terrain.has_map() || editor.tab != Tab::Map {
        return None;
    }
    let rect = editor.terrain.viewport_rect?;
    let ppp = state.egui.pixels_per_point().max(0.1);
    let x = (rect.min.x * ppp).max(0.0) as u32;
    let y = (rect.min.y * ppp).max(0.0) as u32;
    let w = (rect.width() * ppp).max(0.0) as u32;
    let h = (rect.height() * ppp).max(0.0) as u32;
    let w = w.min(state.config.width.saturating_sub(x));
    let h = h.min(state.config.height.saturating_sub(y));
    (w > 1 && h > 1).then_some((x, y, w, h))
}

/// The install's art for the viewport: opened once per map and kept on the editor (a rebuild
/// would otherwise re-read the paks and every ground texture).
fn art_for(editor: &mut Editor) -> Option<std::rc::Rc<sf_render::Art>> {
    if let Some(art) = &editor.terrain.art {
        return Some(art.clone());
    }
    let install = editor.terrain.install.clone()?;
    let cff = install.join("data").join("GameData.cff");
    let art = sf_data::Database::load(&cff)
        .and_then(|db| crate::install::open_art(&install, &db))
        .map_err(|e| eprintln!("editor: art unavailable: {e}"))
        .ok()?;
    let art = std::rc::Rc::new(art);
    editor.terrain.art = Some(art.clone());
    Some(art)
}

/// The climate the viewport draws as one byte (255: the map's own type) — part of the scene's
/// identity, because a previewed weather type changes every ground colour.
fn climate_byte(editor: &Editor) -> u8 {
    match editor.terrain.climate {
        crate::terrain::climate::ClimateChoice::Map => u8::MAX,
        crate::terrain::climate::ClimateChoice::Type(kind) => kind,
    }
}

/// Keep the viewport's renderer and scene in step with the editor: a rebuild when the map or the
/// view mode changed, and the ground's vertices re-uploaded where a stroke moved them.
///
/// The scene outlives its tab: another tab stops it being drawn, but nothing about it is dropped
/// or rebuilt, so coming back is immediate ([`crate::ui::scene_life`] holds the counter the test
/// reads).
fn sync_viewport(
    state: &mut State,
    editor: &mut Editor,
    wanted: &crate::terrain::ui::Wanted,
) -> R<()> {
    // A re-read object library that landed after this viewport was built (the monument repair
    // wrote the mod's sql_object.lua, and the read ran off the UI thread): the scene is built
    // again with it, so the map's objects draw what the repaired files say (FACTION-01-6).
    if let Some(fresh) = &editor.map_library {
        let built = state
            .built_library
            .as_ref()
            .is_some_and(|built| std::sync::Arc::ptr_eq(built, fresh));
        if !built {
            state.viewport = None;
        }
    }
    // A closed map drops the scene; another tab only stops it being drawn.
    if !editor.terrain.has_map() {
        state.viewport = None;
        editor.map_tab.life.forget();
        return Ok(());
    }
    let shown = editor.tab == Tab::Map;
    let mode = editor.terrain.mode;
    let signature = {
        let map = editor.terrain.map.as_ref();
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash, Hasher};
        map.map(|m| (m.source.clone(), m.side())).hash(&mut hash);
        // The starting buildings and e-place's placed things (a place, delete, duplicate or
        // undo) are NOT part of the signature: they change the built scene in place
        // (`place::scene::refresh`, below), where a changed signature would build the whole
        // scene and the renderer anew (seconds on a big map; WP-E-r58 e-placefix).
        (mode as u8, editor.terrain.overlay as u8).hash(&mut hash);
        // The climate the viewport draws (a previewed type changes every ground colour).
        climate_byte(editor).hash(&mut hash);
        // The water sources' depths (and which bodies exist): a depth edit redraws the lakes, not
        // only the ground's cells, so it must not be taken for a tile stroke. The height-derived
        // level and cell count are left out — a height stroke changes them and is patched.
        // r70: the water is NOT part of the signature any more: a water edit replaces the one
        // water mesh on the renderer (`replace_water`), where a changed signature built the whole
        // scene again.
        hash.finish()
    };
    let mut needs_build = editor
        .map_tab
        .life
        .observe(signature, wanted.rebuild_scene, shown);
    // A scene that is not on the GPU (the renderer failed to build earlier) is built again.
    if shown && state.viewport.is_none() {
        needs_build = true;
    }
    // A tile stroke is written into the built ground's cell textures instead of building the whole
    // scene again (the rebuild is 6-9 s on a 512² map; the write is milliseconds). The watch runs
    // every frame, so a stroke shows while it is still under the mouse, and the editor's own
    // "rebuild" request for the tiles — made when the stroke ends — is answered by the write.
    if shown && state.viewport.is_some() {
        match patch_tile_stroke(state, editor, signature) {
            TilePatch::Wrote | TilePatch::Settled => needs_build = false,
            TilePatch::Rebuild => {}
        }
    }
    if needs_build {
        let started = std::time::Instant::now();
        let art = art_for(editor);
        let Some(map) = editor.terrain.map.as_ref() else {
            state.viewport = None;
            return Ok(());
        };
        let doc = map.document();
        let heights = map.heights();
        // The object library the scene's objects draw from: the re-read one when it has landed
        // (FACTION-01-6), else the install's with the mod's own rows over it — read here, where
        // the shipped half is already the art's cached read (PERF-01-100) and the mod's own file
        // is a small source text.
        let mod_dir = editor.project_dir();
        let library = match &editor.map_library {
            Some(library) => (**library).clone(),
            None => art
                .as_deref()
                .map(|art| crate::place::scene::map_library(art, mod_dir.as_deref()))
                .unwrap_or_default(),
        };
        state.built_library = editor.map_library.clone();
        let (scene, report) = match mode {
            crate::terrain::ui::ViewMode::Textured => {
                match (editor.terrain.overlay, editor.terrain.passability.as_ref()) {
                    (crate::terrain::ui::OverlayMode::Passability, Some(pass)) => {
                        crate::terrain::scene::build_with_passability(
                            doc,
                            heights,
                            art.as_deref(),
                            &library,
                            pass,
                        )
                    }
                    _ => crate::terrain::scene::build(doc, heights, art.as_deref(), &library),
                }
            }
            crate::terrain::ui::ViewMode::Tiles => crate::terrain::scene::build_tiles(doc, heights),
        };
        let mut scene = scene;
        // The real building models from the map's own install (the column where a type has none).
        let install = editor.terrain.install.clone();
        crate::terrain::scene::add_start_buildings(
            &mut scene,
            heights,
            map.side(),
            map.start_buildings().records(),
            editor.terrain.selected_building,
            install.as_deref(),
        );
        // e-place's placed buildings, units, objects and start-point markers.
        let placed = crate::place::scene::append(
            &mut scene,
            &mut editor.place,
            map,
            heights,
            map.side(),
            art.as_deref(),
        );
        if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
            eprintln!(
                "editor: scene {mode:?}: {} mesh{}, {} node{}, {} material{}, {} texture{}, \
                 {} placed node{}; notes: {:?}",
                scene.meshes.len(),
                crate::ui::widgets::plural_es(scene.meshes.len()),
                scene.nodes.len(),
                crate::ui::widgets::plural_suffix(scene.nodes.len()),
                scene.materials.len(),
                crate::ui::widgets::plural_suffix(scene.materials.len()),
                scene.textures.len(),
                crate::ui::widgets::plural_suffix(scene.textures.len()),
                placed.nodes,
                crate::ui::widgets::plural_suffix(placed.nodes),
                report.notes
            );
        }
        editor.terrain.scene_report = Some(report);
        // The ground the cell textures were made from: what a later tile stroke writes into.
        let mut ground = crate::ui::tile_watch::GroundWatch::default();
        if let Some(map) = editor.terrain.map.as_ref() {
            let tiles = map.tiles().tiles();
            ground.reset(map.side(), tiles, scene.terrain_surface.as_ref());
        }
        // The built layers hold the grounds the map uses; a stroke that paints another ground of
        // its tile table registers it on first use (`register_missing_grounds`), without a
        // rebuild. The table holds the texels of every tile the layers can show now.
        let book = editor
            .terrain
            .scene_report
            .as_ref()
            .and_then(|report| report.ground_book.clone());
        if let Some(table) = editor
            .terrain
            .scene_report
            .as_ref()
            .and_then(|report| report.tile_texels.as_ref())
        {
            ground.set_tile_texels(table);
        }
        let renderer = sf_render::GpuRenderer::new(&state.context, &scene, state.config.format)?;
        state.viewport = Some(Viewport {
            renderer,
            scene,
            target: None,
            size: (0, 0),
            fps: FpsMeter::default(),
            ground,
            built_rest: signature,
            book,
            // The placed things draw from the same library the scene was built with (the
            // re-read one when it has landed, FACTION-01-6).
            place_library: Some(library.clone()),
            refusal_seen: u64::MAX,
        });
        record_build_time(editor, started.elapsed().as_secs_f64() * 1000.0);
    } else if shown {
        // A placement, delete, duplicate or undo changes the built scene in place; a scene that
        // cannot take it (or carries too many hidden nodes) is built again next frame.
        if refresh_placements(state, editor) == crate::place::scene::Refresh::Rebuild {
            state.viewport = None;
        }
    }
    // The objects near moved ground are laid on it again once the stroke is over (a drag would
    // redraw them every frame).
    editor
        .place
        .reground_cells
        .extend(wanted.ground_cells.iter().copied());
    if !editor.place.reground_cells.is_empty() && !state.egui.input(|i| i.pointer.any_down()) {
        if let (Some(viewport), Some(map)) = (state.viewport.as_mut(), editor.terrain.map.as_ref())
        {
            let art = editor.terrain.art.clone();
            let mod_dir = editor.project_dir();
            let inputs = crate::place::scene::RefreshInputs {
                map,
                heights: map.heights(),
                art: art.as_deref(),
                install: editor.terrain.install.as_deref(),
                mod_dir: mod_dir.as_deref(),
                selected_building: editor.terrain.selected_building,
            };
            let outcome = crate::place::scene::reground(
                &mut viewport.scene,
                &mut viewport.renderer,
                &state.context,
                &mut editor.place,
                &mut viewport.place_library,
                &inputs,
            );
            if outcome == crate::place::scene::Refresh::Rebuild {
                state.viewport = None;
            }
        }
    }
    // A water edit (or a height stroke under a lake): only the water surface changes. A scene
    // built this frame already has it.
    if wanted.water_mesh
        && !needs_build
        && state.viewport.is_some()
        && !replace_water(state, editor)
    {
        state.viewport = None;
    }
    // The red marks on cells an edit refused (a paint stroke under a placed thing, a water level
    // that would flood a building): written when the list changes or runs out.
    {
        let (marks, version) = editor.terrain.refusal_marks();
        let marks = marks.to_vec();
        let queue = state.context.queue.clone();
        if let (Some(viewport), Some(map)) = (state.viewport.as_mut(), editor.terrain.map.as_ref())
        {
            if viewport.refusal_seen != version {
                let drawn = crate::terrain::refusal_overlay::sync(
                    &mut viewport.scene,
                    &viewport.renderer,
                    &queue,
                    map.heights(),
                    map.side(),
                    &marks,
                );
                if drawn {
                    viewport.refusal_seen = version;
                }
            }
        }
    }
    // The ground under a stroke: the vertices of the changed cells, re-uploaded in their rows.
    let queue = state.context.queue.clone();
    let size = viewport_scissor(editor, state).map(|(_, _, w, h)| (w, h));
    if let Some(viewport) = state.viewport.as_mut() {
        if !wanted.ground_cells.is_empty() {
            patch_ground(viewport, &queue, editor, &wanted.ground_cells);
        }
        if let Some((w, h)) = size {
            viewport.renderer.set_camera(viewport_camera(editor, w, h));
        }
        // e-place's placed nodes follow the records every frame: a moved unit or a turned
        // building is a transform, not a rebuild; the selection's outline follows the selection.
        if let Some(map) = editor.terrain.map.as_ref() {
            let heights = map.heights();
            let synced = crate::place::scene::sync(
                &mut viewport.scene,
                &mut viewport.renderer,
                &mut editor.place,
                map,
                heights,
                map.side(),
            );
            if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() && synced.moved > 0 {
                eprintln!(
                    "editor: placement sync moved {} node{}",
                    synced.moved,
                    crate::ui::widgets::plural_suffix(synced.moved)
                );
            }
            // The height brush's footprint under the pointer (a live vertex write, no rebuild).
            // The placement tool owns the pointer while a type is held or a record is selected:
            // then the footprint is not the tool in hand and stays hidden.
            let preview = if crate::ui::map_tab::place_takes_pointer(
                &editor.place,
                !editor.terrain.tool_released,
            ) {
                None
            } else {
                editor.terrain.brush_preview()
            };
            let touched = crate::terrain::brush_overlay::sync(
                &mut viewport.scene,
                &mut viewport.renderer,
                &queue,
                heights,
                map.side(),
                preview.map(|(cell, _)| cell),
                preview.map_or(0.0, |(_, radius)| radius),
            );
            if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                eprintln!("editor: brush preview {preview:?} -> changed {touched}");
            }
        }
    }
    Ok(())
}

/// Replace the built scene's water surface with the map's water as it now stands, on the
/// renderer, without building the scene again (r70: a rebuild is 1.4-2.4 s on Greyfell). Returns
/// `false` when the scene needs a rebuild instead: a lake appeared where the scene has no water
/// node, the last lake went, or the renderer cannot replace the mesh.
fn replace_water(state: &mut State, editor: &mut Editor) -> bool {
    let started = std::time::Instant::now();
    let Some(map) = editor.terrain.map.as_ref() else {
        return true;
    };
    let Some(viewport) = state.viewport.as_mut() else {
        return true;
    };
    let first = editor
        .terrain
        .scene_report
        .as_ref()
        .and_then(|report| report.water_first_material);
    let node = crate::terrain::scene::water_mesh_index(&viewport.scene);
    let (Some(first), Some(index)) = (first, node) else {
        // No water node: nothing to replace unless a lake now floods, which needs the build.
        return crate::terrain::scene::water_surface(map.document(), map.side(), map.heights(), 0)
            .is_none();
    };
    let Some(mesh) =
        crate::terrain::scene::water_surface(map.document(), map.side(), map.heights(), first)
    else {
        return false;
    };
    let Some(slot) = viewport.scene.meshes.get_mut(index) else {
        return false;
    };
    *slot = mesh.into();
    let done = viewport.renderer.replace_mesh(
        &state.context.device,
        &state.context.queue,
        &viewport.scene,
        index,
    );
    if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
        eprintln!(
            "editor: water surface replaced in {:.1} ms (replaced: {done})",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    done
}

/// Bring the built scene up to date with the placement records and the starting buildings
/// ([`crate::place::scene::refresh`]): only what a place, delete, duplicate or undo changed is
/// hidden or added, and the renderer uploads only the additions. `OPENFORCE_EDITOR_LOG` prints
/// the time of each step.
fn refresh_placements(state: &mut State, editor: &mut Editor) -> crate::place::scene::Refresh {
    use crate::place::scene::{refresh, Refresh, RefreshInputs};
    let started = std::time::Instant::now();
    // The art the scene build already opened (never opened here: this runs every frame).
    let art = editor.terrain.art.clone();
    let install = editor.terrain.install.clone();
    let mod_dir = editor.project_dir();
    let selected_building = editor.terrain.selected_building;
    let Some(map) = editor.terrain.map.as_ref() else {
        return Refresh::Current;
    };
    let Some(viewport) = state.viewport.as_mut() else {
        return Refresh::Current;
    };
    let inputs = RefreshInputs {
        map,
        heights: map.heights(),
        art: art.as_deref(),
        install: install.as_deref(),
        mod_dir: mod_dir.as_deref(),
        selected_building,
    };
    let outcome = refresh(
        &mut viewport.scene,
        &mut viewport.renderer,
        &state.context,
        &mut editor.place,
        &mut viewport.place_library,
        &inputs,
    );
    if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
        match &outcome {
            Refresh::Current => {}
            Refresh::Updated(r) => eprintln!(
                "editor: placement refresh {:.1} ms (nodes {:.1}, buildings {:.1}, upload {:.1}); \
                 {} record node{}, {} object node{} changed, buildings {}",
                started.elapsed().as_secs_f64() * 1000.0,
                r.nodes_ms,
                r.buildings_ms,
                r.upload_ms,
                r.records,
                crate::ui::widgets::plural_suffix(r.records),
                r.objects,
                crate::ui::widgets::plural_suffix(r.objects),
                r.buildings
            ),
            Refresh::Rebuild => eprintln!("editor: placement refresh: the scene is built again"),
        }
    }
    outcome
}

/// Record how long the ground took after a tile paint, and say so in the log.
///
/// A tile stroke changes the per-cell ground mix (`TerrainSurface::cell_layers`/`cell_weights`,
/// which the renderer holds as two `Rgba8` data textures) and, when a cell leaves or enters the
/// void, the terrain mesh's index list. [`patch_tile_stroke`] writes exactly that, so the number
/// this prints is the *patch* delay; a stroke the built ground cannot show (a ground type the map
/// did not hold at build time) still takes the whole scene rebuild.
///
/// Measured on the corpus before the patch (`000_Greyfell`, 512×512, 63 grounds, this machine): a
/// stroke of 90 cells was on screen 6.3–8.8 s after the stroke over three runs (the rebuild alone
/// 6.0–8.3 s; the map's first build is 7–21 s). The patch writes about 0.4 ms of texels and one
/// index list for a void change.
fn record_build_time(editor: &mut Editor, build_ms: f64) {
    let logged = std::env::var_os("OPENFORCE_EDITOR_LOG").is_some();
    match editor.map_tab.paint_started.take() {
        Some(started) => {
            let total = started.elapsed().as_secs_f64() * 1000.0;
            editor.map_tab.paint_ms = Some(total);
            if logged {
                eprintln!(
                    "editor: ground: {} tile cell{}{} changed; visible {total:.0} ms after the \
                     stroke (writing the ground took {build_ms:.1} ms)",
                    editor.map_tab.paint_cells,
                    crate::ui::widgets::plural_suffix(editor.map_tab.paint_cells),
                    if editor.map_tab.quads_changed {
                        " (a quad appeared or vanished)"
                    } else {
                        ""
                    }
                );
            }
        }
        None => {
            if logged {
                eprintln!(
                    "editor: scene built in {build_ms:.0} ms (build {} of this map)",
                    editor.map_tab.life.builds()
                );
            }
        }
    }
}

/// What the frame did with a tile stroke: written into the built ground, already current, or the
/// scene must be built again (a ground the built layers have no picture for).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TilePatch {
    /// The stroke's cells are on the GPU now (the ground shows it in this frame).
    Wrote,
    /// Nothing to write: the built ground already shows the layer, so a pending rebuild can be
    /// dropped (the editor asks for one when a stroke ends, after the cells were written).
    Settled,
    /// The built ground cannot show this layer: the scene is built again.
    Rebuild,
}

/// Register the grounds the tiles in `missing` need and the built layers lack: the renderer grows
/// its ground arrays (`GpuRenderer::grow_ground_layers`, existing layers kept) and the watch's
/// table is read again from the book. `false` when the renderer cannot take them (the scene is
/// built again then). Tiles the table does not define are left for the patch to refuse.
fn register_missing_grounds(
    context: &sf_render::GpuContext,
    viewport: &mut Viewport,
    art: &sf_render::Art,
    missing: &[u8],
) -> bool {
    let Some(book) = viewport.book.as_mut() else {
        return false;
    };
    let wanted: Vec<u8> = missing
        .iter()
        .copied()
        .filter(|t| book.needs_layers(*t))
        .collect();
    if wanted.is_empty() {
        return true;
    }
    let started = std::time::Instant::now();
    let before = book.layers();
    let growths = book.register_tiles(art, &wanted);
    for growth in &growths {
        let step = sf_render::GroundGrowth {
            insert_at: growth.insert_at,
            d_variant: growth.d_variant,
            base: &growth.base,
            detail: &growth.detail,
        };
        if let Err(e) = viewport
            .renderer
            .grow_ground_layers(&context.device, &context.queue, &step)
        {
            eprintln!("editor: the ground cannot take a new layer ({e}); the scene is built again");
            return false;
        }
    }
    viewport.ground.set_tile_texels(&book.tile_texels());
    if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
        eprintln!(
            "editor: registered {} ground layer{} on first use ({} -> {} layers) in {:.1} ms",
            book.layers() - before,
            crate::ui::widgets::plural_suffix(book.layers() - before),
            before,
            book.layers(),
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    true
}

/// Write a tile stroke into the built ground's cell textures (and, when a cell left or entered
/// the void, its index list) instead of building the scene again: only the cells the stroke
/// touched are written, and the built surface already knows the texels of every tile id the map
/// held ([`crate::ui::tile_watch::GroundWatch`]).
fn patch_tile_stroke(state: &mut State, editor: &mut Editor, built_rest: u64) -> TilePatch {
    let started = std::time::Instant::now();
    let written = {
        let Some(map) = editor.terrain.map.as_ref() else {
            return TilePatch::Rebuild;
        };
        let (side, cells) = (map.side(), map.tiles().tiles());
        let Some(viewport) = state.viewport.as_mut() else {
            return TilePatch::Rebuild;
        };
        if viewport.built_rest != built_rest {
            return TilePatch::Rebuild;
        }
        // A ground the stroke paints for the first time gets its layer now (milliseconds)
        // instead of a scene rebuild (6-9 s).
        let missing = viewport.ground.missing_tiles(cells);
        if !missing.is_empty() {
            let Some(art) = editor.terrain.art.clone() else {
                return TilePatch::Rebuild;
            };
            if !register_missing_grounds(&state.context, viewport, &art, &missing) {
                return TilePatch::Rebuild;
            }
        }
        let patch = viewport.ground.patch(side, cells);
        let (paints, quads) = match patch {
            crate::ui::tile_watch::GroundPatch::Cells { paints, quads } => (paints, quads),
            crate::ui::tile_watch::GroundPatch::Unchanged => return TilePatch::Settled,
            crate::ui::tile_watch::GroundPatch::Rebuild => return TilePatch::Rebuild,
        };
        let written = viewport
            .renderer
            .update_terrain_cells(&state.context.queue, &paints);
        if quads {
            // A cell left or entered the void: the ground's triangle list is re-made from the
            // tile layer (`grid_quad_indices`, the mesh builder's own rule) and re-chunked for
            // the culled draw, a few milliseconds against the rebuild's seconds.
            let Some(index) = crate::terrain::scene::terrain_mesh_index(&viewport.scene) else {
                return TilePatch::Rebuild;
            };
            let across = usize::from(side);
            if let Some(mesh) = viewport
                .scene
                .meshes
                .get_mut(index)
                .map(std::sync::Arc::make_mut)
            {
                mesh.indices = sf_render::grid_quad_indices(side, side, |x, y| {
                    cells.get(y * across + x).copied().unwrap_or(0) != 0
                });
                let count = mesh.indices.len();
                for sub in &mut mesh.submeshes {
                    sub.index_count = count;
                }
            }
            if let Some(mesh) = viewport.scene.meshes.get(index) {
                viewport.renderer.update_terrain_indices(
                    &state.context.device,
                    &state.context.queue,
                    mesh,
                );
            }
        }
        (written, quads)
    };
    let (written, quads) = written;
    if written == 0 && !quads {
        return TilePatch::Settled;
    }
    record_build_time(editor, started.elapsed().as_secs_f64() * 1000.0);
    TilePatch::Wrote
}

/// The camera the viewport draws with: the editor's orbit camera, with the vertical field of
/// view widened so the horizontal field is the one the picking's rays use (the viewport is
/// narrower than the window, and the projection takes the picture's own aspect).
fn viewport_camera(editor: &Editor, width: u32, height: u32) -> sf_render::Camera {
    let aspect = (width as f32 / height.max(1) as f32).max(0.1);
    let mut camera = editor.terrain.camera.camera();
    let fov_y = 2.0 * ((aspect * (camera.fov_y_radians() * 0.5).tan()).atan());
    camera.fov_y_degrees = fov_y.to_degrees().clamp(1.0, 170.0);
    camera
}

/// Re-upload the ground's vertices over the cells a stroke changed (the live view's
/// `patch_terrain` rule: the span of rows the cells touch, one upload).
fn patch_ground(
    viewport: &mut Viewport,
    queue: &wgpu::Queue,
    editor: &Editor,
    cells: &[(u16, u16)],
) {
    let Some(map) = editor.terrain.map.as_ref() else {
        return;
    };
    let side = usize::from(map.side());
    let Some(mesh_index) = crate::terrain::scene::terrain_mesh_index(&viewport.scene) else {
        return;
    };
    let terrain = viewport.scene.meshes.get_mut(mesh_index);
    let Some(mesh) = terrain.map(std::sync::Arc::make_mut) else {
        return;
    };
    let (mut lo, mut hi) = ((u16::MAX, u16::MAX), (0u16, 0u16));
    for &(x, y) in cells {
        if x >= map.side() || y >= map.side() {
            continue;
        }
        lo = (lo.0.min(x), lo.1.min(y));
        hi = (hi.0.max(x), hi.1.max(y));
    }
    if lo.0 == u16::MAX {
        return;
    }
    for y in lo.1..=hi.1 {
        for x in lo.0..=hi.0 {
            let at = usize::from(y) * side + usize::from(x);
            let raw = map.height(x, y).unwrap_or(0);
            if let Some(vertex) = mesh.vertices.get_mut(at) {
                vertex.position[1] = crate::terrain::scene::drawn_height(raw);
            }
        }
    }
    // The normals of the changed cells' neighbours depend on the moved heights too: recompute
    // the rows the stroke touched (one cell either side).
    let row_lo = lo.1.saturating_sub(1);
    let row_hi = (hi.1 + 1).min(map.side().saturating_sub(1));
    for y in row_lo..=row_hi {
        for x in lo.0.saturating_sub(1)..=(hi.0 + 1).min(map.side().saturating_sub(1)) {
            let at = usize::from(y) * side + usize::from(x);
            let sample = |sx: i32, sy: i32| -> f32 {
                let sx = sx.clamp(0, i32::from(map.side()) - 1) as u16;
                let sy = sy.clamp(0, i32::from(map.side()) - 1) as u16;
                crate::terrain::scene::drawn_height(map.height(sx, sy).unwrap_or(0))
            };
            let (xi, yi) = (i32::from(x), i32::from(y));
            let dx = sample(xi + 1, yi) - sample(xi - 1, yi);
            let dy = sample(xi, yi + 1) - sample(xi, yi - 1);
            let n = sf_render::math::Vec3::new(-dx, 2.0 * sf_render::std_camera::CELL_SIZE, -dy)
                .normalize_or(sf_render::math::Vec3::Y);
            if let Some(vertex) = mesh.vertices.get_mut(at) {
                vertex.normal = n.to_array();
            }
        }
    }
    let first = usize::from(row_lo) * side;
    let last = (usize::from(row_hi) + 1) * side;
    if let Some(vertices) = mesh.vertices.get(first..last) {
        viewport
            .renderer
            .update_mesh_vertices_at(queue, mesh_index, first, vertices);
    }
}

fn build_state(event_loop: &ActiveEventLoop, options: &Options) -> R<State> {
    let width = options.width.unwrap_or(DEFAULT_WIDTH);
    let height = options.height.unwrap_or(DEFAULT_HEIGHT);
    let attributes = Window::default_attributes()
        .with_title("OpenForce Editor")
        .with_inner_size(LogicalSize::new(f64::from(width), f64::from(height)))
        .with_min_inner_size(LogicalSize::new(960.0, 600.0));
    // A bounded capture wants exactly the size it asked for, whatever the display's scale and
    // the start-up info of the process: no decorations, and the size in device pixels. A
    // scenario run (`--capture-dir`) is one too, so its references do not depend on the DPI.
    let capturing = options.capture.is_some() || options.capture_dir.is_some();
    let attributes = if capturing {
        attributes
            .with_inner_size(winit::dpi::PhysicalSize::new(width, height))
            .with_decorations(false)
    } else {
        attributes
    };
    let window = Arc::new(
        event_loop
            .create_window(attributes)
            .map_err(|e| err(ErrorKind::Io, format!("create window: {e}")))?,
    );
    if capturing {
        window.set_maximized(false);
        let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(width, height));
    }
    let size = window.inner_size();
    let Some(context) = GpuContext::create()? else {
        return Err(err(
            ErrorKind::Unsupported,
            "no wgpu adapter is available on this machine",
        ));
    };
    let surface = context
        .instance
        .create_surface(window.clone())
        .map_err(|e| err(ErrorKind::Io, format!("create surface: {e}")))?;
    let capabilities = surface.get_capabilities(&context.adapter);
    let format = capabilities
        .formats
        .first()
        .copied()
        .unwrap_or(wgpu::TextureFormat::Bgra8UnormSrgb);
    let max = context.device.limits().max_texture_dimension_2d.max(1);
    let (width, height) = (size.width.clamp(1, max), size.height.clamp(1, max));
    let can_capture = capabilities.usages.contains(wgpu::TextureUsages::COPY_SRC);
    let config = wgpu::SurfaceConfiguration {
        usage: if can_capture {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        },
        format,
        color_space: wgpu::SurfaceColorSpace::Srgb,
        width,
        height,
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: capabilities
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto),
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&context.device, &config);
    let egui = editor_context()?;
    let egui_winit = EguiWinit::new(
        egui.clone(),
        egui::ViewportId::ROOT,
        &window,
        Some(window.scale_factor() as f32),
        None,
        Some(max as usize),
    );
    if options.capture.is_some() {
        // A capture asks for physical pixels; one egui point per pixel keeps the layout the same
        // on every display (at the desktop's 150% a 1280x720 capture was laid out as 853x480
        // points, and the terrain viewport came out a narrow strip).
        // (the zoom factor, because the display's own scale is re-applied on every frame).
        egui.set_zoom_factor(1.0 / (window.scale_factor() as f32).max(0.1));
    }
    let renderer = EguiRenderer::new(
        &context.device,
        format,
        egui_wgpu::RendererOptions::default(),
    );
    Ok(State {
        wake_at: None,
        window,
        surface,
        context,
        config,
        egui,
        egui_winit,
        renderer,
        can_capture,
        viewport: None,
        built_library: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A delayed repaint wakes the window; an immediate and an endless one do not.
    #[test]
    fn a_delayed_repaint_has_a_wake_time() {
        use std::time::{Duration, Instant};
        let due = super::wake_time(Duration::from_millis(100)).expect("a wake time");
        assert!(due > Instant::now() && due <= Instant::now() + Duration::from_millis(100));
        assert_eq!(super::wake_time(Duration::ZERO), None);
        assert_eq!(super::wake_time(Duration::MAX), None);
    }

    #[test]
    fn the_editor_context_has_fonts_that_draw_text() {
        // The regression this guards: egui without `default_fonts` has empty families and draws
        // a box per character. `editor_context` refuses that, so it must succeed here.
        let ctx = editor_context().expect("the editor's fonts draw its own text");
        drop(ctx);
    }

    #[test]
    fn a_failed_save_names_the_maps_reason() {
        // B7: the map's own words survive the Save's summary line.
        let line = save_failure_line(&[map_failure("the map file is locked")]);
        assert_eq!(line, "save: map: the map file is locked");
        let two = save_failure_line(&[map_failure("locked"), "tables: no room".to_string()]);
        assert_eq!(two, "save: map: locked; tables: no room");
    }

    #[test]
    fn a_wait_never_ends_a_scripted_run_before_its_later_steps() {
        // EDT-05: `wait:` lasts a varying number of frames; `--frames` was counted from the start,
        // so a capture run ended mid-script. Every frame budget here is small against the frames a
        // wait burns: the run must still not be over while its script has steps left.
        let mut options = Options {
            frames: Some(3),
            capture: Some(PathBuf::from("out.png")),
            ..Options::default()
        };
        options.script.push(Step::Wait(5.0));
        options.script.push(Step::Tab("Spells".to_string()));
        options.script.push(Step::Capture("spells".to_string()));
        for frames in 0..600 {
            assert!(
                !run_over_at(&options, frames, 0, false),
                "frame {frames}: the script still has steps"
            );
            assert!(
                !final_capture_due(&options, frames, 0, false),
                "frame {frames}: no capture before the script is done"
            );
        }
        // Once the script is done, the settle frames (`--frames`, default 3) are drawn and the
        // capture falls on the last of them.
        assert!(!run_over_at(&options, 600, 0, true));
        assert!(!run_over_at(&options, 601, 1, true));
        assert!(run_over_at(&options, 602, 3, true));
        assert!(!final_capture_due(&options, 601, 1, true));
        assert!(final_capture_due(&options, 602, 2, true));

        // Without a script the frame budget is the whole run, as before.
        let plain = Options {
            frames: Some(3),
            ..Options::default()
        };
        assert!(!run_over_at(&plain, 2, 0, false));
        assert!(run_over_at(&plain, 3, 0, false));
        assert!(!final_capture_due(&plain, 1, 0, false));

        // A script with neither `--frames` nor a capture ends with its script, never later.
        let mut bare = Options::default();
        bare.script.push(Step::Confirm);
        assert!(!run_over_at(&bare, 100, 0, false));
        assert!(run_over_at(&bare, 100, 0, true));
    }

    #[test]
    fn the_scripted_steps_parse() {
        assert_eq!(
            Step::parse("save:out/demo.sfedit"),
            Ok(Step::SaveDialog("out/demo.sfedit".to_string()))
        );
        // The scenario runner's own steps: a named capture and a state probe.
        assert_eq!(
            Step::parse("capture:spells_view"),
            Ok(Step::Capture("spells_view".to_string()))
        );
        assert!(Step::parse("capture:").is_err());
        assert_eq!(
            Step::parse("probe:quests.count"),
            Ok(Step::Probe("quests.count".to_string()))
        );
        assert!(Step::parse("probe:").is_err());
        assert_eq!(Step::parse("confirm"), Ok(Step::Confirm));
        assert_eq!(Step::parse("play"), Ok(Step::Play));
        assert_eq!(
            Step::parse("playmenu"),
            Ok(Step::PlayMenu),
            "the split button's map menu is a scripted step (round 25)"
        );
        assert_eq!(
            Step::parse("section:Terrain"),
            Ok(Step::Tab("Terrain".to_string()))
        );
        assert_eq!(Step::parse("tab:Data"), Ok(Step::Tab("Data".to_string())));
        assert!(Step::parse("tab:").is_err());
        assert_eq!(
            Step::parse("data:kind=buildings"),
            Ok(Step::Data("kind=buildings".to_string()))
        );
        assert!(Step::parse("data:").is_err());
        assert_eq!(
            Step::parse("faction:tab=roster"),
            Ok(Step::Faction("tab=roster".to_string()))
        );
        assert_eq!(
            Step::parse("faction:new=1:Ashen Kin"),
            Ok(Step::Faction("new=1:Ashen Kin".to_string()))
        );
        assert!(Step::parse("faction:").is_err());
        assert_eq!(
            Step::parse("catalog:search=orc"),
            Ok(Step::Catalog("search=orc".to_string()))
        );
        assert!(Step::parse("catalog:").is_err());
        assert_eq!(
            Step::parse("place:pick:units:1355"),
            Ok(Step::Place("pick:units:1355".to_string()))
        );
        assert_eq!(
            Step::parse("place:select:365,309"),
            Ok(Step::Place("select:365,309".to_string()))
        );
        assert!(Step::parse("place:").is_err());
        assert_eq!(
            locate("Terrain"),
            Some(Route::tab(Tab::Map)),
            "an old section name reaches its tab"
        );
        assert_eq!(
            locate("Factions"),
            Some(Route::tab(Tab::Factions)),
            "the factions rail item opens the faction editor"
        );
        assert_eq!(
            Step::parse("terrain:overlay=passability"),
            Ok(Step::Terrain("overlay=passability".to_string()))
        );
        assert!(Step::parse("terrain:").is_err());
        // UX-15's tool strip step: the same call the strip's click makes.
        assert_eq!(
            Step::parse("strip:startpoints"),
            Ok(Step::Strip("startpoints".to_string()))
        );
        assert!(Step::parse("strip:").is_err());
        // UX-03's own steps.
        assert_eq!(Step::parse("start"), Ok(Step::StartPage));
        assert_eq!(
            Step::parse("settings"),
            Ok(Step::Settings {
                snapshots: false,
                keys: false,
                page: None,
                search: None
            })
        );
        assert_eq!(
            Step::parse("snapshots"),
            Ok(Step::Settings {
                snapshots: true,
                keys: false,
                page: None,
                search: None
            })
        );
        assert_eq!(
            Step::parse("settings:keys"),
            Ok(Step::Settings {
                snapshots: false,
                keys: true,
                page: None,
                search: None
            })
        );
        assert_eq!(
            Step::parse("settings:page=autosave,search=language"),
            Ok(Step::Settings {
                snapshots: false,
                keys: false,
                page: Some("autosave".to_string()),
                search: Some("language".to_string())
            })
        );
        assert!(Step::parse("settings:nonsense").is_err());
        assert_eq!(Step::parse("autosave"), Ok(Step::Autosave));
        assert_eq!(Step::parse("newproject"), Ok(Step::NewProject(None)));
        // Open map… shows the picker; `map:` shows it and presses OK.
        assert_eq!(Step::parse("openmap"), Ok(Step::OpenMapDialog(None)));
        assert_eq!(
            Step::parse("openmap:D:\\maps\\a.map"),
            Ok(Step::OpenMapDialog(Some("D:\\maps\\a.map".to_string())))
        );
        // The one Save and the save-first question (UX-07).
        assert_eq!(Step::parse("saveproject"), Ok(Step::SaveProject));
        assert_eq!(
            Step::parse("guard:save"),
            Ok(Step::Guard(crate::app::GuardAnswer::Save))
        );
        assert_eq!(
            Step::parse("guard:discard"),
            Ok(Step::Guard(crate::app::GuardAnswer::Discard))
        );
        assert_eq!(
            Step::parse("guard:cancel"),
            Ok(Step::Guard(crate::app::GuardAnswer::Cancel))
        );
        assert!(Step::parse("guard:maybe").is_err());
        assert_eq!(Step::parse("close"), Ok(Step::Close));
        assert_eq!(Step::parse("quit"), Ok(Step::Quit));
        assert_eq!(Step::parse("windowclose"), Ok(Step::WindowClose));
        assert_eq!(
            Step::parse("newproject:Demo,C:\\mods\\demo,quest"),
            Ok(Step::NewProject(Some(
                "Demo,C:\\mods\\demo,quest".to_string()
            )))
        );
        assert_eq!(
            Step::parse("restore:20231114-221320"),
            Ok(Step::Restore("20231114-221320".to_string()))
        );
        assert!(Step::parse("restore:").is_err());
        assert_eq!(Step::parse("row:1042"), Ok(Step::Row(1042)));
        assert!(Step::parse("row:abc").is_err());
        assert_eq!(Step::parse("npc:3260"), Ok(Step::Npc(3260)));
        assert!(Step::parse("npc:x").is_err());
        assert!(Step::parse("npc:").is_err());
        assert_eq!(
            Step::parse("savegame:target/a.sav"),
            Ok(Step::Savegame("target/a.sav".to_string()))
        );
        assert_eq!(
            Step::parse("check:target/mod"),
            Ok(Step::Check("target/mod".to_string()))
        );
        assert!(Step::parse("check:").is_err());
        assert_eq!(
            Step::parse("dock:output"),
            Ok(Step::Dock("output".to_string()))
        );
        assert!(Step::parse("dock:").is_err());
        // The UX-05 steps: the palette, Go to anything, the key overlay and a key press.
        assert_eq!(
            Step::parse("palette:type=save"),
            Ok(Step::Palette("type=save".to_string()))
        );
        assert_eq!(
            Step::parse("goto:pick=0"),
            Ok(Step::Goto("pick=0".to_string()))
        );
        assert_eq!(
            Step::parse("keys:rebind=project.save,F6"),
            Ok(Step::Keys("rebind=project.save,F6".to_string()))
        );
        assert_eq!(Step::parse("press:F6"), Ok(Step::Press("F6".to_string())));
        assert_eq!(
            Step::parse("pointer:672,174"),
            Ok(Step::Pointer("672,174".to_string()))
        );
        assert_eq!(
            Step::parse("pointer:none"),
            Ok(Step::Pointer("none".to_string()))
        );
        assert_eq!(
            Step::parse("press:Ctrl+Shift+P"),
            Ok(Step::Press("Ctrl+Shift+P".to_string()))
        );
        for empty in ["palette:", "goto:", "keys:", "press:"] {
            assert!(Step::parse(empty).is_err(), "{empty} needs a value");
        }
        assert_eq!(
            Step::parse("history:jump=2"),
            Ok(Step::History("jump=2".to_string()))
        );
        assert!(Step::parse("history:").is_err());
        assert_eq!(
            Step::parse("export:target/mod, target/out"),
            Ok(Step::Export(
                "target/mod".to_string(),
                "target/out".to_string()
            ))
        );
        assert!(Step::parse("export:target/mod").is_err());
        assert!(Step::parse("export:,target/out").is_err());
        assert_eq!(
            Step::parse("install:target/out/demo.ofpak, target/mods"),
            Ok(Step::Install(
                "target/out/demo.ofpak".to_string(),
                "target/mods".to_string()
            ))
        );
        assert!(Step::parse("install:target/out/demo.ofpak").is_err());
        assert!(Step::parse("install:,target/mods").is_err());
        assert_eq!(Step::parse("savequest:13,4"), Ok(Step::Savequest(13, 4)));
        assert!(Step::parse("savequest:13").is_err());
        assert_eq!(Step::parse("linkunit"), Ok(Step::LinkUnit));
        assert_eq!(
            Step::parse("import:mesh=item,22"),
            Ok(Step::Import("mesh=item,22".to_string()))
        );
        assert_eq!(
            Step::parse("spells:line=18"),
            Ok(Step::Spells("line=18".to_string()))
        );
        assert!(Step::parse("spells:").is_err());
        assert_eq!(
            Step::parse("cutscene:p63/n0_CutsceneTheBeginning.lua"),
            Ok(Step::Cutscene(
                63,
                "n0_CutsceneTheBeginning.lua".to_string()
            ))
        );
        assert_eq!(
            Step::parse("cutscene:63/a.lua"),
            Ok(Step::Cutscene(63, "a.lua".to_string()))
        );
        assert!(Step::parse("cutscene:p63/").is_err());
        assert!(Step::parse("cutscene:x/a.lua").is_err());
        assert_eq!(
            Step::parse("script:a.lua"),
            Ok(Step::Script("a.lua".to_string()))
        );
        assert_eq!(
            Step::parse("database:D:/game"),
            Ok(Step::Database("D:/game".to_string()))
        );
        assert_eq!(
            Step::parse("campaign:D:/game"),
            Ok(Step::Campaign("D:/game".to_string()))
        );
        assert!(Step::parse("campaign:").is_err());
        assert_eq!(
            Step::parse("portrait:target/p.png"),
            Ok(Step::Portrait("target/p.png".to_string()))
        );
        assert!(Step::parse("portrait:").is_err());
        assert!(Step::parse("save:").is_err());
        assert!(Step::parse("explode").is_err());
    }

    #[test]
    fn a_capture_without_frames_gets_a_default_frame_count() {
        let args: Vec<String> = ["--capture", "out.png"].map(String::from).to_vec();
        let options = Options::parse(&args).expect("parses");
        assert_eq!(options.frames, Some(DEFAULT_CAPTURE_FRAMES));
        let args: Vec<String> = ["--capture", "out.png", "--frames", "7"]
            .map(String::from)
            .to_vec();
        assert_eq!(Options::parse(&args).expect("parses").frames, Some(7));
        assert_eq!(Options::parse(&[]).expect("parses").frames, None);
    }

    #[test]
    fn a_context_without_fonts_is_refused() {
        // The regression this guards is an egui built without `default_fonts`: its families are
        // empty and every character is a box. A context with no font at all is the same state.
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::empty());
        assert!(check_fonts(&ctx).is_err());
    }

    /// The Undead example's project opens through the same save-first question every other open
    /// goes through (GAMEDATA-UNDEAD round 28 review): when the build's job has ended over a
    /// project with unsaved changes, the open it acts asks first, and a Cancel answers it
    /// without opening anything.
    #[test]
    fn the_examples_open_asks_the_save_first_question() {
        let mut app = App::new(Options::default());
        let dir = std::env::temp_dir().join(format!("undead184-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the build folder");
        let path = dir.join(crate::faction::undead_example::PROJECT_FILE);
        // Unsaved work waits, so the open may not go on without the question (UX-07).
        app.editor.dirty = true;
        // The build's job has ended: the follow-up acts the open, the shell carries it.
        app.editor.undead_job = Some(crate::background::Job::start(
            "Building the Undead example",
            {
                let built = dir.clone();
                move |_| Ok(built)
            },
        ));
        for _ in 0..2000 {
            app.editor.follow_undead_example();
            if app.editor.undead_job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let action = app.editor.take_actions().pop();
        assert_eq!(
            action,
            Some(Action::OpenPath(path.clone())),
            "the ended build acts the open"
        );
        let keep = app.handle_action(action.expect("the open action"));
        assert!(!keep, "the question keeps the editor up");
        let guard = app.editor.guard().expect("the save-first question is up");
        assert_eq!(guard.then, crate::app::Guarded::OpenPath(path.clone()));
        assert!(
            app.editor.path.is_none(),
            "nothing opened before the answer"
        );
        // Cancel answers it without opening anything.
        app.handle_action(Action::Guard(crate::app::GuardAnswer::Cancel));
        assert!(app.editor.guard().is_none(), "the question is answered");
        assert!(app.editor.path.is_none(), "Cancel opened nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A tiny v3 map (the shape terrain::map's own tests write): a raw tile layer and four
    /// raw height rows, enough for the editor to open and edit.
    fn tiny_map_bytes() -> Vec<u8> {
        let side: u16 = 4;
        let mut tile_payload = Vec::new();
        tile_payload.extend_from_slice(&side.to_le_bytes());
        tile_payload.push(0);
        for i in 0..(side as usize * side as usize) {
            tile_payload.push((i % 3) as u8);
        }
        let mut chunks: Vec<(u32, u16, u16, Vec<u8>)> = vec![(0x2, 0, 6, tile_payload)];
        for row in 0..side {
            let mut p = Vec::new();
            for x in 0..side {
                p.extend_from_slice(&(100 + x).to_le_bytes());
            }
            chunks.push(((u32::from(row) << 16) | 6, 0, 1, p));
        }
        let mut out = Vec::new();
        out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for (id, flags, version, payload) in chunks {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&payload);
        }
        out
    }

    /// EDITOR-MAP-LOSS: opening another map while the open one has unsaved edits asks the
    /// save-first question about the map's own edits, in the one place every road goes
    /// through; another page's edit alone asks nothing, and Save, Discard and Cancel all
    /// work.
    #[test]
    fn opening_another_map_asks_about_the_open_maps_own_edits() {
        let mut app = App::new(Options::default());
        // No install: the open reads no catalogue and no art, so the test is hermetic.
        app.editor.terrain.install = None;
        let dir = std::env::temp_dir().join(format!("editor-map-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the map folder");
        let first = dir.join("first.map");
        let second = dir.join("second.map");
        std::fs::write(&first, tiny_map_bytes()).expect("write the first map");
        std::fs::write(&second, tiny_map_bytes()).expect("write the second map");

        // Another page's edit alone asks nothing: opening a map does not clear it.
        app.editor.dirty = true;
        app.handle_action(Action::OpenMapPath(first.clone()));
        assert!(
            app.editor.guard().is_none(),
            "no map is open, so there is nothing to ask"
        );
        assert_eq!(app.editor.open_map_path().as_deref(), Some(first.as_path()));

        // An unsaved height edit on the open map.
        app.editor
            .terrain
            .map
            .as_mut()
            .expect("the map is open")
            .set_height(1, 1, 999);
        assert!(app.editor.terrain.is_dirty(), "the edit waits for Save");

        // Opening another map asks first and replaces nothing before the answer.
        let keep = app.handle_action(Action::OpenMapPath(second.clone()));
        assert!(!keep, "the question keeps the editor up");
        let guard = app.editor.guard().expect("the save-first question is up");
        assert_eq!(guard.then, crate::app::Guarded::OpenMap(second.clone()));
        assert_eq!(
            app.editor.open_map_path().as_deref(),
            Some(first.as_path()),
            "the old map is still open before the answer"
        );
        assert!(app.editor.terrain.is_dirty(), "its edits are still there");

        // Cancel keeps the old map and its edits.
        app.handle_action(Action::Guard(crate::app::GuardAnswer::Cancel));
        assert!(
            app.editor.guard().is_none(),
            "Cancel takes the question away"
        );
        assert_eq!(app.editor.open_map_path().as_deref(), Some(first.as_path()));
        assert!(
            app.editor.terrain.is_dirty(),
            "Cancel leaves the work alone"
        );

        // Opening the map that is already open asks too.
        app.handle_action(Action::OpenMapPath(first.clone()));
        assert_eq!(
            app.editor.guard().map(|guard| guard.then.clone()),
            Some(crate::app::Guarded::OpenMap(first.clone())),
            "the same map with edits asks as well"
        );
        app.handle_action(Action::Guard(crate::app::GuardAnswer::Cancel));

        // A failed Save keeps the question up and the old map open with its edits: a project
        // path that is a folder cannot be written.
        app.handle_action(Action::OpenMapPath(second.clone()));
        assert!(app.editor.guard().is_some(), "the question is up");
        app.editor.path = Some(dir.clone());
        app.handle_action(Action::Guard(crate::app::GuardAnswer::Save));
        assert!(
            app.editor.guard().is_some(),
            "a failed Save leaves the question up"
        );
        assert_eq!(
            app.editor.open_map_path().as_deref(),
            Some(first.as_path()),
            "a failed Save leaves the old map open"
        );
        assert!(app.editor.terrain.is_dirty(), "its edits stay");

        // Discard opens the other map; the old map's edits go with the replacement, and the
        // other page's edit survives the map question.
        app.handle_action(Action::Guard(crate::app::GuardAnswer::Discard));
        assert!(app.editor.guard().is_none(), "the question is answered");
        assert_eq!(
            app.editor.open_map_path().as_deref(),
            Some(second.as_path()),
            "Discard opened the other map"
        );
        assert!(
            !app.editor.terrain.is_dirty(),
            "the old map's edits went with the replacement"
        );
        assert!(
            app.editor.dirty,
            "the other page's edit survived the map question"
        );

        // Creating a new map asks the same question about the second map's edits.
        app.editor
            .terrain
            .map
            .as_mut()
            .expect("the second map is open")
            .set_height(1, 1, 777);
        assert!(app.editor.terrain.is_dirty());
        let request = crate::terrain::new_map::NewMapRequest {
            path: dir.join("created.map"),
            side: 4,
            tile: 0,
            height: 100,
            climate: 0,
        };
        app.handle_action(Action::CreateMap(Box::new(request)));
        assert_eq!(
            app.editor.guard().map(|guard| guard.then.clone()),
            Some(crate::app::Guarded::CreateMap(Box::new(
                crate::terrain::new_map::NewMapRequest {
                    path: dir.join("created.map"),
                    side: 4,
                    tile: 0,
                    height: 100,
                    climate: 0,
                }
            ))),
            "creating a map asks about the map's edits"
        );
        app.handle_action(Action::Guard(crate::app::GuardAnswer::Cancel));
        assert_eq!(
            app.editor.open_map_path().as_deref(),
            Some(second.as_path())
        );
        assert!(app.editor.terrain.is_dirty());

        // Save writes the map (and the project) and then opens the asked-for map.
        app.editor.path = Some(dir.join("demo.sfedit"));
        app.handle_action(Action::OpenMapPath(first.clone()));
        assert!(app.editor.guard().is_some(), "Save is asked first");
        app.handle_action(Action::Guard(crate::app::GuardAnswer::Save));
        assert!(app.editor.guard().is_none(), "the answered question closes");
        assert_eq!(
            app.editor.open_map_path().as_deref(),
            Some(first.as_path()),
            "Save wrote the old map and opened the asked-for one"
        );
        assert!(
            !app.editor.terrain.is_dirty(),
            "the opened map is clean after the Save"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
