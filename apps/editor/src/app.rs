// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's state and the window's frame: the title bar, the left rail, the dock, the two
//! map bars, the centre and the status line.
//!
//! The app is pure state plus `egui` drawing: it never touches the GPU, the window or the file
//! system except through the [`Action`]s it returns from [`Editor::ui`]. The window shell
//! (`crate::shell`) carries those out, so the frame can be tested without a window.
//!
//! The layout is the owner's design (2026-11-25, `target/editorux12/mockups/shell.html`): a title
//! bar (product, project chip, Undo/Redo, Save, Check mod, Play), the left icon rail with the
//! sections, the workspace with the Map tab's two bars, the bottom dock (Problems, History,
//! Output) and one status line. The old tabs run unchanged inside the frame. Every panel is
//! created here; the editors inside are free functions over their own state (`crate::ui`).

use std::path::{Path, PathBuf};

use crate::catalog::{CatalogState, Kind};
use crate::dbedit::DataState;
use crate::import::view::ImportState;
use crate::project::{PlayTarget, Project};
use crate::script::view::ScriptEditState;
use crate::sections::{Focus, Route, Section, Tab};
use crate::ui::bars::{self, Bars, Side};
use crate::ui::chrome::{self, BarAction, ProblemCounts, Quick, TitleState};
use crate::ui::commands::{self, Command, Do};
use crate::ui::dock::{self, DockModel, DockResponse, DockState, LogLine};
use crate::ui::history::{History, Owner};
use crate::ui::icons::Icon;
use crate::ui::journal::{Journal, MapEdit};
use crate::ui::map_tab::{self, MapTab};
use crate::ui::palette::{self, Palette, Target};
use crate::ui::problems::{Jump, Problems, Source};
use crate::ui::settings::{self, EditorSettings, Snapshot};
use crate::ui::shortcuts::{self, Bindings, Chord, Overlay};
use crate::ui::start::{self, NewProjectState, Template};
use crate::ui::{data_tab, style};

/// The faction command a hold waits to run (`run_pending_faction`): the database's document
/// arrives between frames, and the command runs then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingFaction {
    Duplicate,
    Validate,
}

/// The live Problems feeds' memory between frames: never a finding, only "is this row set stale".
#[derive(Default)]
struct ProblemFeed {
    /// Whether the open map's last lint is in the service.
    map_synced: bool,
    /// When the map's changed lint is due to run again (a stroke is still going).
    map_due: Option<std::time::Instant>,
    /// The table document's revision the faction rows were made from, and when to re-evaluate.
    faction_rev: Option<(u64, u64)>,
    faction_due: Option<std::time::Instant>,
    /// The scan serial the mod scripts' background scan was last started at (EDAUD-32).
    script_scan_serial: u64,
}

/// How long a live feed waits after a change before it checks again, in milliseconds. A brush
/// stroke or a dragged number must not re-check the whole document on every frame.
pub const LIVE_DELAY_MS: u64 = 300;

/// The title bar's height, points (the mockup's 44 px bar).
pub const TITLE_BAR_HEIGHT: f32 = 44.0;
/// The left rail's width, points (the mockup's 76 px rail).
pub const RAIL_WIDTH: f32 = 76.0;
/// The dock's height when it first opens, points (the mockup draws 112 px).
pub const DOCK_HEIGHT: f32 = 112.0;
/// The status line's height, points (26 px in the mockup).
pub const STATUS_BAR_HEIGHT: f32 = 24.0;

/// What the user asked for this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open the New-project dialog (the chip menu, the start page).
    NewProject,
    /// Create the project the New-project dialog checked (the shell writes it).
    CreateProject(Box<start::NewProjectRequest>),
    /// Open a project, or a map: the Load dialog takes either.
    OpenProject,
    /// Save the project and, when a map is open, the map.
    SaveProject,
    SaveProjectAs,
    Quit,
    /// Open a tab (the shell has nothing to load for it; it is here so a scripted run and the
    /// status line agree on what was picked).
    Select(Tab),
    /// A file chosen in the dialog: a project, or a map when it names one.
    OpenPath(PathBuf),
    /// A path chosen in the save dialog.
    SavePath(PathBuf),
    /// File → Open map… (the map dialog on its own).
    OpenMap,
    /// A `.map` chosen in the map dialog.
    OpenMapPath(PathBuf),
    /// The New map dialog's Create: write this map and open it.
    CreateMap(Box<crate::terrain::new_map::NewMapRequest>),
    /// The title bar's Play: save the map and launch the game on it.
    Play,
    /// The faction editor's "Try on a skirmish map": write the free-game copy and (when asked)
    /// start the game on it (the shell owns the file write and the process, EDT-04).
    TryFaction(crate::faction::try_map::TryRequest),
    /// "Open the Undead example" (the start page and the Factions page, GAMEDATA-UNDEAD item 3):
    /// ask for the empty folder to build the example into.
    UndeadExample,
    /// The folder the Undead-example dialog chose: build the example there (on a job, EDAUD-46)
    /// and open the project it writes.
    UndeadExampleFolder(PathBuf),
    /// The title bar's Check mod: check the saved project and fill the Problems dock.
    CheckMod,
    /// Carry out a Problems row's Fix (the shell owns every file write).
    ApplyFix(crate::ui::problems::Fix),
    /// The monument repair's confirmation answered (FACTION-01-6): the maps, the mod's
    /// `sql_object.lua` and the data are written together, as one operation.
    MonumentRepairConfirm {
        race: u8,
    },
    /// The import panel is open (the shell may pre-point it at the project folder).
    ImportOpened,
    /// Close the open project and show the start page (refused while it has unsaved edits).
    CloseProject,
    /// The game folder the Settings tab chose.
    SetGameFolder(PathBuf),
    /// Write an autosave snapshot now (the timer or the Settings button).
    Autosave,
    /// Restore this snapshot (a folder inside the mod's `.autosave`).
    RestoreSnapshot(PathBuf),
    /// The answer to the save-first question (`Editor::guard`): what was asked is remembered.
    Guard(GuardAnswer),
}

/// What a guarded action does once the unsaved work is settled (UX-07's save-first question).
#[derive(Clone, Debug, PartialEq)]
pub enum Guarded {
    /// Show the New-project dialog.
    NewProject,
    /// Show the open dialog.
    OpenProject,
    /// Open this project (a recent entry, the start page, a scripted `open`).
    OpenPath(PathBuf),
    /// Close the open project and show the start page.
    CloseProject,
    /// Close the editor.
    Quit,
    /// Open this script in the Scripts editor, after the guard's answer (EDAUD-05).
    OpenScript(PathBuf),
    /// Open this effect in the Effects editor, after the guard's answer (EDAUD-05).
    OpenEffect(String),
    /// Open this map, after the guard's answer (EDITOR-MAP-LOSS): the open map's own edits are
    /// asked about, not the other pages'.
    OpenMap(PathBuf),
    /// Write the New map dialog's map and open it, after the guard's answer (EDITOR-MAP-LOSS).
    CreateMap(Box<crate::terrain::new_map::NewMapRequest>),
}

impl Guarded {
    /// The question's own words: what is about to happen.
    pub fn words(&self) -> &'static str {
        match self {
            Guarded::NewProject => "starting a new project",
            Guarded::OpenProject | Guarded::OpenPath(_) => "opening another project",
            Guarded::CloseProject => "closing this project",
            Guarded::Quit => "closing the editor",
            Guarded::OpenScript(_) => "opening another script",
            Guarded::OpenEffect(_) => "opening another effect",
            Guarded::OpenMap(_) => "opening another map",
            Guarded::CreateMap(_) => "creating a new map",
        }
    }

    /// Whether the question concerns the open map's own edits only (EDITOR-MAP-LOSS): opening or
    /// creating a map replaces the map and its records and no other page's work, so no other
    /// page is asked about.
    pub fn map_only(&self) -> bool {
        matches!(self, Guarded::OpenMap(_) | Guarded::CreateMap(_))
    }
}

/// The save-first question's three answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardAnswer {
    /// Save everything the editor holds, then continue.
    Save,
    /// Throw the edits away, then continue.
    Discard,
    /// Do nothing at all.
    Cancel,
}

/// The save-first question while it is up: what the user was doing when it appeared.
#[derive(Clone, Debug, PartialEq)]
pub struct Guard {
    pub then: Guarded,
}

/// The monument repair's confirmation while it is up (FACTION-01-6): the race that asked, and
/// the plan it would carry out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonumentRepairAsk {
    pub race: u8,
    pub plan: crate::faction::repair::RepairPlan,
}

/// A message line in the status bar (an error, or a confirmation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Info(String),
    Error(String),
}

impl Notice {
    pub fn text(&self) -> &str {
        match self {
            Notice::Info(text) | Notice::Error(text) => text,
        }
    }

    pub fn is_error(&self) -> bool {
        matches!(self, Notice::Error(_))
    }
}

/// The five controls of the title bar, each with whether it can act and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarQuicks {
    pub undo: Quick,
    pub redo: Quick,
    pub save: Quick,
    pub check: Quick,
    pub play: Quick,
}

/// The editor's whole state.
pub struct Editor {
    /// The project being edited.
    pub project: Project,
    /// Where the project lives; `None` until it is saved once.
    pub path: Option<PathBuf>,
    /// Whether the project changed since it was last saved.
    pub dirty: bool,
    /// The tab shown in the centre.
    pub tab: Tab,
    /// The last thing the editor has to say (an error or a confirmation).
    pub notice: Option<Notice>,
    /// The open/save dialog, while it is up.
    dialog: Option<FileDialog>,
    /// The actions the shell carries out after this frame.
    actions: Vec<Action>,
    /// The terrain editor (M-E1): the open map, the brush, the history and its edit journal.
    pub terrain: crate::terrain::ui::TerrainEditor,
    /// The Data tab (M-E3, e-data): the shared table document, the categories and the row list.
    pub data: DataState,
    /// The Data tab's own state (which family of the tab is shown).
    pub data_tab: data_tab::DataTabState,
    /// The faction editor (UX-11): the selected race, its tab and the dialog's state. The
    /// document is the Data tab's (one document, one Save, one undo history).
    pub faction: crate::faction::FactionView,
    /// The catalogue (e-catalog): the icon grids, the categories and the search. e-place's
    /// palettes carry their own catalogue adapter for now (its follow-up switches them to this
    /// one); the `catalog:` step drives this state until then.
    pub catalog: CatalogState,
    /// e-place's placement records: the selection, the held type and the placement history.
    pub place: crate::place::PlaceState,
    /// The map's edit journal: whether Ctrl+Z takes the terrain's history or a placement.
    pub journal: Journal,
    /// The placements the "placed on this map" filters know, from the map's records.
    pub placed: crate::catalog::PlacedSet,
    /// The import manager (M-E3/serves all editors): the Assets hub's Import page.
    pub import: ImportState,
    /// Whether a run asked for the Import page by the old `Import` flag. The shell sets it for
    /// `--section Import`; the next frame opens the Assets hub there and clears it.
    pub import_open: bool,
    /// The Assets hub (UX-20): the tile browser, the licence gate, the interface skins and
    /// layouts tools.
    pub assets: crate::assets::AssetsState,
    /// The sound and video window (`crate::media`): the sounds the editor lists and the movies
    /// of `videos.ofpak`, played through the game's audio and video decoders.
    pub media: crate::media::MediaState,
    /// "Export for the original SpellForce" (`crate::original`); its check switch is a setting.
    pub original: crate::original::OriginalState,
    /// The Lua script editor (M-E2 code view, M-E7 block view).
    pub script: ScriptEditState,
    /// The campaign editor (M-E5): chain, quests, dialogs.
    pub campaign: crate::campaign::CampaignEditState,
    /// The save-game quest editor, shown under the campaign editor.
    pub savequest: crate::savegame::SaveQuestState,
    /// Packaging (M-E9): check, export, install; shown under the mod settings.
    pub package: crate::package::PackageState,
    /// The particle editor (M-E4): the effect tree, its tracks and the live preview.
    pub particles: crate::particles::ParticlesState,
    /// The UI skins panel under Mod settings (M-E8): the game's UI art by screen, replaced in
    /// the mod under the shipped file's name.
    pub uiskin: crate::uiskin::SkinState,
    /// The UI layout panel (M-E8): HUD buttons moved and rebound in the mod.
    pub uilayout: crate::uilayout::LayoutState,
    /// The cutscene timeline (M-E6).
    pub cinematic: crate::cinematic::CinematicState,
    /// The map the Play split button chose (`None`: the open map), and whether its menu is up.
    pub play_target: Option<PathBuf>,
    play_menu: bool,
    /// The arrow button the Play menu drops down from (a popup at the arrow, EDT-11).
    play_anchor: Option<egui::Rect>,
    /// The save-first question while it is up (UX-07): what the user was doing when it appeared.
    pub guard: Option<Guard>,
    /// The monument repair's confirmation while it is up (FACTION-01-6): the plan it would
    /// carry out — the maps, the mod's `sql_object.lua` and the data move together.
    repair_ask: Option<MonumentRepairAsk>,
    /// Whether the two bars are open.
    pub bars: Bars,
    /// The bottom dock's tab (Problems, History, Output).
    pub dock: DockState,
    /// The Problems dock's Fix button, its centre in window points the last frame a row drew it
    /// (the `probe problems.fix` of a click step): a press there must reach the button.
    pub problems_fix_at: Option<egui::Pos2>,
    /// The project-wide History (UX-06): named steps from the editors that keep a hook, and the
    /// cursor naming which of them are applied.
    pub history: History,
    /// The Project hub's cached content census (UX-22).
    pub hub: crate::hub::HubState,
    /// The selected item a project's saved session asked for, applied once the tab's data is
    /// loaded (`crate::hub::Editor::apply_pending_selection`).
    pub(crate) pending_selection: Option<String>,
    /// The read [`Self::pending_selection`] waits for was started (its tab is entered once).
    pub(crate) selection_read: bool,
    /// Whether the session in the project file is behind the tab/selection on screen (UX-22).
    pub(crate) project_session_dirty: bool,
    /// The table document's number the history's data steps belong to: a reloaded document
    /// forgets them.
    doc_serial: Option<u64>,
    /// The cutscene editor's creation number: beginning a scene clears its authoring stacks, so
    /// the history's Cutscenes steps go with them (UX-06, UX-21).
    cinematic_serial: u64,
    /// The campaign editor's load number: a reloaded campaign has none of its old steps (UX-18).
    campaign_serial: u64,
    /// The script editor's open number: a different script has none of the earlier steps' buffer
    /// (UX-19).
    script_serial: u64,
    /// The spell document's number the history's Spells steps belong to (UX-16): a reloaded
    /// document has none of its old steps either.
    spells_serial: Option<u64>,
    /// The saved-game book's open number: a different save has none of the earlier steps'
    /// book (EDAUD-02).
    savequest_serial: u64,
    /// Where the picked map cell goes (EDAUD-23): set when the campaign asked for the pick,
    /// taken when the click delivered its cell.
    pending_cell_target: Option<crate::campaign::PickTarget>,
    /// The project's state before the typed session that is open now (EDAUD-06): its step is
    /// recorded when the field is left, not per keystroke.
    project_editing: Option<crate::project::Project>,
    /// The project states before each committed edit, as the fields that edit changed (EDAUD-06):
    /// the undo restores only those, so changes that are no History step (a favourite, a
    /// content file an import added) survive it.
    project_undo: Vec<ProjectDelta>,
    /// The edits an undo took back, as their changed fields (EDAUD-06).
    project_redo: Vec<ProjectDelta>,
    /// The Assets hub's mod-folder serial: when it moves, a real folder change dropped the
    /// licence stacks, and the History's Assets steps go with them (EDAUD-06).
    assets_folder_serial: u64,
    /// The running Check mod (EDAUD-46): the project's validation reads the mod's files on its
    /// own thread; the original check chains after it when the settings ask for one.
    check_job: Option<crate::background::Job<crate::package::steps::CheckReport>>,
    /// The original check chained after a check (EDAUD-46): the database read and the rules run
    /// on their thread too.
    original_job: Option<crate::background::Job<Vec<crate::ui::problems::Problem>>>,
    /// The object library the Map tab draws its objects from (FACTION-01-6): the install's
    /// scripts with the project mod's own `sql_object.lua` rows over them
    /// (`place::scene::map_library`). Read again — off the UI thread, a job like the check's —
    /// when the repair wrote the mod's `sql_object.lua`, so the open map draws the repaired
    /// rows without the project being reopened.
    pub map_library: Option<std::sync::Arc<sf_render::objects::ObjectLibrary>>,
    /// That library's running re-read (`start_map_library_reload`).
    map_library_job:
        Option<crate::background::Job<Result<sf_render::objects::ObjectLibrary, String>>>,
    /// The Undead example's build (GAMEDATA-UNDEAD item 3): the example is written from the
    /// recipe and the install on its own thread (EDAUD-46's pattern); `follow_undead_example`
    /// opens the project it wrote. The shell's tests put an ended job in the slot.
    pub(crate) undead_job: Option<crate::background::Job<Result<std::path::PathBuf, String>>>,
    /// The start page's "Open the Undead example" button's centre, the last frame drew it (the
    /// `probe start.undead-button` a scripted click at the button takes its position from).
    pub start_undead_button: Option<egui::Pos2>,
    /// The effect a spell cue's **Show in Effects** asked for: the shell copies it into the
    /// Effects editor when that tab is entered (UX-16).
    pending_effect: Option<String>,
    /// The cutscene a palette Go to asked for while the scripts still read: the shell opens it
    /// when the read lands (apply_pending_cutscene, EDLOAD-CUT).
    pending_cutscene: Option<(u32, String)>,
    /// The Problems service: one list every check feeds (UX-04).
    pub problems: Problems,
    /// What the live feeds remember between frames.
    problems_feed: ProblemFeed,
    /// The Editor's messages, oldest first: the Output tab's lines.
    log: Vec<LogLine>,
    /// The notice the log has already taken (a new one is appended once).
    log_seen: Option<Notice>,
    /// The status line's check counts while they are the notice (`follow_check_notice`).
    check_notice: Option<Notice>,
    /// The rail item on show: the tab's own, or the view a rail item opened (Factions, Spells).
    pub(crate) section: Option<Section>,
    /// The view a rail item asked for, waiting for the tab's database to load.
    pub(crate) pending_focus: Option<Focus>,
    /// A database row an asset's "where is this used" named, waiting for the Data tab's
    /// document (the jump cannot open a row before the table is read).
    pending_data_row: Option<(u16, i64)>,
    /// A faction command (Duplicate, Validate) whose database was still loading: it runs
    /// when the document is there (`run_pending_faction`).
    pending_faction: Option<PendingFaction>,
    /// The Map tab's own state: the tile watch and the scene's lifetime.
    pub map_tab: MapTab,
    /// The map the tab was set up for (`source` and side): a different one resets the watch.
    map_seen: Option<(PathBuf, u16)>,
    /// The tab whose editor was last set up: a preset or a mod folder is applied once, when the
    /// tab is entered, so a choice made inside it is not reset every frame.
    pub(crate) entered: Option<Tab>,
    /// The terrain panel's message last copied into [`Editor::notice`]: a new one (a paint
    /// stroke, a placed building, a lint run) replaces the status bar's line once.
    terrain_notice_seen: Option<String>,
    /// The game folder the user chose on first run, kept in the editor settings. It is one of the
    /// places [`Editor::install_dir`] looked when the run started.
    game_folder: Option<PathBuf>,
    /// The installation this run reads from (`crate::install::locate`: the environment, the
    /// folder beside the exe, the settings file, the installers' registry keys, Steam, the
    /// remembered folder). Both layouts are accepted: `pak/` or a packed install's `base.ofpak`.
    install: Option<PathBuf>,
    /// The first-run line's text field and last answer.
    first_run: crate::ui::first_run::FirstRun,
    /// The command palette and Go to anything (Ctrl+K, Ctrl+P), UX-05.
    pub palette: Palette,
    /// The user's key bindings: the registry's defaults plus their overrides.
    pub shortcuts: Bindings,
    /// The F1 overlay: the whole key map, and a rebind in progress.
    pub overlay: Overlay,
    /// Everything Go to anything can reach this run, gathered when the data it reads changes.
    corpus: palette::Corpus,
    /// The folders and campaign load the corpus was gathered from: a different install, mod or
    /// campaign re-gathers it.
    corpus_from: Option<(Option<PathBuf>, Option<PathBuf>, u64)>,
    /// The settings store and the file it is written to (UX-03; the keys it holds are UX-05's).
    pub settings: EditorSettings,
    settings_file: Option<PathBuf>,
    /// Whether a setting changed since the file was last written.
    settings_dirty: bool,
    /// The interface scale last applied to the context.
    applied_scale: f32,
    /// The zoom the platform gave this run: 1.0, or one point per pixel for a physical-pixel
    /// capture. The interface scale multiplies it.
    pub base_zoom: f32,
    /// Whether the start page is on show instead of the tab.
    pub start_open: bool,
    /// The New-project dialog, while it is up.
    pub new_project: Option<NewProjectState>,
    /// The New map dialog, while it is up (EDAUD-47).
    pub new_map: Option<crate::terrain::new_map::NewMapState>,
    /// The install's art, loaded once for the New map dialog when no map is open: it names the
    /// grounds and draws their swatches (EDNAV-1). `false` until the first open tried it.
    new_map_art: Option<std::rc::Rc<sf_render::Art>>,
    new_map_art_tried: bool,
    /// The dialog's state while its project is being written (so a failed write can reopen it).
    pending_project: Option<NewProjectState>,
    /// The Settings tab's own state (page, search, expanded lists) and the snapshots it lists.
    pub settings_state: settings::TabState,
    pub snapshots: Vec<Snapshot>,
    pub snapshot_note: Option<String>,
    /// When the autosave timer last ran.
    autosave_at: std::time::Instant,
}

/// The editor's own open/save dialog: a path field over the project's directory.
///
/// The editor carries its own (no platform dialog crate): one text field is enough, and it
/// behaves the same on every machine.
#[derive(Clone, Debug)]
pub struct FileDialog {
    mode: Dialog,
    /// The path as typed.
    pub path: String,
    /// What the dialog is for, in the title.
    pub title: &'static str,
}

impl FileDialog {
    /// The path the typed text names, with the project extension added when none is given;
    /// `None` when nothing was typed.
    pub fn chosen_path(&self) -> Option<PathBuf> {
        let typed = self.path.trim();
        if typed.is_empty() {
            return None;
        }
        let mut path = PathBuf::from(typed);
        match self.mode {
            // A folder ask takes what was typed, never an extension.
            Dialog::UndeadFolder => {}
            Dialog::OpenMap => {
                if path.extension().is_none() {
                    path.set_extension("map");
                }
            }
            Dialog::Open | Dialog::Save | Dialog::Load => {
                if path.extension().is_none() {
                    path.set_extension(crate::project::EXTENSION);
                }
            }
        }
        Some(path)
    }
}

/// The fields one committed project edit changed, each with its value before and after the edit
/// (EDAUD-06): the undo writes the before value only, so changes that are no History step (a
/// favourite, an import's content file) survive it, and the redo writes the after value.
#[derive(Clone, Debug)]
struct ProjectDelta {
    mod_id: Option<(String, String)>,
    display_name: Option<(String, String)>,
    version: Option<(String, String)>,
    dependencies: Option<(Vec<String>, Vec<String>)>,
    content: Option<(
        Vec<crate::project::ContentFile>,
        Vec<crate::project::ContentFile>,
    )>,
    play: Option<(crate::project::PlaySettings, crate::project::PlaySettings)>,
    session: Option<(
        crate::project::ProjectSession,
        crate::project::ProjectSession,
    )>,
    favourites: Option<(Vec<String>, Vec<String>)>,
    markers: Option<(
        Vec<crate::project::MapMarker>,
        Vec<crate::project::MapMarker>,
    )>,
}

/// The side of a changed field the direction names (`redo` writes the after value, undo the
/// before one).
fn side<T: Clone>(pair: &Option<(T, T)>, redo: bool) -> Option<T> {
    pair.as_ref()
        .map(|(before, after)| if redo { after } else { before })
        .cloned()
}

impl ProjectDelta {
    /// What the step from `before` to `after` changed.
    fn between(before: &Project, after: &Project) -> ProjectDelta {
        fn pair<T: Clone + PartialEq>(old: &T, new: &T) -> Option<(T, T)> {
            (old != new).then(|| (old.clone(), new.clone()))
        }
        ProjectDelta {
            mod_id: pair(&before.mod_id, &after.mod_id),
            display_name: pair(&before.display_name, &after.display_name),
            version: pair(&before.version, &after.version),
            dependencies: pair(&before.dependencies, &after.dependencies),
            content: pair(&before.content, &after.content),
            play: pair(&before.play, &after.play),
            session: pair(&before.session, &after.session),
            favourites: pair(&before.favourites, &after.favourites),
            markers: pair(&before.markers, &after.markers),
        }
    }

    /// Write the direction's side of every changed field into the project (`redo` writes the
    /// after value, undo the before one).
    fn apply(&self, project: &mut Project, redo: bool) {
        if let Some(value) = side(&self.mod_id, redo) {
            project.mod_id = value;
        }
        if let Some(value) = side(&self.display_name, redo) {
            project.display_name = value;
        }
        if let Some(value) = side(&self.version, redo) {
            project.version = value;
        }
        if let Some(value) = side(&self.dependencies, redo) {
            project.dependencies = value;
        }
        if let Some(value) = side(&self.content, redo) {
            project.content = value;
        }
        if let Some(value) = side(&self.play, redo) {
            project.play = value;
        }
        if let Some(value) = side(&self.session, redo) {
            project.session = value;
        }
        if let Some(value) = side(&self.favourites, redo) {
            project.favourites = value;
        }
        if let Some(value) = side(&self.markers, redo) {
            project.markers = value;
        }
    }
}

/// A file dialog the shell opens for the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    Open,
    Save,
    /// A `.map` for the map (the extension is added only when none is typed).
    OpenMap,
    /// The project chip's Load: a project (`.sfedit`) or a map (`.map`), whichever was typed.
    Load,
    /// The Undead example's folder ask (GAMEDATA-UNDEAD item 3): a folder to build the example
    /// into, no file extension ever added.
    UndeadFolder,
}

/// The window title: the project, an unsaved marker, the app name. With no project open the app
/// name stands alone.
pub fn window_title(
    project: &Project,
    path: Option<&std::path::Path>,
    dirty: bool,
    has_project: bool,
) -> String {
    if !has_project {
        return "OpenForce Editor".to_string();
    }
    let name = path
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .unwrap_or(project.display_name.as_str());
    format!(
        "{}{} — OpenForce Editor",
        name,
        if dirty { " *" } else { "" }
    )
}

/// The width of a status-line text with the bar's own small font.
fn status_text_width(ui: &egui::Ui, text: &str, font: &egui::FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
        .size()
        .x
}

/// The status bar's two columns: the right one takes the language and the notice it needs (plus a
/// safety margin for a measured text that the label shapes a little wider), never more than 70 %
/// of the bar; the left gets the rest (less the gap between them).
fn status_columns(total: f32, language: f32, notice: f32) -> (f32, f32) {
    let right = (language + notice + 4.0 * style::SPACE_2 + 48.0).min(total * 0.7);
    let left = (total - right - style::SPACE_3).max(0.0);
    (left, right)
}

/// The room the right column really gives the notice: the wanted budget, or less where the 70 %
/// cap on the whole column is tighter than that on a narrow bar.
fn notice_room(total: f32, language: f32, wanted: f32) -> f32 {
    let (_, right) = status_columns(total, language, wanted);
    (right - language - 4.0 * style::SPACE_2 - 48.0).max(0.0)
}

/// A status notice with a long path shortened in its middle, so the state words stay (Created,
/// Saved, Staged …) and the file's name stays: `Created C:\…\maps\e2_Saltmarch.map`. The result
/// is never wider than `budget`, so the label that draws it always fits the column that reserved
/// it (round 25b: a notice measured a little under its budget in the small font was drawn in the
/// body font, ~18 % wider, and the right column's left edge cut "Creat" off quest_save's capture).
fn elide_notice(ui: &egui::Ui, text: &str, budget: f32, font: &egui::FontId) -> String {
    if budget <= 0.0 {
        return String::new();
    }
    // A long path is shortened in its middle even when the whole notice would still fit the
    // budget: the state words and the file's or folder's name are what the modder reads
    // (EDITOR-GUIDE, "The status line"). Only the shortened form is measured, so the drawn text
    // and the reserved column agree.
    let short = shorten_paths(text);
    let short_width = status_text_width(ui, &short, font);
    if short_width <= budget {
        return short;
    }
    // Still too wide: keep the state words at the start and the end (the file or the count),
    // dropping only the middle, and shrink until the measured result really fits.
    let chars = short.chars().count();
    if chars > 3 {
        let estimate =
            (((budget / short_width.max(1.0)) * chars as f32).floor() as usize).clamp(3, chars - 1);
        let mut keep = estimate;
        let mut elided = middle_elided(&short, keep);
        while keep > 3 && status_text_width(ui, &elided, font) > budget {
            keep -= 1;
            elided = middle_elided(&short, keep);
        }
        if status_text_width(ui, &elided, font) <= budget {
            return elided;
        }
    }
    // A budget too small for any word keeps the ellipsis alone, or nothing at all.
    if status_text_width(ui, "\u{2026}", font) <= budget {
        "\u{2026}".to_string()
    } else {
        String::new()
    }
}

/// The status line's notice as a label: the same small font the columns are measured with, so the
/// drawn width and the reserved width agree. The language label beside it is small too (the
/// status line's one size, per the mockup); the notice was once the only body-size label there.
fn notice_label(text: &str, error: bool, ready: bool) -> egui::Label {
    let rich = egui::RichText::new(text).small();
    let rich = if error {
        rich.color(style::EMBER_FORGE.error)
    } else if ready {
        rich.weak()
    } else {
        rich
    };
    egui::Label::new(rich)
}

/// Every path-like word of a notice with its middle elided. A word shorter than 24 characters is
/// left as it is, so `ui/layout/hud.json` and a bare file name stay readable.
fn shorten_paths(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            if word.chars().count() > 24 && (word.contains('\\') || word.contains('/')) {
                shorten_path(word)
            } else {
                word.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One path with its middle elided: the first component and the last two stay.
fn shorten_path(word: &str) -> String {
    let sep = if word.contains('\\') { '\\' } else { '/' };
    let parts: Vec<&str> = word.split(sep).filter(|part| !part.is_empty()).collect();
    if parts.len() <= 2 {
        return word.to_string();
    }
    let head = parts.first().copied().unwrap_or_default();
    let tail: Vec<&str> = parts.iter().skip(parts.len() - 2).copied().collect();
    format!("{head}{sep}\u{2026}{sep}{}", tail.join(&sep.to_string()))
}

/// The middle-elided form of `text` that keeps `keep` characters (two thirds of the head, one
/// third of the tail) with a single ellipsis between.
fn middle_elided(text: &str, keep: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= keep || keep < 3 {
        return text.to_string();
    }
    // The ellipsis is one of the `keep` characters.
    let rest = keep - 1;
    let head = rest * 2 / 3;
    let tail = rest - head;
    let mut out: String = chars.iter().take(head).collect();
    out.push('\u{2026}');
    out.extend(chars.iter().skip(chars.len() - tail));
    out
}

/// Whether a typed field's edit is complete: the field lost the keyboard, or Enter ended it
/// while it held it. One session, one undo step (EDAUD-06).
fn field_committed(field: &egui::Response, ui: &egui::Ui) -> bool {
    field.lost_focus() || (field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
}

impl Editor {
    /// A new, empty project on the Map tab, over the settings this machine remembers.
    pub fn new() -> Self {
        #[cfg(not(test))]
        {
            let file = crate::ui::settings::settings_path();
            let settings = file
                .as_deref()
                .map(EditorSettings::load_from)
                .unwrap_or_default();
            Self::with_settings(settings, file)
        }
        #[cfg(test)]
        {
            // A test must not depend on (or write) the machine's settings file.
            Self::with_settings(EditorSettings::default(), None)
        }
    }

    /// An editor over `settings`, written to `settings_file` when something changes. A scripted
    /// run passes its own file (`--settings`); a test passes a value.
    pub fn with_settings(settings: EditorSettings, settings_file: Option<PathBuf>) -> Self {
        let settings = settings.sanitised();
        let settings_page =
            settings::SettingsPage::from_id(&settings.settings_page).unwrap_or_default();
        // The settings file's remembered folder, then the game's own install search. A test must
        // not depend on the machine's settings file, so it reads only the environment override.
        let game_folder = settings
            .game_folder
            .as_deref()
            .map(sf_install::install_in)
            .filter(|folder| crate::ui::first_run::is_game_folder(folder));
        #[cfg(not(test))]
        let install = crate::install::locate(game_folder.as_deref());
        #[cfg(test)]
        let install = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|folder| crate::ui::first_run::is_game_folder(folder));
        let mut shortcuts = Bindings::new();
        shortcuts.set_overrides(settings.keys.clone());
        Self {
            project: Project::new(),
            path: None,
            dirty: false,
            tab: Tab::Map,
            notice: None,
            dialog: None,
            actions: Vec::new(),
            terrain: crate::terrain::ui::TerrainEditor::new(),
            data: DataState::new(),
            data_tab: data_tab::DataTabState::default(),
            faction: crate::faction::FactionView::default(),
            catalog: CatalogState::new(),
            place: crate::place::PlaceState::new(),
            journal: Journal::new(),
            placed: crate::catalog::PlacedSet::default(),
            import: ImportState::default(),
            import_open: false,
            assets: crate::assets::AssetsState::new(),
            media: crate::media::MediaState::default(),
            original: crate::original::OriginalState::default(),
            script: ScriptEditState::new(Vec::new()),
            campaign: crate::campaign::CampaignEditState::new(),
            savequest: crate::savegame::SaveQuestState::new(),

            package: crate::package::PackageState::new(),
            particles: crate::particles::ParticlesState::new(),
            uiskin: crate::uiskin::SkinState::new(),
            uilayout: crate::uilayout::LayoutState::new(),
            cinematic: crate::cinematic::CinematicState::default(),
            play_target: None,
            play_menu: false,
            play_anchor: None,
            guard: None,
            repair_ask: None,
            bars: Bars::default(),
            dock: DockState::default(),
            problems_fix_at: None,
            history: History::new(),
            hub: crate::hub::HubState::default(),
            pending_selection: None,
            selection_read: false,
            project_session_dirty: false,
            doc_serial: None,
            cinematic_serial: 0,
            campaign_serial: 0,
            script_serial: 0,
            spells_serial: None,
            savequest_serial: 0,
            pending_cell_target: None,
            project_editing: None,
            project_undo: Vec::new(),
            project_redo: Vec::new(),
            assets_folder_serial: 0,
            check_job: None,
            original_job: None,
            map_library: None,
            map_library_job: None,
            undead_job: None,
            start_undead_button: None,
            pending_effect: None,
            pending_cutscene: None,
            problems: Problems::new(),
            problems_feed: ProblemFeed::default(),
            log: Vec::new(),
            log_seen: None,
            check_notice: None,
            section: Some(Section::Maps),
            pending_focus: None,
            pending_data_row: None,
            pending_faction: None,
            map_tab: MapTab::new(),
            map_seen: None,
            entered: None,
            terrain_notice_seen: None,
            game_folder,
            install,
            first_run: crate::ui::first_run::FirstRun::default(),
            palette: Palette::default(),
            shortcuts,
            overlay: Overlay::default(),
            corpus: palette::Corpus::default(),
            corpus_from: None,
            settings,
            settings_file,
            settings_dirty: false,
            applied_scale: 0.0,
            base_zoom: 1.0,
            start_open: false,
            new_project: None,
            new_map: None,
            new_map_art: None,
            new_map_art_tried: false,
            pending_project: None,
            settings_state: settings::TabState {
                page: settings_page,
                ..settings::TabState::default()
            },
            snapshots: Vec::new(),
            snapshot_note: None,
            autosave_at: std::time::Instant::now(),
        }
    }

    /// Replace the project with a fresh one (File → New).
    pub fn new_project(&mut self) {
        self.project = Project::new();
        self.path = None;
        self.dirty = false;
        self.entered = None;
        self.journal.forget();
        self.history.forget();
        // The typed sessions' steps named the old project (EDAUD-06).
        self.project_undo.clear();
        self.project_redo.clear();
        self.project_editing = None;
        self.faction.ai = crate::faction::ai::AiDoc::default();
        self.play_target = None;
        self.pending_effect = None;
        self.pending_cutscene = None;
        self.pending_faction = None;
        self.pending_selection = None;
        self.selection_read = false;
        self.project_session_dirty = false;
        // The Map tab's object library was read with the previous project's mod rows over it:
        // the next scene build reads it with this project's (FACTION-01-6).
        self.map_library = None;
        self.map_library_job = None;
        self.hub.invalidate();
        // Another project is not the one the pick was asked on (EDAUD-23).
        self.disarm_cell_pick();
        // A heavy load read for the old project: its result must not land in this one
        // (EDAUD-46 review).
        self.abandon_heavy_loads();
        // The shortlist is the project's (EDITOR-ASSETS-8): a new project starts with none.
        self.assets.set_favourites(&[]);
        crate::staged::set_root(None);
        self.notice = Some(Notice::Info("New project".to_string()));
    }

    /// Show the start page (the chip menu, a scripted `start`).
    pub fn show_start_page(&mut self) {
        self.start_open = true;
        self.new_project = None;
        self.refresh_snapshots();
    }

    /// Close the open project and show the start page: the edits are settled first (`ask_guard`).
    pub fn close_project(&mut self) {
        if self.ask_guard(Guarded::CloseProject) {
            return;
        }
        self.close_project_now();
    }

    /// Close the open project with nothing left to ask (the question's Save or Discard path).
    pub fn close_project_now(&mut self) {
        if self.path.is_none() {
            self.show_start_page();
            self.notice = Some(Notice::Info("No project is open".to_string()));
            return;
        }
        self.new_project();
        self.settings.session = settings::Session::default();
        self.settings_dirty = true;
        self.show_start_page();
        self.notice = Some(Notice::Info("Project closed".to_string()));
    }

    /// Ask before work is lost (UX-07): `true` when the question is now up, so the caller must not
    /// go on. Nothing to lose means no question, and the caller carries on at once.
    pub fn ask_guard(&mut self, then: Guarded) -> bool {
        if !self.has_edits() {
            return false;
        }
        if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
            eprintln!(
                "editor: save-first: {} ({})",
                then.words(),
                self.dirty_items().join(", ")
            );
        }
        self.guard = Some(Guard { then });
        true
    }

    /// Ask before the open map's own edits are lost (EDITOR-MAP-LOSS): `true` when the question is
    /// now up, so the caller must not go on. Another page's edits are not asked about:
    /// opening or creating a map does not clear them.
    pub fn ask_map_guard(&mut self, then: Guarded) -> bool {
        if self.map_dirty_items().is_empty() {
            return false;
        }
        if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
            eprintln!(
                "editor: save-first: {} ({})",
                then.words(),
                self.map_dirty_items().join(", ")
            );
        }
        self.guard = Some(Guard { then });
        true
    }

    /// The work opening another map would lose (EDITOR-MAP-LOSS): the open map and its records.
    /// Every other editor keeps its edits through a map change, so they are not listed.
    pub fn map_dirty_items(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        if self.terrain.is_dirty() || self.place.has_unsaved_edits() {
            out.push("map");
        }
        out
    }

    /// Whether leaving would lose an edit: a changed project, map, table, script, quest, effect,
    /// layout, or a file an editor staged. A project that was merely never saved, with nothing
    /// changed, is not work.
    pub fn has_edits(&self) -> bool {
        self.has_unsaved()
    }

    /// The question's action, when one is up.
    pub fn guard(&self) -> Option<&Guard> {
        self.guard.as_ref()
    }

    /// Take the question away without answering it (Cancel).
    pub fn cancel_guard(&mut self) -> bool {
        self.guard.take().is_some()
    }

    /// Take the question so its action can be carried out.
    pub fn take_guard(&mut self) -> Option<Guarded> {
        self.guard.take().map(|guard| guard.then)
    }

    /// Throw away the work waiting for Save: the staged files and the editors' edits, so nothing
    /// leaks into the project that is opened next. The map is re-read from its saved file (or
    /// closed when it was never saved).
    pub fn discard_edits(&mut self) {
        crate::staged::discard();
        self.reset_editors();
        self.script = ScriptEditState::new(Vec::new());
        self.campaign = crate::campaign::CampaignEditState::new();
        self.savequest = crate::savegame::SaveQuestState::new();
        self.particles = crate::particles::ParticlesState::new();
        self.uilayout = crate::uilayout::LayoutState::new();
        self.cinematic = crate::cinematic::CinematicState::default();
        self.place = crate::place::PlaceState::new();
        self.journal.forget();
        let reopen = self.terrain.saved_path.clone();
        match reopen {
            Some(path) if self.terrain.open(&path).is_ok() => {}
            _ => self.terrain = crate::terrain::ui::TerrainEditor::new(),
        }
        self.dirty = false;
        self.entered = None;
    }

    /// The save-first question: Save, Discard or Cancel, naming what would be lost.
    fn guard_window(&mut self, ctx: &egui::Context) {
        let Some(guard) = self.guard().cloned() else {
            return;
        };
        // A map question (EDITOR-MAP-LOSS) names the map's own edits only: the other pages keep
        // theirs through a map change.
        let dirty = if guard.then.map_only() {
            self.map_dirty_items()
        } else {
            self.dirty_items()
        };
        let mut answer = None;
        // A modal, not a plain window (EDAUD-51): its backdrop eats the clicks and the edits on
        // the rail and in the editors behind it, so the answer cannot be about an older state.
        let modal = egui::Modal::new(egui::Id::unique("save-first-question")).show(ctx, |ui| {
            ui.set_width(430.0);
            ui.label(if guard.then.map_only() {
                format!(
                    "The open map has unsaved edits before {}:",
                    guard.then.words()
                )
            } else {
                format!("The editor has unsaved work before {}:", guard.then.words())
            });
            ui.label(
                egui::RichText::new(dirty.join(", "))
                    .strong()
                    .color(style::EMBER_FORGE.warn),
            );
            ui.add_space(4.0);
            let hint = if guard.then.map_only() {
                "Save writes the map into the project's folder. Discard throws the map's \
                 edits away; the other pages keep theirs."
            } else {
                "Save writes it all into the project's folder. Discard throws it away: \
                 the staged files and the edits in memory."
            };
            ui.label(egui::RichText::new(hint).small().weak());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .button("Save and continue")
                    .on_hover_text("Write everything, then go on (Ctrl+S)")
                    .clicked()
                {
                    answer = Some(GuardAnswer::Save);
                }
                if ui
                    .button("Discard the changes")
                    .on_hover_text("Throw the edits away and go on")
                    .clicked()
                {
                    answer = Some(GuardAnswer::Discard);
                }
                if ui
                    .button("Cancel")
                    .on_hover_text("Do nothing: stay where you are (Esc)")
                    .clicked()
                {
                    answer = Some(GuardAnswer::Cancel);
                }
            });
        });
        // Esc (and a click on the backdrop) is Cancel.
        if answer.is_none() && modal.should_close() {
            answer = Some(GuardAnswer::Cancel);
        }
        if let Some(answer) = answer {
            if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                eprintln!("editor: save-first answer: {answer:?}");
            }
            self.act(Action::Guard(answer));
        }
    }

    /// The monument repair's confirmation (FACTION-01-6): the move and the maps it writes, and
    /// the sentence that maps and data are written together — Undo does not cover it. A modal,
    /// like the save-first question (EDAUD-51), so the answer cannot be about an older state.
    fn repair_window(&mut self, ctx: &egui::Context) {
        let Some(ask) = self.repair_ask.clone() else {
            return;
        };
        let mut confirmed = false;
        let modal = egui::Modal::new(egui::Id::unique("monument-repair")).show(ctx, |ui| {
            ui.set_width(470.0);
            ui.label(format!(
                "Move {} from the shipped object row 0x{from:03X} to the free mod kind \
                 0x{to:03X}?",
                ask.plan.monuments_sentence(),
                from = ask.plan.from,
                to = ask.plan.to,
            ));
            ui.add_space(4.0);
            if ask.plan.maps.is_empty() {
                ui.label("None of the mod's maps places the old kind.");
            } else {
                ui.label(format!(
                    "{} map{} of the mod place{} the old kind:",
                    ask.plan.maps.len(),
                    crate::ui::widgets::plural_suffix(ask.plan.maps.len()),
                    if ask.plan.maps.len() == 1 { "s" } else { "" },
                ));
                for map in &ask.plan.maps {
                    ui.label(
                        egui::RichText::new(format!(
                            "  {} ({} monument{} placed)",
                            map.relative,
                            map.count,
                            crate::ui::widgets::plural_suffix(map.count),
                        ))
                        .weak(),
                    );
                }
            }
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "The maps, the mod's sql_object.lua and the data are written together, \
                     now — this is not an edit that waits for Save, and Undo does not cover it.",
                )
                .small()
                .weak(),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .button(if ask.plan.moves.len() == 1 {
                        "Move the monument"
                    } else {
                        "Move the monuments"
                    })
                    .on_hover_text("Write the maps, the Lua row and the data together")
                    .clicked()
                {
                    confirmed = true;
                }
                if ui
                    .button("Cancel")
                    .on_hover_text("Do nothing: stay where you are (Esc)")
                    .clicked()
                {
                    self.repair_ask = None;
                }
            });
        });
        // Esc (and a click on the backdrop) is Cancel.
        if modal.should_close() {
            self.repair_ask = None;
        }
        if confirmed {
            self.act(Action::MonumentRepairConfirm { race: ask.race });
        }
    }

    /// Open the New-project dialog, with a template picked and a folder proposed.
    pub fn open_new_project(&mut self, template: Template) {
        let state = match self.mods_dir() {
            // A new mod is one folder under the install's mods folder, named by the mod's own
            // id: never the game root, and the same id the package is published under.
            Some(mods) => NewProjectState::under_mods(mods, template),
            None => {
                let folder =
                    self.path
                        .as_deref()
                        .and_then(std::path::Path::parent)
                        .and_then(std::path::Path::parent)
                        .map(std::path::Path::to_path_buf)
                        .or_else(|| {
                            self.settings.recent.first().and_then(|entry| {
                                entry.path.parent().map(std::path::Path::to_path_buf)
                            })
                        })
                        .or_else(|| std::env::current_dir().ok())
                        .unwrap_or_default();
                NewProjectState::new(folder, template)
            }
        };
        self.new_project = Some(state);
        self.start_open = true;
    }

    /// Press the New-project dialog's Create button from code (a scripted `confirm`): the same
    /// check the button runs, with the same red line when it fails.
    pub fn confirm_new_project(&mut self) -> Option<Action> {
        let checked = self.new_project.as_ref()?.check();
        match checked {
            Ok(request) => {
                self.pending_project = self.new_project.take();
                Some(Action::CreateProject(Box::new(request)))
            }
            Err(problem) => {
                if let Some(state) = self.new_project.as_mut() {
                    state.problem = Some(problem);
                }
                None
            }
        }
    }

    /// Fill the New-project dialog from a scripted `newproject:NAME,FOLDER[,TEMPLATE]` and press
    /// its Create button: one step, the same check and the same action the button runs (the
    /// scripted step promised that and only filled the dialog, so a run without a following
    /// `confirm` created nothing).
    ///
    /// `None` when the dialog refuses; its `problem` holds the sentence, and the settings or the
    /// dialog are left as they are.
    pub fn script_new_project(&mut self, spec: &str) -> Option<Action> {
        let parts: Vec<&str> = spec.split(',').map(str::trim).collect();
        let template = parts
            .get(2)
            .and_then(|name| Template::from_name(name))
            .unwrap_or_default();
        self.open_new_project(template);
        if let Some(state) = self.new_project.as_mut() {
            state.name = parts.first().copied().unwrap_or_default().to_string();
            match parts.get(1) {
                Some(folder) => {
                    state.folder = folder.to_string();
                    state.follows_name = false;
                }
                // No folder given: the dialog's own proposal (the mods folder, the name's).
                None => state.follow_name(),
            }
            state.template = template;
        }
        self.confirm_new_project()
    }

    /// The New-project dialog's problem, for a scripted step that was refused.
    pub fn new_project_problem(&self) -> Option<String> {
        self.new_project
            .as_ref()
            .and_then(|state| state.problem.clone())
    }

    /// The New-project dialog's project was written: open it on its template's section.
    pub fn project_created(&mut self, request: &start::NewProjectRequest) {
        self.pending_project = None;
        self.new_project = None;
        self.open_route(request.template.route());
        self.start_open = false;
        self.notice = Some(Notice::Info(format!(
            "Created {} in {}",
            request.project.display_name,
            request.folder.display()
        )));
        self.persist_settings();
    }

    /// The New-project dialog's project could not be written: reopen the dialog with the reason.
    pub fn project_create_failed(&mut self, reason: String) {
        match self.pending_project.take() {
            Some(mut state) => {
                state.problem = Some(reason);
                self.new_project = Some(state);
            }
            None => self.failed(reason),
        }
    }

    /// Open the New map dialog (the `map.new` command): the project's `maps/` folder is proposed
    /// and the game's own size, ground, height and climate choices are offered (EDAUD-47).
    pub fn open_new_map(&mut self) {
        let folder = self.project_dir();
        self.new_map = Some(crate::terrain::new_map::NewMapState::new(folder.as_deref()));
    }

    /// The New map dialog's window: Create asks the shell to write and open the map, Cancel drops
    /// it.
    fn new_map_window(&mut self, ctx: &egui::Context) {
        use crate::terrain::new_map::NewMapAction;
        let Some(state) = self.new_map.as_mut() else {
            return;
        };
        // The grounds are named from the open map's art; with no map open, the install's own
        // art names them (EDNAV-1) — loaded once, the first time the dialog is up without one.
        if self.terrain.art.is_none() && !self.new_map_art_tried {
            self.new_map_art_tried = true;
            self.new_map_art = crate::install::install_art();
        }
        let art = self
            .terrain
            .art
            .clone()
            .or_else(|| self.new_map_art.clone());
        match state.window(ctx, art.as_deref()) {
            Some(NewMapAction::Create(request)) => {
                self.new_map = None;
                self.act(Action::CreateMap(Box::new(request)));
            }
            Some(NewMapAction::Close) => self.new_map = None,
            None => {}
        }
    }

    /// Press the New map dialog's Create from code (a scripted run): the same check the button
    /// runs, with the same red line when it fails.
    pub fn new_map_create(&mut self) -> Result<(), String> {
        let Some(state) = self.new_map.as_ref() else {
            return Err("the New map dialog is not open".to_string());
        };
        match state.check() {
            Ok(request) => {
                self.new_map = None;
                self.act(Action::CreateMap(Box::new(request)));
                Ok(())
            }
            Err(problem) => {
                if let Some(state) = self.new_map.as_mut() {
                    state.problem = Some(problem.clone());
                }
                Err(problem)
            }
        }
    }

    /// One scripted `newmap:` step: `open`, `create`, or `KEY=VALUE` fields (side, tile, height,
    /// climate, path). The dialog's own check decides; nothing is written here.
    pub fn new_map_step(&mut self, spec: &str) -> Result<(), String> {
        for part in spec
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            if part.eq_ignore_ascii_case("open") {
                self.open_new_map();
                continue;
            }
            if part.eq_ignore_ascii_case("create") {
                return self.new_map_create();
            }
            if part.eq_ignore_ascii_case("cancel") {
                self.new_map = None;
                continue;
            }
            let Some((key, value)) = part.split_once('=') else {
                return Err(format!(
                    "newmap takes open, create, cancel or KEY=VALUE: '{part}'"
                ));
            };
            if self.new_map.is_none() {
                self.open_new_map();
            }
            let state = self
                .new_map
                .as_mut()
                .ok_or_else(|| "the New map dialog did not open".to_string())?;
            let (key, value) = (key.trim(), value.trim());
            let number = |what: &str| -> Result<u64, String> {
                value
                    .parse::<u64>()
                    .map_err(|_| format!("newmap: {what} needs a number, not '{value}'"))
            };
            match key.to_ascii_lowercase().as_str() {
                "side" => state.side = u16::try_from(number("side")?).unwrap_or(u16::MAX),
                "tile" | "ground" => state.tile = u8::try_from(number("tile")?).unwrap_or(u8::MAX),
                "height" => state.height = u16::try_from(number("height")?).unwrap_or(u16::MAX),
                "climate" => state.climate = u8::try_from(number("climate")?).unwrap_or(u8::MAX),
                "path" | "file" => state.path = value.to_string(),
                other => return Err(format!("newmap: no field '{other}'")),
            }
            state.problem = None;
        }
        Ok(())
    }

    /// A project read from `path`.
    pub fn opened(&mut self, project: Project, path: PathBuf) {
        let name = project.display_name.clone();
        self.project = project;
        self.path = Some(path.clone());
        // The Assets hub's shortlist is the project's (EDITOR-ASSETS-8); names it cannot hold are
        // dropped rather than making the next Save refuse the project.
        let favourites = self.project.favourite_names();
        self.assets.set_favourites(&favourites);
        self.dirty = false;
        self.entered = None;
        self.journal.forget();
        self.history.forget();
        // The typed sessions' steps named the old project (EDAUD-06).
        self.project_undo.clear();
        self.project_redo.clear();
        self.project_editing = None;
        // The open project's AI section is read from its own folder (EDITOR-FACTION-14).
        self.faction.ai = crate::faction::ai::AiDoc::default();
        self.play_target = None;
        self.pending_effect = None;
        self.pending_cutscene = None;
        self.pending_faction = None;
        self.pending_selection = None;
        self.selection_read = false;
        self.project_session_dirty = false;
        // The Map tab's object library was read with the previous project's mod rows over it:
        // the next scene build reads it with this project's (FACTION-01-6).
        self.map_library = None;
        self.map_library_job = None;
        self.hub.invalidate();
        // A project may name the folder it is played and read with (UX-22).
        self.adopt_project_install();
        // And the language its texts are written in, when the project names one.
        if let Some(language) = self.project.play.language {
            self.settings.language = language;
        }
        // Nothing waits for a Save of the project that was open before (UX-07).
        crate::staged::discard();
        // The project's folder is its mod: the staged writes are held under it (`.` for a bare
        // project name, which is this working folder).
        crate::staged::set_root(Some(crate::package::validate::project_dir(&path)));
        self.start_open = false;
        self.settings.add_recent(&path, &name, settings::now_secs());
        self.settings_dirty = true;
        self.record_session();
        // Another project is not the one the pick was asked on (EDAUD-23).
        self.disarm_cell_pick();
        // A heavy load read for the old project: its result must not land in this one
        // (EDAUD-46 review).
        self.abandon_heavy_loads();
        // The tab and the item the project was left on (UX-22).
        self.apply_project_session();
        self.notice = Some(Notice::Info("Project opened".to_string()));
    }

    /// Adopt the project's own game folder when it names one that reads.
    fn adopt_project_install(&mut self) {
        let typed = self.project.play.install.trim();
        if typed.is_empty() {
            return;
        }
        let folder = sf_install::install_in(Path::new(typed));
        if folder.is_dir() && crate::ui::first_run::is_game_folder(&folder) {
            self.set_game_folder(folder);
        }
    }

    /// The project was written to `path`.
    pub fn saved(&mut self, path: PathBuf) {
        self.path = Some(path.clone());
        self.dirty = false;
        self.project_session_dirty = false;
        // The project's folder is its mod: staged writes land there and are written by the Save
        // (`.` for a bare project name, which is this working folder).
        crate::staged::set_root(Some(crate::package::validate::project_dir(&path)));
        // A saved project's folder is its mod: the particle editor writes its effect there.
        if let Some(dir) = self.project_dir() {
            self.particles.set_mod_dir(&dir);
        }
        let name = self.project.display_name.clone();
        self.settings.add_recent(&path, &name, settings::now_secs());
        self.settings_dirty = true;
        self.record_session();
        self.refresh_snapshots();
        self.notice = Some(Notice::Info("Project saved".to_string()));
    }

    /// The map that was opened in the editor: the session remembers it for the next start.
    pub fn map_opened(&mut self) {
        if self.terrain.has_map() {
            self.start_open = false;
        }
        self.record_session();
    }

    /// The session the shell restores at start: the project, its tab, its map and the camera.
    pub fn session(&self) -> settings::Session {
        self.settings.session.clone()
    }

    /// Record what is open and where the camera stands, when it changed.
    pub fn record_session(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let map = self
            .terrain
            .saved_path
            .clone()
            .or_else(|| self.terrain.map.as_ref().map(|map| map.source.clone()));
        let camera = self.terrain.map.as_ref().map(|_| {
            let camera = self.terrain.camera;
            settings::CameraView {
                target: camera.target,
                yaw: camera.yaw,
                pitch: camera.pitch,
                distance: camera.distance,
            }
        });
        let next = settings::Session {
            project: Some(path),
            tab: Some(self.tab.id().to_string()),
            map,
            camera,
        };
        if self.settings.session != next {
            self.settings.session = next;
            self.settings_dirty = true;
        }
    }

    /// Put the camera the session remembers back (after the map is open).
    pub fn restore_camera(&mut self, view: &settings::CameraView) {
        if self.terrain.map.is_none() {
            return;
        }
        let camera = &mut self.terrain.camera;
        camera.target = view.target;
        camera.yaw = view.yaw;
        camera.pitch = view.pitch;
        camera.distance = view.distance;
    }

    /// Whether a setting changed since the file was last written.
    pub fn settings_dirty(&self) -> bool {
        self.settings_dirty
    }

    /// Write the settings file when something changed: the session first (what is open and where
    /// the camera stands), then every setting. A project that only changed the tab or the selected
    /// item (no edit waiting for Save) has that bookkeeping written into its own file here
    /// (UX-22): the mod's content is never touched, only the `.sfedit`.
    pub fn persist_settings(&mut self) {
        self.record_session();
        if self.project_session_dirty && !self.dirty && !self.has_unsaved() {
            match self.path.clone() {
                Some(path) => match self.project.write_file(&path) {
                    Ok(()) => self.project_session_dirty = false,
                    Err(e) => {
                        self.project_session_dirty = false;
                        self.notice = Some(Notice::Error(format!("Project session: {e}")));
                    }
                },
                None => self.project_session_dirty = false,
            }
        }
        if !self.settings_dirty {
            return;
        }
        let Some(path) = self.settings_file.clone() else {
            self.settings_dirty = false;
            return;
        };
        match self.settings.clone().sanitised().save_to(&path) {
            Ok(()) => self.settings_dirty = false,
            Err(why) => {
                self.settings_dirty = false;
                self.notice = Some(Notice::Error(format!("Settings: {why}")));
            }
        }
    }

    /// Forget the editors' in-memory state after the mod folder's files were replaced by a
    /// restored snapshot: the tables, the entered tab, the map's journal and the project History
    /// (every stack it names is gone) are read again.
    pub fn reset_editors(&mut self) {
        self.data = DataState::new();
        self.data_tab = data_tab::DataTabState::default();
        self.catalog = CatalogState::new();
        self.entered = None;
        self.pending_focus = None;
        self.journal.forget();
        self.journal = Journal::new();
        self.history.forget();
        self.faction.ai = crate::faction::ai::AiDoc::default();
        self.spells_serial = None;
        self.pending_effect = None;
        self.pending_cutscene = None;
        self.repair_ask = None;
    }

    /// The autosave snapshots of the project's folder, newest first.
    pub fn refresh_snapshots(&mut self) {
        self.snapshots = self
            .project_dir()
            .map(|dir| settings::snapshots(&dir))
            .unwrap_or_default();
    }

    /// The shell could not do something; say so in the status bar.
    pub fn failed(&mut self, message: impl Into<String>) {
        self.notice = Some(Notice::Error(message.into()));
    }

    /// Take the actions of the last frame.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.actions)
    }

    /// The path the file dialog starts on: the project's own, or the never-saved project's
    /// proposal ([`Self::untitled_path`]).
    pub fn dialog_start(&self) -> PathBuf {
        if let Some(path) = &self.path {
            return path.clone();
        }
        self.untitled_path()
    }

    /// Where a never-saved project would be written: `<mods folder>\<mod id>\<mod id>.sfedit`
    /// when an install is known (a mod lives under the game's mods folder, never at its root),
    /// else `untitled.sfedit` in the working folder.
    pub fn untitled_path(&self) -> PathBuf {
        let id = self.project.mod_id.trim();
        if let Some(mods) = self.mods_dir() {
            if !id.is_empty() {
                return mods
                    .join(id)
                    .join(format!("{id}.{}", crate::project::EXTENSION));
            }
        }
        let dir = std::env::current_dir().unwrap_or_default();
        dir.join(format!("untitled.{}", crate::project::EXTENSION))
    }

    /// Open the open-dialog (a project).
    pub fn ask_open(&mut self) {
        self.dialog = Some(FileDialog {
            mode: Dialog::Open,
            path: self.dialog_start().display().to_string(),
            title: "Open project",
        });
    }

    /// Open the Load dialog (Ctrl+O): a project or a map, whichever is typed.
    pub fn ask_load(&mut self) {
        let start = match &self.path {
            Some(path) => path.clone(),
            None => self.map_dialog_start(),
        };
        self.dialog = Some(FileDialog {
            mode: Dialog::Load,
            path: start.display().to_string(),
            title: "Load a project or a map",
        });
    }

    /// Open the save-dialog.
    pub fn ask_save(&mut self) {
        self.dialog = Some(FileDialog {
            mode: Dialog::Save,
            path: self.dialog_start().display().to_string(),
            title: "Save project as",
        });
    }

    /// Pre-fill the open dialog (a scripted run opens a named project).
    pub fn ask_open_at(&mut self, path: impl Into<String>) {
        self.dialog = Some(FileDialog {
            mode: Dialog::Open,
            path: path.into(),
            title: "Open project",
        });
    }

    /// Pre-fill the save dialog (a scripted run writes a named project).
    pub fn ask_save_at(&mut self, path: impl Into<String>) {
        self.dialog = Some(FileDialog {
            mode: Dialog::Save,
            path: path.into(),
            title: "Save project as",
        });
    }

    /// Close the dialog and return what its OK button would ask for (a scripted run presses it
    /// through here, so the two cannot disagree).
    pub fn confirm_dialog(&mut self) -> Option<Action> {
        let dialog = self.dialog.take()?;
        let path = dialog.chosen_path()?;
        Some(match dialog.mode {
            Dialog::Open => Action::OpenPath(path),
            Dialog::Save => Action::SavePath(path),
            Dialog::OpenMap => Action::OpenMapPath(path),
            // One button, two kinds of file: a `.map` opens in the map, anything else as a
            // project.
            Dialog::Load => match path.extension().and_then(|e| e.to_str()) {
                Some(extension) if extension.eq_ignore_ascii_case("map") => {
                    Action::OpenMapPath(path)
                }
                _ => Action::OpenPath(path),
            },
            Dialog::UndeadFolder => Action::UndeadExampleFolder(path),
        })
    }

    /// Open the map dialog (File → Open map…).
    pub fn ask_open_map(&mut self) {
        self.dialog = Some(FileDialog {
            mode: Dialog::OpenMap,
            path: self.map_dialog_start().display().to_string(),
            title: "Open map",
        });
    }

    /// The Undead example's folder ask (the start page's and the Factions page's "Open the
    /// Undead example"): the editor's own modal, so a scripted run can answer it like a
    /// person's click. The field starts at a folder beside the editor's working directory.
    pub fn ask_undead_example(&mut self) {
        let start = std::env::current_dir()
            .unwrap_or_default()
            .join("undead-example");
        self.dialog = Some(FileDialog {
            mode: Dialog::UndeadFolder,
            path: start.display().to_string(),
            title: "Open the Undead example",
        });
    }

    /// Pre-fill the Undead example's folder ask (a scripted run names the folder).
    pub fn ask_undead_example_at(&mut self, dir: impl Into<String>) {
        self.dialog = Some(FileDialog {
            mode: Dialog::UndeadFolder,
            path: dir.into(),
            title: "Open the Undead example",
        });
    }

    /// Pre-fill the map dialog (a scripted run opens a named map).
    pub fn ask_open_map_at(&mut self, path: impl Into<String>) {
        self.dialog = Some(FileDialog {
            mode: Dialog::OpenMap,
            path: path.into(),
            title: "Open map",
        });
    }

    /// Whether the Undead example's folder ask is up (the probe that proves a click on the
    /// start page's "Open the Undead example" opened it, GAMEDATA-UNDEAD item 4's acceptance).
    pub fn undead_dialog(&self) -> bool {
        matches!(
            self.dialog,
            Some(FileDialog {
                mode: Dialog::UndeadFolder,
                ..
            })
        )
    }

    /// Where the load/map dialog starts: the install's own `map/campaign` when the editor knows
    /// the install, else the working directory.
    pub fn map_dialog_start(&self) -> PathBuf {
        if let Some(install) = &self.terrain.install {
            let maps = install.join("map");
            let greyfell = maps.join("campaign").join("000_Greyfell.map");
            // The maps may live only in the install's `map.ofpak` (read by name on open).
            if maps.is_dir() || crate::platform::resolve_map_file(&greyfell, install).is_some() {
                return greyfell;
            }
        }
        std::env::current_dir().unwrap_or_default().join("map.map")
    }

    /// The file dialog's window, when one is up.
    fn file_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.clone() else {
            return;
        };
        let mut confirm = false;
        let mut cancel = false;
        // A map pick lists the mod's maps first (its own and the ones it overrides): the project's
        // folder is the mod, and its `maps/` and `map/` trees are what it ships.
        let mod_maps = if matches!(dialog.mode, Dialog::OpenMap | Dialog::Load) {
            self.project_dir()
                .map(|dir| crate::modmaps::list(&dir))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut picked_map: Option<PathBuf> = None;
        // A modal, not a plain window (EDAUD-51): the backdrop eats the rail's and the editors'
        // clicks while a file is being chosen.
        let modal = egui::Modal::new(egui::Id::unique("file-dialog")).show(ctx, |ui| {
            ui.set_width(500.0);
            ui.strong(dialog.title);
            ui.add_space(4.0);
            if !mod_maps.is_empty() {
                ui.label(
                    egui::RichText::new(format!("Your mod's maps ({})", mod_maps.len())).strong(),
                );
                ui.label(
                    egui::RichText::new(
                        "The maps this mod ships or overrides. A click puts one in the field.",
                    )
                    .small()
                    .weak(),
                );
                egui::ScrollArea::vertical()
                    .id_salt("file-dialog-mod-maps")
                    .max_height(140.0)
                    .show(ui, |ui| {
                        for map in &mod_maps {
                            let label = if map.overrides {
                                format!("{}  (overrides the game's)", map.relative)
                            } else {
                                format!("{}  (the mod's)", map.relative)
                            };
                            if ui.selectable_label(false, label).clicked() {
                                picked_map = Some(map.path.clone());
                            }
                        }
                    });
                ui.separator();
            }
            ui.label(match dialog.mode {
                Dialog::OpenMap => "Map file (.map)",
                Dialog::Open | Dialog::Save => "Project file (.sfedit)",
                Dialog::Load => "A project (.sfedit) or a map (.map)",
                Dialog::UndeadFolder => "The empty folder to build the example into",
            });
            let path = self.dialog.as_mut().map(|d| &mut d.path);
            let response = match path {
                Some(path) => ui.add(
                    crate::ui::widgets::line_edit(path)
                        .desired_width(460.0)
                        .hint_text(match dialog.mode {
                            Dialog::UndeadFolder => "path/to/mod-folder",
                            _ => "path/to/project.sfedit",
                        }),
                ),
                None => return,
            };
            let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.horizontal(|ui| {
                if crate::ui::widgets::browse_button(
                    ui,
                    "Browse...",
                    "Open the system's file dialog",
                )
                .clicked()
                {
                    use crate::ui::dialog::{browse, Pick, MAPS, PROJECTS};
                    let pick = match dialog.mode {
                        Dialog::OpenMap => Pick::File(MAPS),
                        Dialog::Save => Pick::Save(PROJECTS),
                        Dialog::Open | Dialog::Load => Pick::File(PROJECTS),
                        // A folder ask opens the system's folder dialog (GAMEDATA-UNDEAD item 3).
                        Dialog::UndeadFolder => Pick::Folder,
                    };
                    if let Some(entry) = self.dialog.as_mut() {
                        if let Some(chosen) = browse(pick, &entry.path) {
                            entry.path = chosen;
                        }
                    }
                }
                if ui.button("OK").clicked() || entered {
                    confirm = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if let Some(path) = picked_map {
            if let Some(entry) = self.dialog.as_mut() {
                entry.path = path.display().to_string();
            }
        }
        // Esc (and a click on the backdrop) is Cancel.
        if modal.should_close() {
            cancel = true;
        }
        if cancel {
            self.dialog = None;
            return;
        }
        if confirm {
            match self.confirm_dialog() {
                Some(action) => self.act(action),
                None => self.failed("no file chosen"),
            }
        }
    }

    /// The status bar's project line: the file's name (its folder is on the hover), or "untitled".
    pub fn project_line(&self) -> String {
        let name = self
            .path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "(no file yet)".to_string());
        let dirty = self.dirty_items();
        format!(
            "{}  ·  mod {} v{}  ·  {}  ·  {} content file{}",
            name,
            self.project.mod_id,
            self.project.version,
            if !dirty.is_empty() {
                format!("unsaved: {}", dirty.join(", "))
            } else if self.never_saved() {
                "not saved yet".to_string()
            } else {
                "saved".to_string()
            },
            self.project.content.len(),
            crate::ui::widgets::plural_suffix(self.project.content.len())
        )
    }

    /// Draw one frame and collect what the user asked for.
    pub fn ui(&mut self, ctx: &egui::Context) {
        style::apply(ctx);
        self.apply_ui_scale(ctx);
        self.prepare_tab();
        if !self.job_lines().is_empty() {
            // The window sleeps without input; a load's end must show by itself.
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.follow_terrain_notice();
        self.watch_map();
        self.follow_notice();
        // The project's AI section follows the project folder, so the Problems checklist reads
        // it before the Factions tab was ever opened (the same folder is a no-op).
        let project = self.project_dir();
        self.faction.ai.set_dir(project.as_deref());
        self.follow_edits();
        self.autosave_tick();
        self.refresh_problems(std::time::Instant::now());
        self.follow_check_notice();
        // A running Check mod's result is applied when its thread has ended (EDAUD-46).
        let original_check = self.settings.original_check;
        self.follow_check(original_check);
        self.follow_original_check();
        // The Map tab's object library re-read (the monument repair wrote the mod's
        // sql_object.lua) applies when its thread has ended (FACTION-01-6).
        self.follow_map_library();
        // The Undead example's build opens the project it wrote when its thread has ended
        // (GAMEDATA-UNDEAD item 3).
        self.follow_undead_example();
        ctx.root_ui(|root| {
            self.title_bar(root);
            self.status_bar(root);
            self.rail_bar(root);
            self.dock_bar(root);
            if self.tab == Tab::Map && !self.start_open {
                self.map_bars(root);
            }
            self.centre(root);
        });
        // A click inside this frame may have committed an edit: the dock below and the next frame
        // see it as the same step.
        self.follow_edits();
        // A spell cue's Show in Effects asks for the Effects tab once the frame that drew the
        // click is over (UX-16).
        self.follow_spell_effect();
        self.faction_wizard(ctx);
        self.media_window(ctx);
        self.play_menu_popup(ctx);
        self.original_window(ctx);
        self.file_dialog(ctx);
        self.new_project_dialog(ctx);
        self.new_map_window(ctx);
        self.palette_window(ctx);
        self.overlay_window(ctx);
        self.guard_window(ctx);
        self.repair_window(ctx);
        // The registry's keys go last: an editor's own handler (the script editor's Ctrl+S, the
        // map's Escape, a text field's undo) has already consumed what it owns, so a bound chord
        // only runs where nothing closer wanted it — and a rebound key still reaches its command.
        self.keyboard(ctx);
        shortcuts::record_focus(ctx);
    }

    /// The keyboard: the registry's chords (UX-05). The palette owns the keys while it is up, and
    /// the overlay owns them while it waits for a new one, so neither fights the field it draws.
    fn keyboard(&mut self, ctx: &egui::Context) {
        if self.palette.open || self.overlay.listening.is_some() {
            return;
        }
        let found = self
            .shortcuts
            .take_command_if(ctx, |command| self.keyboard_accepts(command));
        if let Some(command) = found {
            self.run_command(command);
        }
    }

    /// Whether a bound command may run from the keyboard on the tab on show (EDAUD-29): a
    /// section-scoped command answers only where the section has the action and not while its
    /// handler already owns the key.
    fn keyboard_accepts(&self, command: &'static Command) -> bool {
        if self.command_why(command).is_some() {
            return false;
        }
        // The Map tab's placement handler owns Del and Ctrl+D (with the same text-field rule),
        // so the registry must not act a second time on the same press.
        !(self.tab == Tab::Map && matches!(command.run, Do::Delete | Do::Duplicate))
    }

    /// Draw the command palette / Go to anything, and carry out what it asks.
    fn palette_window(&mut self, ctx: &egui::Context) {
        if !self.palette.open {
            return;
        }
        if self.palette.mode == palette::Mode::GoTo {
            self.ensure_corpus();
        }
        // The corpus is swapped out so the window can borrow the palette mutably beside it.
        let corpus = std::mem::take(&mut self.corpus);
        let answer = palette::window(ctx, &mut self.palette, &corpus, &self.shortcuts);
        self.corpus = corpus;
        match answer {
            Some(palette::Answer::Run(id)) => {
                if let Some(command) = commands::by_id(id) {
                    self.run_command(command);
                }
            }
            Some(palette::Answer::Go(target)) => self.go_to(target),
            Some(palette::Answer::Close) => self.palette.close(),
            None => {}
        }
    }

    /// Draw the F1 overlay and write the settings when a key was rebound.
    fn overlay_window(&mut self, ctx: &egui::Context) {
        if !self.overlay.open {
            return;
        }
        let action = shortcuts::overlay(ctx, &mut self.overlay, &mut self.shortcuts);
        if action == shortcuts::Action::Changed {
            self.save_keys();
        }
    }

    /// Drain the editors' History hooks into the project history (UX-06). One edit, one step; a
    /// table document that was replaced under the editor forgets its steps with it.
    fn follow_edits(&mut self) {
        for step in self.terrain.steps.take() {
            self.history.record(step.owner(), step.name());
        }
        for step in self.place.steps.take() {
            self.history.record(step.owner(), step.name());
        }
        // A new cutscene clears the authoring stacks; its earlier steps would route into them.
        let cinematic = self.cinematic.creation_serial();
        if cinematic != self.cinematic_serial {
            self.history.forget_where(|owner| owner == Owner::Cutscene);
            self.cinematic_serial = cinematic;
        }
        for step in self.cinematic.take_steps() {
            self.history.record(step.owner(), step.name());
        }
        let serial = self
            .data
            .dbedit
            .doc
            .as_ref()
            .map(crate::dbedit::model::TableDoc::serial);
        if serial != self.doc_serial {
            self.history.forget_data();
            self.doc_serial = serial;
        }
        if let Some(doc) = self.data.dbedit.doc.as_mut() {
            for step in doc.take_steps() {
                self.history.record(step.owner(), step.name());
            }
        }
        for step in self.faction.ai.take_steps() {
            self.history.record(step.owner(), step.name());
        }
        // The campaign editor keeps one stack of its own (quest book, text drafts, a dialog
        // patch); a reloaded campaign has none of its earlier steps.
        let campaign = self.campaign.load_serial();
        if campaign != self.campaign_serial {
            self.history.forget_where(|owner| owner == Owner::Campaign);
            self.campaign_serial = campaign;
        }
        for step in self.campaign.take_steps() {
            self.history.record(step.owner(), step.name());
        }
        // The spell editor's own document (chunk 2002): its steps are Owner::Spells, so undo
        // routes them to the spell state rather than the Game data document. A reloaded spell
        // document forgets its old steps.
        let spells = self.data.spells_mut();
        let spells_serial = spells.serial();
        if spells_serial != self.spells_serial {
            self.history.forget_where(|owner| owner == Owner::Spells);
            self.spells_serial = spells_serial;
        }
        for step in spells.take_steps() {
            self.history.record(step.owner(), step.name());
        }
        // The script editor keeps one buffer: opening another script (or overriding one) starts a
        // new one, and the earlier Scripts steps would route into a buffer that is gone (UX-19).
        let script = self.script.load_serial();
        if script != self.script_serial {
            self.history.forget_scripts();
            self.script_serial = script;
        }
        for step in self.script.take_steps() {
            self.history.record(step.owner(), step.name());
        }
        for step in self.particles.take_steps() {
            self.history.record(step.owner(), step.name());
        }
        // The saved-game quest book's applied edits (EDAUD-02); a re-opened save resets its
        // book, so its earlier steps would route into a save that is gone.
        let savequest_open = self.savequest.save_serial();
        if savequest_open != self.savequest_serial {
            self.history.forget_where(|owner| owner == Owner::SaveGame);
            self.savequest_serial = savequest_open;
        }
        for step in self.savequest.take_steps() {
            self.history.record(step.owner(), step.name());
        }
        // The Assets hub's licence writes (EDAUD-06): a re-read of the same mod folder keeps
        // their stacks, and a real folder change drops both the stacks and these steps with it.
        let folder = self.assets.folder_serial();
        if folder != self.assets_folder_serial {
            self.history.forget_where(|owner| owner == Owner::Assets);
            self.assets_folder_serial = folder;
        }
        for step in self.assets.take_steps() {
            self.history.record(step.owner(), step.name());
        }
    }

    /// A spell cue's **Show in Effects**: copy the effect into the Effects editor and show it
    /// there. The request is taken once, whichever of the two spell views (the rail item or the
    /// Game data chip) set it.
    fn follow_spell_effect(&mut self) {
        let Some(name) = self.data.spells_mut().take_effect_request() else {
            return;
        };
        self.particles.forget_lost_read();
        self.pending_effect = Some(name.clone());
        self.select_tab(Tab::Particles);
        self.notice = Some(Notice::Info(format!(
            "Showing the effect '{name}' in the Effects editor (as a copy)"
        )));
    }

    /// Feed the Problems service (UX-04) from every source that can answer this frame.
    ///
    /// The package rows come from `Check mod` ([`Editor::set_check`]: it reads the folder from
    /// disk). Everything else is live: the open map's lint re-runs shortly after the map changes,
    /// the open script's syntax rows follow its idle check, the campaign editor's quest and map
    /// flow rows follow its book, and the faction checklist follows the table document. The delay
    /// keeps a brush stroke or a dragged number from re-checking on every frame (three lanes'
    /// worth of edits per second).
    pub fn refresh_problems(&mut self, now: std::time::Instant) {
        self.refresh_map_problems(now);
        self.refresh_script_problems();
        self.refresh_quest_problems();
        self.refresh_faction_problems(now);
        self.refresh_effect_problems();
        self.refresh_asset_problems();
    }

    /// The Effects check (EDAUD-33): the mod's effect scripts and the open effect's save
    /// validation; the adapter is [`crate::particles::ParticlesState::problems`].
    fn refresh_effect_problems(&mut self) {
        self.particles.refresh_mod();
        if self.particles.is_loaded() || self.particles.has_document() {
            let rows = self.particles.problems();
            self.problems.set(Source::Effect, rows);
        } else {
            self.problems.clear(Source::Effect);
        }
    }

    /// The Assets hub and Import check (EDAUD-33): mod files without a recorded licence, the
    /// queue's missing licences and the last imports' refusals and warnings.
    fn refresh_asset_problems(&mut self) {
        if self.project_dir().is_none() {
            self.problems.clear(Source::Asset);
            return;
        }
        let mut rows = crate::assets::problems(&self.assets);
        rows.extend(self.import.problems());
        if self.assets.has_catalogue() || !rows.is_empty() {
            self.problems.set(Source::Asset, rows);
        } else {
            self.problems.clear(Source::Asset);
        }
    }

    /// The open map's lint, live: a changed map is linted again once [`LIVE_DELAY_MS`] has passed
    /// without another change; a map that was never linted has no rows.
    fn refresh_map_problems(&mut self, now: std::time::Instant) {
        let delay = std::time::Duration::from_millis(LIVE_DELAY_MS);
        if !self.terrain.has_map() {
            if !self.problems.rows_of(Source::Map).is_empty()
                || self.problems.is_checked(Source::Map)
            {
                self.problems.clear(Source::Map);
            }
            self.problems_feed.map_synced = false;
            self.problems_feed.map_due = None;
            return;
        }
        if self.terrain.lint_stale {
            let due = match self.problems_feed.map_due {
                Some(due) => due,
                None => {
                    let due = now + delay;
                    self.problems_feed.map_due = Some(due);
                    due
                }
            };
            if now >= due {
                self.terrain.run_lint();
                self.problems_feed.map_due = None;
                self.problems_feed.map_synced = false;
            }
        }
        if !self.problems_feed.map_synced {
            if let Some(report) = self.terrain.lint.as_ref() {
                self.problems
                    .set(Source::Map, crate::terrain::lint::problems(report));
                self.problems_feed.map_synced = true;
            }
        }
    }

    /// The open map changed: its history stacks are gone, so its steps go too.
    pub fn forget_map_history(&mut self) {
        self.history.forget_map();
        self.terrain.steps.take();
        self.place.steps.take();
    }

    /// The zoom the platform gave this run changes, so the interface scale is applied again.
    pub fn set_base_zoom(&mut self, zoom: f32) {
        self.base_zoom = zoom;
        self.applied_scale = 0.0;
    }

    /// Make every control and text the size the settings ask for. The platform's own scale is
    /// kept (`base_zoom`); the interface scale multiplies it, and a physical-pixel capture's
    /// one-point-per-pixel base is preserved.
    fn apply_ui_scale(&mut self, ctx: &egui::Context) {
        let want = self
            .settings
            .ui_scale
            .clamp(settings::SCALE_MIN, settings::SCALE_MAX);
        if (self.applied_scale - want).abs() > 1e-4 {
            ctx.set_zoom_factor((self.base_zoom * want).clamp(0.2, 4.0));
            self.applied_scale = want;
        }
    }

    /// The autosave timer: once per interval, while the project has unsaved edits and a folder,
    /// the shell writes a snapshot. The store's policy is the interval and the switch.
    fn autosave_tick(&mut self) {
        if !self.settings.autosave.enabled {
            return;
        }
        if self.autosave_at.elapsed() < self.settings.autosave.interval() {
            return;
        }
        self.autosave_at = std::time::Instant::now();
        if self.project_dir().is_none() || !self.has_unsaved() {
            return;
        }
        self.act(Action::Autosave);
    }

    /// The New-project dialog.
    fn new_project_dialog(&mut self, ctx: &egui::Context) {
        let Some(state) = self.new_project.as_mut() else {
            return;
        };
        match start::dialog(ctx, state) {
            Some(start::DialogAction::Create(request)) => {
                self.pending_project = self.new_project.take();
                self.act(Action::CreateProject(request));
            }
            Some(start::DialogAction::Cancel) => self.new_project = None,
            None => {}
        }
    }

    /// The Settings tab: the game and mod folder, interface scale, language, keyboard shortcuts,
    /// autosave and its snapshots, startup and the recent list, drawn in the main area.
    fn draw_settings_tab(&mut self, ui: &mut egui::Ui) {
        let install = self.install_dir();
        let install_reads = install
            .as_deref()
            .is_some_and(crate::ui::first_run::is_game_folder);
        let project_dir = self.project_dir();
        let project_file = self.path.clone();
        let snapshots = std::mem::take(&mut self.snapshots);
        let note = self.snapshot_note.clone();
        let view = settings::TabView {
            install: install.as_deref(),
            project_dir: project_dir.as_deref(),
            project_file: project_file.as_deref(),
            snapshots: &snapshots,
            note: note.as_deref(),
            install_reads,
            bindings: &self.shortcuts,
        };
        let mut state = std::mem::take(&mut self.settings_state);
        let response = settings::panel(
            ui,
            &mut self.settings,
            self.settings_file.as_deref(),
            &mut state,
            &view,
        );
        self.snapshots = snapshots;
        if state.page.id() != self.settings.settings_page {
            self.settings.settings_page = state.page.id().to_string();
            self.settings_dirty = true;
        }
        self.settings_state = state;
        if response.changed {
            self.settings_dirty = true;
            self.apply_language();
        }
        if let Some(action) = response.action {
            self.settings_action(action, install.as_deref());
        }
    }

    /// Carry out the one action the Settings tab asked for this frame.
    fn settings_action(&mut self, action: settings::Action, install: Option<&Path>) {
        match action {
            settings::Action::ChooseGameFolder => {
                let current = install
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                if let Some(chosen) =
                    crate::ui::dialog::browse(crate::ui::dialog::Pick::Folder, &current)
                {
                    self.act(Action::SetGameFolder(PathBuf::from(chosen)));
                }
            }
            settings::Action::NewProject => self.open_new_project(Template::Blank),
            settings::Action::OpenProject => self.act(Action::OpenProject),
            settings::Action::SaveAs => self.act(Action::SaveProjectAs),
            settings::Action::ShowStartPage => self.show_start_page(),
            settings::Action::AutosaveNow => self.act(Action::Autosave),
            settings::Action::RestoreSnapshot(dir) => self.act(Action::RestoreSnapshot(dir)),
            settings::Action::ClearRecent => {
                self.settings.recent.clear();
                self.settings_dirty = true;
                self.snapshot_note = Some("The recent list was cleared.".to_string());
            }
            settings::Action::Rebind(id) => {
                self.overlay.listening = Some(id);
                self.overlay.open = true;
                self.overlay.message = None;
            }
            settings::Action::ResetKey(id) => {
                self.shortcuts.reset(id);
                self.save_keys();
            }
            settings::Action::ResetKeys => {
                self.shortcuts.reset_all();
                self.save_keys();
            }
        }
    }

    /// The open script's syntax rows: the Scripts tab's own idle check is the feeder. An untitled,
    /// empty buffer is not a script yet, so it reports nothing (and counts as unchecked). A game
    /// script is read-only, so its syntax errors are notes, not errors: they are not the mod's
    /// and cannot be fixed here (EDAUD-31).
    fn refresh_script_problems(&mut self) {
        // The mod's other scripts, checked in the background (EDAUD-32): a rescan or a save
        // bumps the serial, and a new scan runs on the worker thread. The results replace the
        // whole scanned set, so a file that no longer has the problem loses its row.
        if self.script.scan_serial() != self.problems_feed.script_scan_serial
            && !self.script.files.is_empty()
            && self.project_dir().is_some()
        {
            self.problems_feed.script_scan_serial = self.script.scan_serial();
            self.script.start_scan();
        }
        self.script.poll_scan();
        let open_path = self.script.buffer.path().map(std::path::Path::to_path_buf);
        let mut rows = Vec::new();
        for file in self.script.scan_rows() {
            if open_path.as_deref() == Some(file.path.as_path()) {
                continue;
            }
            rows.extend(crate::script::check::problems(
                &file.label,
                Some(&file.path),
                &file.problems,
            ));
        }
        if self.script.buffer.path().is_none() && self.script.buffer.text().is_empty() {
            if rows.is_empty() {
                self.problems.clear(Source::Script);
            } else {
                self.problems.set(Source::Script, rows);
            }
            return;
        }
        // The open buffer's own rows stay live (its idle check); a game script's rows are
        // notes, since the modder cannot fix the game's file (EDAUD-31).
        let mut own = crate::script::check::problems(
            &self.script.buffer.file_name(),
            self.script.buffer.path(),
            &self.script.problems,
        );
        if self.script.readonly {
            for row in &mut own {
                row.severity = crate::ui::problems::Severity::Info;
                row.message = format!("game script (read-only): {}", row.message);
            }
        }
        rows.extend(own);
        self.problems.set(Source::Script, rows);
    }

    /// The campaign editor's quest and map-flow rows, when a campaign is loaded.
    fn refresh_quest_problems(&mut self) {
        if !self.campaign.is_loaded() {
            self.problems.clear(Source::Quest);
            return;
        }
        let rows = self.campaign.problems();
        self.problems.set(Source::Quest, rows);
    }

    /// The faction checklist over the table document: re-evaluated shortly after the document
    /// changes (the rows are read through [`crate::faction::RuleSet`]).
    fn refresh_faction_problems(&mut self, now: std::time::Instant) {
        let delay = std::time::Duration::from_millis(LIVE_DELAY_MS);
        let Some(doc) = self.data.dbedit.doc.as_ref() else {
            if self.problems.is_checked(Source::Faction) {
                self.problems.clear(Source::Faction);
            }
            self.problems_feed.faction_rev = None;
            return;
        };
        // The table document and the project's AI section both feed the checklist.
        let revision = (doc.revision(), self.faction.ai.serial());
        if self.problems_feed.faction_rev != Some(revision) {
            self.problems_feed.faction_rev = Some(revision);
            self.problems_feed.faction_due = Some(now + delay);
        }
        let Some(due) = self.problems_feed.faction_due else {
            return;
        };
        if now < due {
            return;
        }
        self.problems_feed.faction_due = None;
        let rows = match self.data.dbedit.doc.as_ref() {
            Some(doc) => {
                // The same evaluations the faction editor's completeness column reads (one
                // cache, no second rule run): `faction::rules::Facts`.
                let revision = doc.revision();
                self.faction.facts.set_ai(&self.faction.ai);
                self.faction.facts.problems(doc, revision)
            }
            None => Vec::new(),
        };
        self.problems.set(Source::Faction, rows);
    }

    /// Carry out a Problems row's **Go**: open the editor the row points at.
    pub fn go_to_problem(&mut self, jump: &Jump) {
        match jump {
            Jump::Cell { x, y } => {
                if !self.terrain.has_map() {
                    self.off("open the map to go to this cell");
                    return;
                }
                self.select_tab(Tab::Map);
                self.terrain.look_at(*x, *y);
                self.notice = Some(Notice::Info(format!("Showing cell ({x}, {y}) on the map")));
            }
            Jump::Row { chunk, key } => {
                if *chunk == crate::faction::model::RACES {
                    // A faction check's row opens the faction editor on its race (UX-11).
                    if let Ok(race) = u8::try_from(*key) {
                        self.select_tab(Tab::Factions);
                        self.prepare_tab();
                        let revision = self.data.dbedit.revision();
                        if let Some(doc) = self.data.dbedit.doc.as_ref() {
                            self.faction.ensure_selection(doc, revision);
                        }
                        self.faction.select_race(race);
                        self.notice = Some(Notice::Info(format!(
                            "Showing race {race} in the faction editor"
                        )));
                    }
                    return;
                }
                self.select_tab(Tab::Data);
                use crate::dbedit::details::KindTables;
                // A table the catalogue lists opens there; any other only All tables shows.
                let listed = crate::catalog::kinds::Kind::ALL
                    .into_iter()
                    .find(|kind| kind.chunk() == *chunk)
                    .zip(u16::try_from(*key).ok());
                let shown = match listed {
                    Some((kind, id)) => {
                        self.data_tab.family = data_tab::Family::Data;
                        self.data.select(kind, id).is_ok()
                    }
                    None => {
                        self.data_tab.family = data_tab::Family::AllTables;
                        self.data.dbedit.go_to_row(*chunk, *key)
                    }
                };
                if shown {
                    self.notice = Some(Notice::Info(format!("Showing row {key} of table {chunk}")));
                } else {
                    self.off("this row's table is not in the loaded game data");
                }
            }
            Jump::Quest { platform, id } => {
                self.select_tab(Tab::Campaign);
                if self.campaign.go_to_quest(*platform, *id) {
                    self.notice = Some(Notice::Info(format!("Showing quest {id}")));
                } else {
                    self.off("load the campaign to open this quest");
                }
            }
            Jump::CampaignMap { platform } => {
                self.select_tab(Tab::Campaign);
                if self.campaign.select_flow_map(*platform) {
                    self.notice = Some(Notice::Info(format!("Showing map {platform}")));
                } else {
                    self.off("load the campaign to open this map");
                }
            }
            Jump::Line { path, line } => {
                self.select_tab(Tab::Scripts);
                // The finding's script is often the one already open (the live syntax check):
                // re-opening it would be refused while the buffer is dirty, and the line is
                // reachable in the open buffer anyway (UX-22).
                let open = self.script.buffer.path() == Some(path.as_path());
                if !open && !self.script.open(path) {
                    self.off("save the open script before opening another");
                    return;
                }
                self.script.mode = crate::script::blocks::Mode::Code;
                if self.script.go_to_line(*line) {
                    self.notice = Some(Notice::Info(format!(
                        "Showing line {line} of {}",
                        self.script.buffer.file_name()
                    )));
                }
            }
            Jump::MapFile(path) => {
                self.act(Action::OpenMapPath(path.clone()));
            }
            Jump::Effect { name } => {
                self.select_tab(Tab::Particles);
                self.prepare_tab();
                if let Some(name) = name {
                    let current = self
                        .particles
                        .document()
                        .is_some_and(|doc| doc.name == *name);
                    if !current && !self.particles.has_unsaved() {
                        // The copy waits for the library's read (apply_pending_effect); the
                        // read is started by the tab's own load when the frame draws it.
                        self.particles.forget_lost_read();
                        self.pending_effect = Some(name.clone());
                    }
                }
                self.notice = Some(Notice::Info("Showing the Effects editor".to_string()));
            }
            Jump::Asset { name, import } => {
                if *import {
                    self.open_assets_page(crate::assets::Page::Import);
                    self.notice = Some(Notice::Info("Showing the Import page".to_string()));
                } else {
                    self.open_assets_page(crate::assets::Page::Browse);
                    if let Some(name) = name {
                        self.assets.jump_to_asset(name);
                    }
                    self.notice = Some(Notice::Info("Showing the Assets hub".to_string()));
                }
            }
        }
    }

    /// Carry out a Problems row's **Fix**: the app names it, the shell does it (it owns the file
    /// writes and re-runs the check afterwards).
    pub fn apply_fix(&mut self, fix: crate::ui::problems::Fix) {
        self.act(Action::ApplyFix(fix));
    }

    /// The FACTION-01-6 repair's plan, before anything is touched: the move (every race of the
    /// mod whose monument stands on the legacy kind) and the mod's maps that place it. The plan
    /// reads every map, so a map that cannot be read or written refuses here, before anything
    /// is staged.
    pub fn plan_monument_repair(
        &self,
        race: u8,
    ) -> Result<crate::faction::repair::RepairPlan, String> {
        let Some(dir) = self.project_dir() else {
            return Err(
                "Save the project first: the repair writes the mod's maps, its sql_object.lua \
                 and its data together"
                    .to_string(),
            );
        };
        let Some(doc) = self.data.dbedit.doc.as_ref() else {
            return Err("no database is loaded".to_string());
        };
        crate::faction::repair::plan(doc, &dir, race)
    }

    /// Ask for the repair's confirmation (FACTION-01-6): the modal names the move and the maps
    /// and says that maps and data are written together — Undo does not cover it.
    pub fn ask_monument_repair(&mut self, race: u8) {
        match self.plan_monument_repair(race) {
            Ok(plan) => {
                self.repair_ask = Some(MonumentRepairAsk { race, plan });
            }
            Err(e) => self.failed(e),
        }
    }

    /// The confirmation's action, when the question is up.
    pub fn confirm_monument_repair(&mut self) -> Option<Action> {
        self.repair_ask
            .take()
            .map(|ask| Action::MonumentRepairConfirm { race: ask.race })
    }

    /// Carry the repair out (the confirmation's answer): one operation — the maps, the mod's
    /// `sql_object.lua` and the data are staged and swapped in together, so a failure leaves
    /// every file byte-identical, and nothing waits for Save afterwards. The plan is taken
    /// again (nothing can have changed it under the modal), so a stale confirmation still
    /// refuses on the files' own state.
    pub fn run_monument_repair(&mut self, race: u8) -> Result<Vec<String>, String> {
        let plan = self.plan_monument_repair(race)?;
        let Some(dir) = self.project_dir() else {
            return Err(
                "Save the project first: the repair writes the mod's maps, its sql_object.lua \
                 and its data together"
                    .to_string(),
            );
        };
        let Some(mut doc) = self.data.dbedit.take_doc() else {
            return Err("no database is loaded".to_string());
        };
        let result = crate::faction::repair::run(&mut doc, &dir, &plan);
        self.data.dbedit.put_doc(doc);
        let lines = result?;
        self.data.dbedit.bump();
        Ok(lines)
    }

    /// The path of the map the Map tab holds open, when one is: the repair never writes a map
    /// file under an open copy of it.
    pub fn open_map_path(&self) -> Option<std::path::PathBuf> {
        self.terrain.map.as_ref().map(|map| map.source.clone())
    }

    /// The sound and video window (the project chip's Sound and video entry).
    fn media_window(&mut self, ctx: &egui::Context) {
        let install = self.install_dir();
        let mod_dir = self.project_dir();
        // A Listen button in another panel (the cinematic speech picker): play it through the
        // media window's voice, without opening the window.
        if let Some(name) = self.cinematic.take_listen() {
            self.media
                .ensure_library(install.as_deref(), mod_dir.as_deref());
            self.media.play_sound(&name);
        }
        self.media
            .window(ctx, install.as_deref(), mod_dir.as_deref());
    }

    /// The "Export for the original SpellForce" window.
    fn original_window(&mut self, ctx: &egui::Context) {
        if !self.original.open {
            return;
        }
        let install = self.install_dir();
        let mod_dir = self.project_dir();
        let unsaved = self.has_unsaved();
        let response = self.original.window(
            ctx,
            &crate::original::Project {
                mod_dir: mod_dir.as_deref(),
                unsaved,
                install: install.as_deref(),
            },
            self.settings.original_check,
        );
        if let Some(on) = response.check {
            self.set_original_check(on);
        }
    }

    /// Turn Check mod's "Works in the original?" on (and check at once when a project is saved)
    /// or off (its findings leave the list).
    pub fn set_original_check(&mut self, on: bool) {
        if self.settings.original_check == on {
            return;
        }
        self.settings.original_check = on;
        self.settings_dirty = true;
        if !on {
            self.problems.clear(Source::Original);
        } else if self.project_dir().is_some() {
            self.dock.tab = dock::DockTab::Problems;
            self.act(Action::CheckMod);
        }
    }

    /// Point an editor at the project the first time its tab is shown: the Data tab at the
    /// install's database and the mod folder, the catalogue at the install (its icons), the
    /// import manager at the project, the script editor at the project's script folders. Done
    /// once per entry, so a choice the user makes inside the tab is kept.
    pub(crate) fn prepare_tab(&mut self) {
        self.follow_loads();
        if self.start_open {
            // The start page stands in for the workspace: no tab's data is entered behind it.
            return;
        }
        // An old run asks for the import panel by its flag (`--section Import`): the panel is the
        // Assets hub's Import page now (UX-20).
        if self.import_open {
            self.import_open = false;
            self.open_assets_page(crate::assets::Page::Import);
        }
        // The UI layout tool moved into the Assets hub. A scripted run that opened it from the
        // Project tab (`layout:open`, the old capture steps) is taken to its page.
        if self.tab == Tab::ModSettings && self.uilayout.force_open() == Some(true) {
            self.open_assets_page(crate::assets::Page::Layouts);
        }
        if self.entered != Some(self.tab) {
            self.entered = Some(self.tab);
            self.enter_tab();
        }
        // A rail item's view (Factions, Spells, an Assets page) waits for the database the entry
        // just loaded.
        self.apply_pending_focus();
        // A project's saved selection waits for the same load (UX-22).
        self.apply_pending_selection();
        self.apply_pending_data_row();
        // A spell cue's Show in Effects waits for the library's read the same way.
        self.apply_pending_effect();
        // A palette Go to cutscene waits for the scripts' read the same way (EDLOAD-CUT).
        self.apply_pending_cutscene();
        // A faction command held for the database's document runs when it is there.
        self.run_pending_faction();
        // The document the entry's load delivers applies the one language (B8): a document
        // that lands after the entry keeps the setting the editor holds.
        self.apply_language();
    }

    /// Apply every heavy load whose thread has ended, whichever tab is on show (EDAUD-46). The
    /// Factions, Spells and Map tabs read the database too, and only the Game data panel polls it.
    fn follow_loads(&mut self) {
        self.data.follow_load();
        self.data.dbedit.follow_load();
        self.campaign.follow_load();
        self.campaign.follow_progression();
        self.cinematic.follow_load();
        self.particles.follow_load();
    }

    /// The work entering a tab does once: the install's database, the mod folder, the sources.
    fn enter_tab(&mut self) {
        // The Project hub opens on the project's current state: it runs the export check once on
        // this visit (UX-22).
        if self.tab == Tab::ModSettings {
            self.hub.enter();
        }
        // One language setting (B8): every tab opens on the language the editor holds, whichever
        // tab the session restored.
        self.apply_language();
        let dir = self.project_dir();
        let install = self.install_dir();
        match self.tab {
            Tab::Map => {
                // The left bar shows the selected record's type from the data tables, so the
                // database is loaded here too (once; the Data tab shares it).
                self.load_database_if_needed();
                if let Some(dir) = &dir {
                    self.data.set_mod_dir(dir);
                }
            }
            Tab::Data => {
                self.load_database_if_needed();
                if let Some(dir) = &dir {
                    self.data.set_mod_dir(dir);
                }
            }
            // The faction editor reads the same document as Game data (one Save, one undo).
            Tab::Factions => {
                self.load_database_if_needed();
                if let Some(dir) = &dir {
                    self.data.set_mod_dir(dir);
                }
            }
            // The spell editor reads its own document over the same install and project (UX-16).
            Tab::Spells => {
                self.load_database_if_needed();
                if let Some(dir) = &dir {
                    self.data.set_mod_dir(dir);
                }
                // The Effects editor may have assigned a cue since the register was read.
                self.data.spells_mut().refresh_cues();
            }
            Tab::Particles => {
                // The effect the editor saves is the mod's: the project's folder is the mod.
                if let Some(dir) = &dir {
                    self.particles.set_mod_dir(dir);
                }
                if let Some(install) = &install {
                    self.particles.set_install(install);
                }
            }
            Tab::Campaign => {
                self.campaign.set_mod_dir(dir.as_deref());
                self.savequest.set_mod_dir(dir.as_deref());
                if let Some(install) = &install {
                    self.campaign.set_install(install);
                    self.savequest.set_install(install);
                }
            }
            Tab::Cinematics => {
                self.cinematic.set_mod_dir(dir.as_deref());
                if let Some(install) = &install {
                    self.cinematic.set_install(install);
                }
            }
            Tab::Scripts => {
                // The mod's `script/` tree is what the game mounts over the base scripts
                // (docs/MODS.md 4); the install's own tree is listed read-only beside it.
                self.script.set_sources(dir.as_deref(), install.as_deref());
            }
            // The Assets hub reads the install's art and the mod's own files; the import page
            // writes into the project's folder.
            Tab::Assets => {
                if let Some(dir) = &dir {
                    self.import.mod_dir = Some(dir.clone());
                }
                if let Some(install) = &install {
                    self.import.set_install(install);
                }
            }
            // The packaging check lists conflicts with the mods the game would mount
            // (`sf_mod::mods_root` of the install); a folder typed in the field is kept.
            Tab::ModSettings if !self.package.has_mods_root() => {
                let root = install.as_deref().map(sf_mod::mods_root);
                self.package.set_mods_root(root);
            }
            Tab::ModSettings => {}
            Tab::Settings => self.refresh_snapshots(),
        }
    }

    /// The rail item on show: the tab's own, unless a rail item opened one of its views.
    pub fn section(&self) -> Option<Section> {
        if self.import_open {
            return Some(Section::Assets);
        }
        self.section.or_else(|| Section::of_tab(self.tab))
    }

    /// Open what a route names (a rail item, `--section` or a `section:`/`tab:` step).
    ///
    /// A tab is entered (which loads its install data on the next frame); a view a rail item
    /// asked for is applied once that data is there.
    pub fn open_route(&mut self, route: Route) {
        match route {
            Route::Tab(tab, focus) => {
                self.pending_focus = Some(focus);
                self.select_tab(tab);
                self.start_open = false;
                // A focused view is a rail item of its own (Factions, Spells): mark it.
                if focus != Focus::None {
                    self.section = Section::ALL
                        .into_iter()
                        .find(|section| section.route() == Some(route));
                }
            }
            Route::ImportWindow => self.open_import(),
            Route::Play => self.act(Action::Play),
        }
    }

    /// Open the Settings tab (Ctrl+,, the rail's last item, the start page's Change).
    pub fn open_settings(&mut self) {
        self.select_tab(Tab::Settings);
        self.refresh_snapshots();
    }

    /// Open a rail item. A disabled item says why in the status line.
    pub fn open_section(&mut self, section: Section) {
        match section.route() {
            Some(route) => {
                self.open_route(route);
                self.section = Some(section);
                self.apply_pending_focus();
            }
            None => self.notice = Some(Notice::Info(section.summary().to_string())),
        }
    }

    /// Apply a rail item's view once the tab's data is loaded; keep it until then.
    fn apply_pending_focus(&mut self) {
        let Some(focus) = self.pending_focus else {
            return;
        };
        if focus == Focus::None {
            self.pending_focus = None;
            return;
        }
        if let Focus::Assets(page) = focus {
            // The hub needs no document: its page is applied at once.
            self.pending_focus = None;
            self.open_assets_page(page);
            return;
        }
        if self.tab != Tab::Data {
            // Another tab is being entered; the focus belongs to Game data.
            return;
        }
        if self.data.dbedit.doc.is_none() && self.install_dir().is_some() {
            // The entry is loading it; the next frame applies the view.
            return;
        }
        self.pending_focus = None;
        self.data_tab.family = data_tab::Family::Data;
        match focus {
            Focus::None => {}
            Focus::Assets(_) => {}
            Focus::Spells => {
                let _ = self.data.apply_step("kind=spells");
            }
        }
    }

    /// Show the database row an asset's "where is this used" named, once the Data tab has its
    /// document. The row opens in Raw tables (`data:rawrow`), which every table can show, so a
    /// reference from a child table works as well as a unit's.
    fn apply_pending_data_row(&mut self) {
        let Some((chunk, key)) = self.pending_data_row else {
            return;
        };
        if self.tab != Tab::Data {
            return;
        }
        if self.data.dbedit.doc.is_none() {
            if self.install_dir().is_none() {
                self.pending_data_row = None;
                self.notice = Some(Notice::Error(
                    "No game folder is open: the row cannot be shown".to_string(),
                ));
            }
            return;
        }
        self.pending_data_row = None;
        match self.data.apply_step(&format!("rawrow={chunk},{key}")) {
            Ok(()) => {
                self.notice = Some(Notice::Info(format!(
                    "Game data: row {key} of table {chunk}"
                )));
            }
            Err(why) => self.notice = Some(Notice::Error(why)),
        }
    }

    /// A spell cue's Show in Effects: copy the named effect into the Effects editor once its
    /// library is there (`apply_pending_data_row`'s pattern). The read runs off the UI thread
    /// (EDAUD-46), so the copy waits for it; a read that failed or was abandoned clears the
    /// request with a message instead of leaving it waiting for ever.
    fn apply_pending_effect(&mut self) {
        let Some(name) = self.pending_effect.clone() else {
            return;
        };
        if self.particles.library_ready() {
            if self.particles.has_unsaved() {
                // The copy replaces the document; an unsaved effect would be lost.
                self.notice = Some(Notice::Error(
                    "Save the effect in the Effects editor before showing another one".to_string(),
                ));
            } else {
                self.particles.copy_effect(&name);
            }
            self.pending_effect = None;
            return;
        }
        if self.particles.is_reading() {
            // The read's result applies the copy when it lands.
            return;
        }
        let Some(install) = self.install_dir() else {
            self.pending_effect = None;
            self.notice = Some(Notice::Error(
                "no game folder is open: the effect cannot be shown".to_string(),
            ));
            return;
        };
        if self.particles.read_lost() {
            // The last read ended without a library; the request waits for nothing.
            self.pending_effect = None;
            self.notice = Some(Notice::Error(
                "the effect library did not load, so the effect cannot be shown".to_string(),
            ));
            return;
        }
        self.particles.load(&install);
    }

    /// A palette Go to cutscene opens once the scripts' read has landed
    /// (`apply_pending_effect`'s pattern, EDLOAD-CUT). A read that ended without scripts
    /// answers once instead of waiting for ever.
    fn apply_pending_cutscene(&mut self) {
        let Some((platform, name)) = self.pending_cutscene.clone() else {
            return;
        };
        if self.tab != Tab::Cinematics {
            // The user went elsewhere while the scripts read: the open must not follow them.
            self.pending_cutscene = None;
            return;
        }
        if !self.cinematic.cutscene_files().is_empty() {
            self.pending_cutscene = None;
            if let Err(e) = self.cinematic.open_script(platform, &name) {
                self.failed(format!("go to: {e}"));
            }
            return;
        }
        if self.cinematic.load_job().is_none() {
            // The read ended without scripts: the request waits for nothing.
            self.pending_cutscene = None;
            self.off("the cutscene scripts did not load, so the cutscene cannot be shown");
        }
    }

    /// A held faction command (Duplicate, Validate) runs when the database's document is
    /// there (`run_command` holds it while the read runs, EDAUD-46 review).
    fn run_pending_faction(&mut self) {
        let Some(what) = self.pending_faction else {
            return;
        };
        if self.tab != Tab::Factions {
            // The user went elsewhere while the tables were read: a dialog must not follow them.
            self.pending_faction = None;
            return;
        }
        if self.data.dbedit.doc.is_none() {
            if self.data.load_job().is_none() {
                // The read failed or was cancelled: the command waits for nothing.
                self.pending_faction = None;
                self.notice = Some(Notice::Error(
                    "Factions: the game data did not load, so the command did not run".to_string(),
                ));
            }
            return;
        }
        self.pending_faction = None;
        match what {
            PendingFaction::Duplicate => self.duplicate_faction_dialog(),
            PendingFaction::Validate => self.validate_faction(),
        }
    }

    /// The Validate command's check over the database's document (the palette's command and
    /// the header button share it).
    fn validate_faction(&mut self) {
        let revision = self.data.dbedit.revision();
        if let Some(doc) = self.data.dbedit.doc.as_ref() {
            self.faction.ensure_selection(doc, revision);
            self.faction.validate(doc, revision);
        }
    }

    /// Open the place a "used in" link named (EDITOR-ASSETS-10): a database row, another asset of
    /// the hub, or a script's own file in the Scripts tab.
    pub fn follow_asset_jump(&mut self, jump: crate::assets::usages::Jump) {
        use crate::assets::usages::Jump;
        match jump {
            Jump::GameData { chunk, key } => {
                self.pending_data_row = Some((chunk, key));
                self.open_route(Route::tab(Tab::Data));
                self.section = Some(Section::GameData);
            }
            Jump::Asset(name) => {
                self.open_assets_page(crate::assets::Page::Browse);
                if !self.assets.jump_to_asset(&name) {
                    self.notice = Some(Notice::Info(format!(
                        "The hub does not list {name} (a file only the packs hold)"
                    )));
                }
            }
            Jump::Script(path) => {
                self.select_tab(Tab::Scripts);
                self.entered = None;
                match self.script.apply_step(&format!("open={}", path.display())) {
                    Ok(()) => {
                        self.notice = Some(Notice::Info(format!("Scripts: {}", path.display())));
                    }
                    Err(why) => self.failed(format!("scripted scripts: {why}")),
                }
            }
        }
    }

    /// The folder that holds the project's mod content: the one the project file lives in (`.` for
    /// a bare file name). `None` until the project has been saved once.
    pub(crate) fn project_dir(&self) -> Option<PathBuf> {
        self.path
            .as_deref()
            .map(crate::package::validate::project_dir)
    }

    /// The install the editor reads its data and art from: the open map's own tree first, else the
    /// installation the run started with (`crate::install::locate`: the environment, the folder
    /// beside the exe, the settings file, the registry and Steam, the remembered folder). Both
    /// layouts count, the original's `pak/` and the packed install's `base.ofpak`.
    pub fn install_dir(&self) -> Option<PathBuf> {
        self.terrain
            .install
            .clone()
            .or_else(|| self.install.clone())
            .or_else(|| self.game_folder.clone())
    }

    /// The folder installed mods live in: `<mods root>\mods`, where the mods root is the game's
    /// own rule (`sf_mod::mods_root`: `OPENFORCE_MODS_ROOT` when set, else the install). `None`
    /// while no install is known.
    pub fn mods_dir(&self) -> Option<PathBuf> {
        self.install_dir()
            .map(|install| sf_mod::mods_root(&install).join("mods"))
    }

    /// Keep the game folder the user chose, and write the choice with the editor settings.
    pub fn set_game_folder(&mut self, folder: PathBuf) {
        if !crate::ui::first_run::is_game_folder(&folder) {
            self.failed(format!(
                "{} is not a SpellForce folder: it needs data\\GameData.cff and pak\\ or base.ofpak",
                folder.display()
            ));
            return;
        }
        self.settings.game_folder = Some(folder.clone());
        self.settings_dirty = true;
        self.notice = Some(Notice::Info(format!(
            "Game folder set: {}",
            folder.display()
        )));
        // The curated game folder (the converted textures, HD models, faces, audio) follows the
        // chosen install, exactly as the game points it at boot.
        crate::install::point_at_gamedata(Some(&folder));
        self.install = Some(folder.clone());
        self.game_folder = Some(folder);
        // A heavy load read the old install's files: its result must not be applied into the
        // folder that replaced it (EDAUD-46 review). The autoload starts a fresh read for the
        // new folder, because each loader's `tried` marker still names the old one.
        self.abandon_heavy_loads();
        // Every tab reads the install again when it is next entered.
        self.entered = None;
        self.persist_settings();
    }

    /// Load the install's `GameData.cff` into the Data tab's state once (the tab, the left bar's
    /// type details and the icon panel share that document).
    fn load_database_if_needed(&mut self) {
        if self.data.dbedit.doc.is_some() {
            self.apply_language();
            return;
        }
        if let Some(install) = self.install_dir() {
            // A load for this install already ran (or is reading on its thread): the autoload
            // does not restart it every frame (EDAUD-46).
            if self.data.load_tried() != Some(install.as_path()) {
                self.data.load(&install);
                self.apply_language();
            }
        }
    }

    /// Read game texts in the one language setting (Settings: Editor, Language; B8). The table
    /// document, the campaign editor and the cutscene editor all show the same index.
    pub(crate) fn apply_language(&mut self) {
        let language = self.settings.language;
        if let Some(doc) = self.data.dbedit.doc.as_mut() {
            if doc.language() != language {
                doc.set_language(language);
            }
        }
        self.campaign.set_language(language);
        self.cinematic.set_language(language);
    }

    /// Make `language` the one display language: the setting, the table document, the campaign and
    /// the cutscene editor take it, and it is written with the settings (B8).
    pub fn set_language(&mut self, language: u8) {
        if self.settings.language == language {
            return;
        }
        self.settings.language = language;
        self.settings_dirty = true;
        self.apply_language();
        self.persist_settings();
    }

    /// Take a language a view's picker chose this frame (B8). The campaign and cutscene pickers
    /// leave their choice here; the raw tables' picker edits the document directly, so the
    /// document is compared with the setting. The status line and the next tab entry then show
    /// the same language everywhere.
    pub fn sync_language(&mut self) {
        let chosen = self
            .cinematic
            .take_language_request()
            .or_else(|| self.campaign.take_language_request())
            .or_else(|| {
                self.data
                    .dbedit
                    .doc
                    .as_ref()
                    .map(|doc| doc.language())
                    .filter(|language| *language != self.settings.language)
            });
        if let Some(language) = chosen {
            self.set_language(language);
        }
    }

    /// Load the catalogue from the install once (the `catalog:` script step, until e-place's
    /// follow-up switches its palettes to this state).
    pub fn prepare_catalog(&mut self) {
        if !self.catalog.catalog().entries(Kind::Buildings).is_empty() {
            return;
        }
        let Some(install) = self.install_dir() else {
            return;
        };
        if let Err(e) = self.catalog.load_install(&install) {
            self.notice = Some(Notice::Error(format!("catalogue: {e}")));
        }
    }

    pub fn act(&mut self, action: Action) {
        self.actions.push(action);
    }

    /// Select a tab (a rail item, a scripted step, or a shortcut). The rail marks the tab's own
    /// item; a rail item that opened a view keeps that item on show.
    pub fn select_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            // A leave from the Map tab disarms an armed cell pick (EDAUD-23): the pick belongs
            // to the map the user was shown, not to one they come back to later.
            if tab != Tab::Map && self.place.cell_pick {
                self.disarm_cell_pick();
            }
            self.tab = tab;
            self.section = Section::of_tab(tab);
            self.start_open = false;
            self.record_session();
            // The project file keeps the tab and the item it was left on (UX-22).
            self.record_project_session();
            self.act(Action::Select(tab));
        }
    }

    /// Take an armed cell pick back (EDAUD-23): the campaign picker's request is gone, so a
    /// later click on the map places or selects as usual.
    pub fn disarm_cell_pick(&mut self) {
        self.place.cell_pick = false;
        self.pending_cell_target = None;
    }

    /// Follow the campaign's link-unit request: show the Map tab and focus the selected unit's
    /// Story character field. The typed map write the old form did is gone, so a link and the
    /// map's own edits go through one document and one Save (EDAUD-22, EDAUD-03).
    fn follow_campaign_requests(&mut self) {
        // An armed pick that lost its arm (Esc on the map, a tab, map or project change) drops
        // its target: the next pick arms its own (EDAUD-23).
        if !self.place.cell_pick {
            self.pending_cell_target = None;
        }
        if self.campaign.take_select_on_map() {
            self.select_tab(Tab::Map);
            if self.place.selected_unit().is_some() {
                self.place.focus_story = true;
            } else {
                self.notice = Some(Notice::Info(
                    "Select a unit on the map: its NPC id and side are under Story character"
                        .to_string(),
                ));
            }
        }
        // A picker's one-click cell pick (EDAUD-23): the Map tab takes the next click, the cell
        // lands in the form that asked, and the Campaign tab comes back.
        if let Some(target) = self.campaign.take_cell_pick_request() {
            self.place.cell_pick = true;
            self.pending_cell_target = Some(target);
            self.select_tab(Tab::Map);
            self.notice = Some(Notice::Info(
                "Click a cell on the map: the form takes it (Esc cancels)".to_string(),
            ));
        }
        if let Some(cell) = self.place.take_picked_cell() {
            if let Some(target) = self.pending_cell_target.take() {
                self.campaign.deliver_cell(target, cell);
                self.select_tab(Tab::Campaign);
            }
        }
    }

    /// Whether the start page stands in for a project: a first run, a close, a start page shown
    /// from the menu. The title bar, the status line and the controls say so.
    pub fn no_project(&self) -> bool {
        self.start_open && self.path.is_none()
    }

    /// The title bar: product, project chip, Undo/Redo, Save, Check mod and Play.
    fn title_bar(&mut self, ui: &mut egui::Ui) {
        let quicks = self.bar_quicks();
        let map_name = self.play_map_name();
        let save_key = self.key_of("project.save");
        let play_key = self.key_of("project.play");
        let keys_key = self.key_of("help.shortcuts");
        let no_project = self.no_project();
        let state = TitleState {
            project: &self.project.display_name,
            version: &self.project.version,
            file: self.path.as_deref(),
            dirty: self.has_unsaved(),
            has_project: !no_project,
            undo: &quicks.undo,
            redo: &quicks.redo,
            save: &quicks.save,
            check: &quicks.check,
            play: &quicks.play,
            play_on: map_name.as_deref(),
            problems: self.problem_counts(),
            save_key: &save_key,
            play_key: &play_key,
            keys_key: &keys_key,
        };
        let mut action = None;
        let mut play_anchor = None;
        let install_missing = self.install_dir().is_none();
        let mut selected = None;
        let panel = {
            let mut panel = egui::Panel::top("title-bar");
            if !install_missing {
                panel = panel.exact_size(TITLE_BAR_HEIGHT);
            }
            panel
                .frame(egui::Frame::NONE.fill(style::EMBER_FORGE.bg0).inner_margin(
                    egui::Margin::symmetric(style::SPACE_2 as i8, style::SPACE_1 as i8),
                ))
                .show(ui, |ui| {
                    action = chrome::title_bar(ui, &state, &mut play_anchor);
                    // Until the game folder is known, one line asks for it.
                    if install_missing {
                        ui.add_space(2.0);
                        if let Some(folder) =
                            crate::ui::first_run::first_run_line(ui, &mut self.first_run)
                        {
                            selected = Some(folder);
                        }
                    }
                })
        };
        // The bar's one edge: a line under it, as in the mockup.
        let rect = panel.response.rect;
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            egui::Stroke::new(1.0, style::EMBER_FORGE.line),
        );
        if let Some(folder) = selected {
            self.set_game_folder(folder);
        }
        self.play_anchor = play_anchor.or(self.play_anchor);
        if let Some(action) = action {
            self.bar_action(action);
        }
    }

    /// The map Play would start, by the name the player sees; the project's Play target when it
    /// is not a map.
    fn play_map_name(&self) -> Option<String> {
        match self.project.play.target {
            PlayTarget::Map => {}
            PlayTarget::Campaign => return Some("the campaign".to_string()),
            PlayTarget::FreeGame => return Some("the free game".to_string()),
        }
        let path = self.play_target()?;
        path.file_stem()
            .map(|name| name.to_string_lossy().into_owned())
    }

    /// The map Play starts: the one the split button chose (while it still exists), else the map
    /// the project names, else the open map's saved file, else the map as it was opened.
    pub fn play_target(&self) -> Option<PathBuf> {
        if self.project.play.target != PlayTarget::Map {
            return None;
        }
        if let Some(chosen) = self.play_target.as_ref().filter(|path| path.is_file()) {
            return Some(chosen.clone());
        }
        if let Some(path) = self
            .project
            .play
            .map_path(self.path.as_deref())
            .filter(|path| path.is_file())
        {
            return Some(path);
        }
        if let Some(path) = &self.terrain.saved_path {
            return Some(path.clone());
        }
        self.terrain.map.as_ref().map(|map| map.source.clone())
    }

    /// Whether the Play button starts the game itself (the campaign or the free game) rather
    /// than a map (UX-22).
    pub fn play_starts_shell(&self) -> bool {
        self.project.play.target != PlayTarget::Map
    }

    /// The maps the Play split button offers: the open map and every map the project saved.
    pub fn play_choices(&self) -> Vec<(String, PathBuf)> {
        let mut out: Vec<(String, PathBuf)> = Vec::new();
        let mut add = |label: String, path: PathBuf| {
            if !out.iter().any(|(_, other)| *other == path) {
                out.push((label, path));
            }
        };
        if let Some(path) = &self.terrain.saved_path {
            add("This map".to_string(), path.clone());
        } else if let Some(map) = self.terrain.map.as_ref() {
            add("This map (not saved yet)".to_string(), map.source.clone());
        }
        if let Some(dir) = self.project_dir() {
            let maps = dir.join("maps");
            if let Ok(entries) = std::fs::read_dir(&maps) {
                let mut found: Vec<PathBuf> = entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| {
                        path.extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("map"))
                    })
                    .collect();
                found.sort();
                for path in found {
                    let name = path
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    add(name, path);
                }
            }
        }
        out
    }

    /// Open the Play split button's map menu (what the arrow's click does; a scripted run's
    /// `playmenu`). It drops down from the arrow's rect the title bar recorded this frame.
    pub fn open_play_menu(&mut self) {
        self.play_menu = true;
    }

    /// The Play split button's menu: a popup that drops down from the arrow and lists the maps
    /// Play can start (UX-07; EDT-11: at the arrow, not a second window elsewhere). Escape or a
    /// click outside closes it; picking a map starts the game on it.
    fn play_menu_popup(&mut self, ctx: &egui::Context) {
        if !self.play_menu {
            return;
        }
        let anchor = self.play_anchor.unwrap_or_else(|| {
            // A scripted step opens the menu without a click: drop it from the bar's right edge.
            let screen = ctx.content_rect();
            egui::Rect::from_min_size(
                egui::pos2(screen.right() - 56.0, screen.top() + 40.0),
                egui::vec2(24.0, 24.0),
            )
        });
        let choices = self.play_choices();
        let mut chosen = None;
        let mut open = self.play_menu;
        let id = egui::Id::unique("play-map-popup");
        egui::Popup::new(
            id,
            ctx.clone(),
            anchor,
            egui::LayerId::new(egui::Order::Foreground, id),
        )
        .open_bool(&mut open)
        .align(egui::RectAlign::BOTTOM_END)
        .gap(4.0)
        .width(260.0)
        .show(|ui| {
            ui.label(egui::RichText::new("Play on which map?").strong());
            if choices.is_empty() {
                ui.label("Open a map first: Play starts the map you edit.");
            }
            for (label, path) in &choices {
                let selected = self
                    .play_target
                    .as_ref()
                    .map_or(self.terrain.saved_path.as_ref() == Some(path), |chosen| {
                        chosen == path
                    });
                if ui.selectable_label(selected, label).clicked() {
                    chosen = Some(path.clone());
                }
            }
            if !choices.is_empty() {
                ui.separator();
                if ui.button("Play").clicked() {
                    chosen = self
                        .play_target()
                        .or_else(|| choices.first().map(|(_, path)| path.clone()));
                }
            }
        });
        self.play_menu = open;
        if let Some(path) = chosen {
            self.play_target = Some(path.clone());
            // A chosen map is what the project plays from now on (UX-22).
            self.project.play.target = PlayTarget::Map;
            let dir = self.project_dir();
            self.project.play.set_map(Some(&path), dir.as_deref());
            self.dirty = true;
            self.play_menu = false;
            self.act(Action::Play);
        }
    }

    /// The five title-bar controls' availability, each with the sentence its hover shows.
    fn bar_quicks(&self) -> BarQuicks {
        if self.no_project() {
            return BarQuicks {
                undo: Quick::off("No project open"),
                redo: Quick::off("No project open"),
                save: Quick::off("Create or open a project first (the start page)"),
                check: Quick::off("Create or open a project first (the start page)"),
                play: Quick::off("Open a map to play it"),
            };
        }
        let save = if self.has_unsaved() {
            Quick::on(format!(
                "Save everything ({}) — {}",
                self.dirty_items().join(", "),
                self.key_of("project.save")
            ))
        } else if self.never_saved() {
            Quick::on(format!(
                "Save the new project: choose its file ({})",
                self.key_of("project.save")
            ))
        } else {
            Quick::off("Everything is saved")
        };
        let check = match self.project_dir() {
            Some(_) => Quick::on("Check the project's files, links, scripts and mod conflicts"),
            None => Quick::off("Save the project first: the check reads its files"),
        };
        let play = if self.play_starts_shell() {
            Quick::on(format!(
                "Save everything, then start {} in the game ({})",
                self.play_map_name()
                    .unwrap_or_else(|| "the game".to_string()),
                self.key_of("project.play")
            ))
        } else {
            match (self.play_map_name(), self.play_target()) {
                (Some(map), Some(_)) => Quick::on(format!(
                    "Save everything, then play {map} in the game ({})",
                    self.key_of("project.play")
                )),
                _ => Quick::off("Open a map to play it, or pick one on the arrow beside Play"),
            }
        };
        BarQuicks {
            undo: self.undo_state(false),
            redo: self.undo_state(true),
            save,
            check,
            play,
        }
    }

    /// The problem counts beside `Check mod`: the service's own, once any check has run.
    fn problem_counts(&self) -> ProblemCounts {
        let counts = self.problems.counts();
        ProblemCounts::new(self.problems.any_checked(), counts.errors, counts.warnings)
    }

    /// Carry out a title-bar button or a project-chip menu entry.
    fn bar_action(&mut self, action: BarAction) {
        match action {
            BarAction::Undo => {
                self.undo();
            }
            BarAction::Redo => {
                self.redo();
            }
            BarAction::Save => self.act(Action::SaveProject),
            BarAction::CheckMod => self.act(Action::CheckMod),
            BarAction::Play => self.act(Action::Play),
            BarAction::PlayMenu => self.play_menu = true,
            BarAction::NewProject => self.act(Action::NewProject),
            BarAction::OpenProject => self.act(Action::OpenProject),
            BarAction::OpenMap => self.act(Action::OpenMap),
            BarAction::NewMap => self.open_new_map(),
            BarAction::SaveAs => self.act(Action::SaveProjectAs),
            BarAction::StartPage => self.show_start_page(),
            BarAction::Settings => self.open_settings(),
            BarAction::CloseProject => self.act(Action::CloseProject),
            BarAction::ExportOriginal => self.original.open = true,
            BarAction::Quit => self.act(Action::Quit),
            BarAction::Palette => self.open_palette(palette::Mode::Commands),
            BarAction::Shortcuts => {
                self.overlay.open = true;
                self.overlay.message = None;
            }
        }
    }

    /// Run one command of the registry: the palette, a bound key and a scripted step all end here,
    /// so they cannot disagree about what a command does.
    pub fn run_command(&mut self, command: &'static Command) {
        self.palette.close();
        if let Some(why) = self.command_why(command) {
            self.notice = Some(Notice::Info(format!("{}: {why}", command.label)));
            return;
        }
        let before = self.notice.clone();
        match command.run {
            Do::NewProject => self.act(Action::NewProject),
            Do::OpenProject => self.request_open(),
            Do::OpenMap => self.act(Action::OpenMap),
            Do::NewMap => self.open_new_map(),
            Do::Save => self.request_save(),
            Do::SaveAs => self.act(Action::SaveProjectAs),
            Do::Play => self.act(Action::Play),
            Do::CheckMod => self.act(Action::CheckMod),
            Do::ExportOriginal => self.original.open = true,
            Do::Quit => self.act(Action::Quit),
            Do::Undo => {
                self.undo();
            }
            Do::Redo => {
                self.redo();
            }
            Do::Find => self.section_find(),
            Do::Delete => self.section_delete(),
            Do::Rename => self.section_rename(),
            Do::Duplicate => self.section_duplicate(),
            Do::Dock(tab) => self.show_dock_tab(tab),
            Do::Section(section) => self.open_section(section),
            // The faction editor's commands (UX-11): the same code the rail and its buttons run.
            Do::FactionNew => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                self.faction.open_new_dialog(self.faction.race);
            }
            Do::FactionDuplicate => {
                if self.data.dbedit.doc.is_some() {
                    self.duplicate_faction_dialog();
                } else if self.install_dir().is_none() {
                    self.notice =
                        Some(Notice::Info("Factions: no game data is loaded".to_string()));
                } else {
                    // The database read may still be running: the command runs when the
                    // document is there (run_pending_faction).
                    self.select_tab(Tab::Factions);
                    self.prepare_tab();
                    self.pending_faction = Some(PendingFaction::Duplicate);
                }
            }
            Do::FactionValidate => {
                if self.data.dbedit.doc.is_some() {
                    self.select_tab(Tab::Factions);
                    self.prepare_tab();
                    self.validate_faction();
                } else if self.install_dir().is_none() {
                    self.notice =
                        Some(Notice::Info("Factions: no game data is loaded".to_string()));
                } else {
                    // The database read may still be running: the command runs when the
                    // document is there (run_pending_faction).
                    self.select_tab(Tab::Factions);
                    self.prepare_tab();
                    self.pending_faction = Some(PendingFaction::Validate);
                }
            }
            Do::Palette => self.open_palette(palette::Mode::Commands),
            Do::GoTo => self.open_palette(palette::Mode::GoTo),
            Do::Shortcuts => {
                if self.overlay.open {
                    self.overlay.close();
                } else {
                    self.overlay.open = true;
                    self.overlay.message = None;
                }
            }
        }
        // A command that had nothing to say itself says that it ran, with the key it now answers
        // to (a rebound key is shown, not the default).
        if self.notice == before {
            let chord = self.shortcuts.chord_text(command.id);
            self.notice = Some(Notice::Info(format!(
                "Ran {}",
                command.sentence(chord.as_deref())
            )));
        }
    }

    /// Open the Faction duplicate dialog for the race on show (the palette's Duplicate faction
    /// command and the section-scoped Duplicate command on the Factions tab).
    fn duplicate_faction_dialog(&mut self) {
        self.select_tab(Tab::Factions);
        self.prepare_tab();
        let revision = self.data.dbedit.revision();
        if let Some(doc) = self.data.dbedit.doc.as_ref() {
            self.faction.ensure_selection(doc, revision);
        }
        self.faction.open_duplicate_dialog();
    }

    /// EDAUD-29: what the section-scoped Find command answers on the tab on show.
    fn section_find(&mut self) {
        match self.tab {
            Tab::Map => self.catalog.request_find(),
            Tab::Data => {
                self.data_tab.family = data_tab::Family::Data;
                self.data.request_find();
            }
            Tab::Factions => self.faction.request_find(),
            Tab::Spells => self.data.spells_mut().request_find(),
            Tab::Particles => self.particles.request_find(),
            Tab::Campaign => {
                self.campaign.request_find();
            }
            Tab::Cinematics => self.cinematic.request_find(),
            Tab::Scripts => self.script.request_find(),
            Tab::Assets => self.assets.request_find(),
            Tab::Settings => self.settings_state.focus_search = true,
            Tab::ModSettings => {}
        }
    }

    /// EDAUD-29: what the section-scoped Delete command answers on the tab on show.
    fn section_delete(&mut self) {
        match self.tab {
            Tab::Map => {
                if let Some(map) = self.terrain.map.as_mut() {
                    if self.place.delete_selected(map) {
                        self.journal.note(MapEdit::Placements);
                        self.notice =
                            Some(Notice::Info("deleted the selected placement".to_string()));
                    }
                }
            }
            Tab::Campaign => match self.campaign.delete_selected_quest() {
                Ok(message) => self.notice = Some(Notice::Info(message)),
                Err(why) => self.notice = Some(Notice::Error(format!("Delete: {why}"))),
            },
            Tab::Cinematics => match self.cinematic.delete_selected() {
                Ok(()) => {
                    self.notice = Some(Notice::Info("deleted the selected block".to_string()))
                }
                Err(why) => self.notice = Some(Notice::Error(format!("Delete: {why}"))),
            },
            Tab::Assets => match self.assets.delete_selected(&mut self.import) {
                Ok(message) => self.notice = Some(Notice::Info(message)),
                Err(why) => self.notice = Some(Notice::Error(format!("Delete: {why}"))),
            },
            _ => {}
        }
    }

    /// EDAUD-29: what the section-scoped Rename command answers on the tab on show.
    fn section_rename(&mut self) {
        match self.tab {
            Tab::Data => {
                self.data_tab.family = data_tab::Family::Data;
                self.data.focus_rename();
            }
            Tab::Campaign => {
                self.campaign.request_rename();
            }
            Tab::Particles => self.particles.request_rename(),
            _ => {}
        }
    }

    /// EDAUD-29: what the section-scoped Duplicate command answers on the tab on show.
    fn section_duplicate(&mut self) {
        match self.tab {
            Tab::Map => {
                if let Some(map) = self.terrain.map.as_mut() {
                    if self.place.duplicate_selected(map) {
                        self.journal.note(MapEdit::Placements);
                        self.notice = Some(Notice::Info(
                            "duplicated the selected placement".to_string(),
                        ));
                    }
                }
            }
            Tab::Data => match self.data.apply_step("dup") {
                Ok(()) => self.notice = Some(Notice::Info("duplicated the row".to_string())),
                Err(why) => self.notice = Some(Notice::Error(format!("Duplicate: {why}"))),
            },
            Tab::Factions => self.duplicate_faction_dialog(),
            Tab::Campaign => match self.campaign.duplicate_selected_quest() {
                Ok(id) => {
                    self.notice = Some(Notice::Info(format!("duplicated the quest (new id {id})")))
                }
                Err(why) => self.notice = Some(Notice::Error(format!("Duplicate: {why}"))),
            },
            Tab::Particles => {
                self.particles.duplicate_effect();
                self.notice = Some(Notice::Info("duplicated the effect".to_string()));
            }
            Tab::Cinematics => match self.cinematic.duplicate_scene() {
                Ok(()) => self.notice = Some(Notice::Info("duplicated the cutscene".to_string())),
                Err(why) => self.notice = Some(Notice::Error(format!("Duplicate: {why}"))),
            },
            Tab::Spells => match self.data.spells_mut().duplicate_selected_line() {
                Ok(new) => {
                    self.notice = Some(Notice::Info(format!("duplicated the line (new id {new})")))
                }
                Err(why) => self.notice = Some(Notice::Error(format!("Duplicate: {why}"))),
            },
            _ => {}
        }
    }

    /// The key a command answers to now, in words for a tooltip ("no key" when it has none).
    fn key_of(&self, id: &str) -> String {
        self.shortcuts
            .chord_text(id)
            .unwrap_or_else(|| "no key".to_string())
    }

    /// Why a command cannot act this frame, in the words the title bar and the dock use.
    pub fn command_why(&self, command: &'static Command) -> Option<String> {
        let quicks = self.bar_quicks();
        let blocked = |quick: &Quick| (!quick.enabled).then(|| quick.why.clone());
        match command.run {
            Do::Save if !self.can_save() => Some("everything is already saved".to_string()),
            Do::Undo => blocked(&quicks.undo),
            Do::Redo => blocked(&quicks.redo),
            Do::Play => blocked(&quicks.play),
            Do::CheckMod => blocked(&quicks.check),
            Do::FactionNew | Do::FactionDuplicate | Do::FactionValidate
                if self.data.dbedit.doc.is_none() && self.install_dir().is_none() =>
            {
                Some("no game folder is known: set it first".to_string())
            }
            Do::Find => self.find_blocked(),
            Do::Delete => self.delete_blocked(),
            Do::Rename => self.rename_blocked(),
            Do::Duplicate => self.duplicate_blocked(),
            _ => None,
        }
    }

    /// Why Find cannot act on the tab on show (EDAUD-29).
    fn find_blocked(&self) -> Option<String> {
        match self.tab {
            Tab::Particles if !self.particles.has_document() => {
                Some("open an effect first".to_string())
            }
            Tab::Campaign if self.campaign.view != crate::campaign::view::View::Texts => Some(
                "this Campaign view has no search field (open Texts to search its texts)"
                    .to_string(),
            ),
            Tab::ModSettings => Some("the Project page has no search field".to_string()),
            _ => None,
        }
    }

    /// Why Delete cannot act on the tab on show (EDAUD-29).
    fn delete_blocked(&self) -> Option<String> {
        match self.tab {
            Tab::Map => {
                if self.terrain.has_map() && self.place.selection != crate::place::Selection::None {
                    None
                } else {
                    Some("no placed record is selected".to_string())
                }
            }
            Tab::Campaign => (!self.campaign.has_selected_book_quest())
                .then(|| "select a quest of the book in the Quests view to remove it".to_string()),
            Tab::Cinematics => (!self.cinematic.has_selected_block())
                .then(|| "select a timeline block to delete".to_string()),
            Tab::Assets => {
                let ready = self.assets.page == crate::assets::Page::Browse
                    && self.assets.selected().is_some_and(|asset| {
                        asset.from_mod
                            && self
                                .import
                                .finished
                                .iter()
                                .any(|record| record.target == asset.name)
                    });
                (!ready).then(|| {
                    "select an imported file of this mod on the All assets page".to_string()
                })
            }
            Tab::Data => Some("Game data has no Delete command for a row yet".to_string()),
            Tab::Factions => Some("Factions has no Delete command".to_string()),
            Tab::Spells => Some("Spells has no Delete command".to_string()),
            Tab::Particles => {
                Some("Effects has no Delete command (remove a row in the inspector)".to_string())
            }
            Tab::Scripts => Some("Scripts has no Delete command".to_string()),
            Tab::ModSettings | Tab::Settings => Some("there is nothing to delete here".to_string()),
        }
    }

    /// Why Rename cannot act on the tab on show (EDAUD-29).
    fn rename_blocked(&self) -> Option<String> {
        match self.tab {
            Tab::Data => {
                if self.data_tab.family == data_tab::Family::Data && self.data.can_rename_selected()
                {
                    None
                } else {
                    Some("select a named row in the Friendly view to rename".to_string())
                }
            }
            Tab::Campaign => (!self.campaign.has_selected_book_quest())
                .then(|| "select a quest of the book in the Quests view to rename".to_string()),
            Tab::Particles => {
                (!self.particles.has_document()).then(|| "open an effect to rename".to_string())
            }
            _ => Some("this section has no Rename command".to_string()),
        }
    }

    /// Why Duplicate cannot act on the tab on show (EDAUD-29).
    fn duplicate_blocked(&self) -> Option<String> {
        match self.tab {
            Tab::Map => {
                if self.terrain.has_map() && self.place.selection != crate::place::Selection::None {
                    None
                } else {
                    Some("no placed record is selected".to_string())
                }
            }
            Tab::Data => {
                if self.data.dbedit.doc.is_some() && self.data.selection().1.is_some() {
                    None
                } else {
                    Some("select a row to duplicate".to_string())
                }
            }
            Tab::Factions => {
                if self.data.dbedit.doc.is_some() {
                    None
                } else {
                    Some("no game data is loaded".to_string())
                }
            }
            Tab::Campaign => {
                if !self.campaign.is_loaded() {
                    Some("load the campaign first (campaign:INSTALL)".to_string())
                } else if self.campaign.view != crate::campaign::view::View::Quests {
                    Some("the Quests page is not on show".to_string())
                } else if self.campaign.quest_ui.selected.is_none() {
                    Some("select a quest to duplicate".to_string())
                } else {
                    None
                }
            }
            Tab::Particles => {
                if self.particles.has_open_effect() {
                    None
                } else {
                    Some("no effect is open to duplicate".to_string())
                }
            }
            Tab::Cinematics => {
                if self.cinematic.scene().is_none() {
                    Some("no cutscene is selected (open a script)".to_string())
                } else {
                    None
                }
            }
            Tab::Spells => {
                if self.data.spells().doc().is_none() {
                    Some("no spell data is loaded".to_string())
                } else if self.data.spells().selected_line().is_none() {
                    Some("select a line to duplicate".to_string())
                } else {
                    None
                }
            }
            _ => Some("this section has no Duplicate command yet".to_string()),
        }
    }

    /// Open the palette in a mode (Ctrl+K, Ctrl+P); the same key closes it again.
    pub fn open_palette(&mut self, mode: palette::Mode) {
        if self.palette.open && self.palette.mode == mode {
            self.palette.close();
            return;
        }
        if mode == palette::Mode::GoTo {
            self.ensure_corpus();
        }
        self.palette.open(mode);
    }

    /// Go to a pick from the palette. Each arm runs the same code the rail, the dialogs and the
    /// Data tab's steps run, so a pick cannot land somewhere a click could not.
    pub fn go_to(&mut self, target: Target) {
        let before = self.notice.clone();
        match target.clone() {
            Target::Command(id) => {
                if let Some(command) = commands::by_id(id) {
                    self.run_command(command);
                    return;
                }
            }
            Target::Section(section) => self.open_section(section),
            Target::Map(path) => {
                self.ask_open_map_at(path.display().to_string());
                match self.confirm_dialog() {
                    Some(action) => self.act(action),
                    None => self.failed("go to: the map dialog has no path"),
                }
            }
            Target::Table(kind) => {
                self.show_game_data();
                if let Err(e) = self.data.apply_step(&format!("kind={}", kind.key())) {
                    self.failed(format!("go to: {e}"));
                }
            }
            Target::Row {
                kind: Kind::Spells,
                key,
            } => {
                // A spell line row goes to the Spells editor (EDAUD-21), not to its Game data row.
                self.show_spells();
                let line = u16::try_from(key).unwrap_or(u16::MAX);
                if let Err(e) = self.data.spells_mut().select_line(line) {
                    self.failed(format!("go to: {e}"));
                }
            }
            Target::Row { kind, key } => {
                self.show_game_data();
                let result = self
                    .data
                    .apply_step(&format!("kind={}", kind.key()))
                    .and_then(|()| self.data.apply_step(&format!("row={key}")));
                if let Err(e) = result {
                    self.failed(format!("go to: {e}"));
                }
            }
            Target::Race(race) => {
                // A race is the Factions rail editor's row (UX-14 removed the Data tab's view).
                self.open_section(Section::Factions);
                self.prepare_tab();
                let revision = self.data.dbedit.revision();
                if let Some(doc) = self.data.dbedit.doc.as_ref() {
                    self.faction.ensure_selection(doc, revision);
                }
                self.faction.select_race(race);
            }
            Target::Quest { platform, id } => {
                // A quest is the campaign editor's row (UX-18): its map first, then the quest.
                self.open_section(Section::Campaign);
                self.prepare_tab();
                if self.campaign.go_to_quest(platform, id) {
                    self.notice = Some(Notice::Info(format!("Showing quest {id}")));
                } else {
                    self.off("the campaign has not read this quest's map");
                }
            }
            Target::Script(path) => {
                self.select_tab(Tab::Scripts);
                self.prepare_tab();
                if !self.script.open(&path) {
                    let why = self.script.status.clone();
                    self.notice = Some(Notice::Info(why));
                }
            }
            Target::Effect(name) => {
                self.open_section(Section::Effects);
                self.prepare_tab();
                self.load_particles();
                self.particles.open_mod_effect(&name);
            }
            Target::Cutscene { platform, name } => {
                self.open_section(Section::Cutscenes);
                self.prepare_tab();
                if self.cinematic.cutscene_files().is_empty() {
                    // The open below needs the scripts: the read runs off the UI thread and the
                    // open waits for it frame by frame (apply_pending_cutscene, EDLOAD-CUT);
                    // the panel's Load button stays async.
                    match self.install_dir() {
                        Some(install) => {
                            if self.cinematic.load_job().is_none() {
                                self.cinematic.load(&install);
                            }
                            self.pending_cutscene = Some((platform, name));
                        }
                        None => self.failed("go to: no game folder is open"),
                    }
                } else if let Err(e) = self.cinematic.open_script(platform, &name) {
                    self.failed(format!("go to: {e}"));
                }
            }
            Target::Asset(name) => {
                self.open_section(Section::Assets);
                self.prepare_tab();
                let install = self.install_dir();
                let mod_dir = self.project_dir();
                self.assets.ensure_catalogue(
                    install.as_deref(),
                    mod_dir.as_deref(),
                    self.media.library(),
                );
                if !self.assets.jump_to_asset(&name) {
                    self.off(&format!("the hub does not list {name}"));
                }
            }
            Target::Npc(npc) => {
                self.open_section(Section::Campaign);
                self.prepare_tab();
                self.campaign.open_npc(npc);
            }
            Target::Text(id) => {
                // The raw row opens once the Data tab has its document (apply_pending_data_row).
                self.pending_data_row = Some((TEXT_TABLE, i64::from(id)));
                self.open_section(Section::GameData);
                self.prepare_tab();
            }
            Target::SpellLine(id) => {
                self.show_spells();
                if let Err(e) = self.data.spells_mut().select_line(id) {
                    self.failed(format!("go to: {e}"));
                }
            }
        }
        if self.notice == before {
            self.notice = Some(Notice::Info(format!("Go to {}", target.word())));
        }
    }

    /// Show the Game data tab on its catalogue family with the database loaded.
    fn show_game_data(&mut self) {
        self.open_section(Section::GameData);
        self.prepare_tab();
        self.data_tab.family = data_tab::Family::Data;
    }

    /// Load the Effects editor's library from the install once: a Go to effect needs it before
    /// the tab's first draw does.
    fn load_particles(&mut self) {
        if self.particles.probe("loaded").as_deref() == Some("yes") {
            return;
        }
        if let Some(install) = self.install_dir() {
            self.particles.load(&install);
        }
    }

    /// Show the Spells editor with its document loaded: a Go to spell or spell line needs it
    /// before the tab's first draw does.
    fn show_spells(&mut self) {
        self.open_section(Section::Spells);
        self.prepare_tab();
        if self.data.spells_mut().doc().is_some() {
            return;
        }
        if let Some(install) = self.install_dir() {
            self.data.spells_mut().load(&install);
        }
    }

    /// Gather what Go to anything can reach: the catalogue's named rows, the races, the maps of
    /// the install and the mod, and the script list. Done once per install and mod folder; the
    /// rows are the same ones the Data tab's global search reads (`dbedit::simple::SEARCHED`).
    fn ensure_corpus(&mut self) {
        let install = self.install_dir();
        let mod_dir = self.project_dir();
        // The quest rows follow the campaign editor's loaded books: a load changes the serial.
        let key = (
            install.clone(),
            mod_dir.clone(),
            self.campaign.load_serial(),
        );
        let loaded = self.data.dbedit.doc.is_some();
        if self.corpus_from.as_ref() == Some(&key) && (!loaded || !self.corpus.rows.is_empty()) {
            return;
        }
        let rows = self.catalogue_rows();
        let factions = self.catalogue_factions();
        let quests = self.campaign.quest_corpus();
        // The script list needs the sources bound; entering the Scripts tab does the same once.
        if self.script.files.is_empty() {
            self.script
                .set_sources(mod_dir.as_deref(), install.as_deref());
        }
        let scripts: Vec<(String, PathBuf)> = self
            .script
            .files
            .iter()
            .map(|file| (file.label.clone(), file.path.clone()))
            .collect();
        let maps = map_files(install.as_deref(), mod_dir.as_deref());
        // The Effects: the mod's object scripts' saved effect names, the names the Effects
        // editor lists once its library is loaded.
        let effects = effect_names(mod_dir.as_deref());
        // The cutscene scripts, by the game's own naming rule (`n0_Cutscene<Name>.lua`).
        let cutscenes = cutscene_corpus(install.as_deref(), mod_dir.as_deref());
        // The Assets hub's catalogue, so an asset is reachable before the hub was opened.
        self.assets
            .ensure_catalogue(install.as_deref(), mod_dir.as_deref(), self.media.library());
        let assets: Vec<String> = self
            .assets
            .assets()
            .iter()
            .take(4000)
            .map(|asset| asset.name.clone())
            .collect();
        let npcs = npc_corpus(&self.script.files);
        let (texts, spell_lines) = self.text_and_line_corpus();
        self.corpus = palette::Corpus {
            maps,
            scripts,
            factions,
            quests,
            rows,
            effects,
            cutscenes,
            assets,
            npcs,
            texts,
            spell_lines,
        };
        self.corpus_from = Some(key);
    }

    /// The text table's rows (2016) and the spell lines (2054) the loaded document holds, by id
    /// and display name: what Go to anything's Texts and Spell lines reach (EDAUD-21).
    fn text_and_line_corpus(&self) -> (GoList, GoList) {
        /// The most rows of each list: the tables hold thousands and the palette shows twelve.
        const MOST: usize = 4000;
        let Some(doc) = self.data.dbedit.doc.as_ref() else {
            return (Vec::new(), Vec::new());
        };
        let mut texts = Vec::new();
        for key in doc.keys(TEXT_TABLE) {
            if texts.len() >= MOST {
                break;
            }
            let Ok(id) = u16::try_from(key) else {
                continue;
            };
            let text = doc.display_name(TEXT_TABLE, key);
            if !text.is_empty() {
                texts.push((id, first_words(&text, 70)));
            }
        }
        let mut lines = Vec::new();
        for key in doc.keys(crate::catalog::kinds::SPELL_LINES) {
            if lines.len() >= MOST {
                break;
            }
            let Ok(id) = u16::try_from(key) else {
                continue;
            };
            let name = doc.display_name(crate::catalog::kinds::SPELL_LINES, key);
            if !name.is_empty() {
                lines.push((id, name));
            }
        }
        (texts, lines)
    }

    /// The named rows of the player-facing tables, for Go to anything.
    fn catalogue_rows(&self) -> Vec<(Kind, i64, String)> {
        /// The most rows the corpus keeps: every named unit, building, item, object and spell.
        const ROWS: usize = 6000;
        let Some(doc) = self.data.dbedit.doc.as_ref() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for (chunk, _) in crate::dbedit::simple::SEARCHED {
            let Some(kind) = kind_of_chunk(*chunk) else {
                continue;
            };
            for key in doc.keys(*chunk) {
                if rows.len() >= ROWS {
                    return rows;
                }
                let name = doc.display_name(*chunk, key);
                if !name.is_empty() {
                    rows.push((kind, key, name));
                }
            }
        }
        rows
    }

    /// The races by name (chunk 2022), for Go to anything's factions.
    fn catalogue_factions(&self) -> Vec<(String, u8)> {
        let Some(doc) = self.data.dbedit.doc.as_ref() else {
            return Vec::new();
        };
        doc.keys(crate::catalog::kinds::RACES)
            .into_iter()
            .filter_map(|key| {
                let race = u8::try_from(key).ok()?;
                let name = doc.display_name(crate::catalog::kinds::RACES, key);
                (!name.is_empty()).then_some((name, race))
            })
            .collect()
    }

    /// Pick the nth row a scripted step names (`palette:pick=2`), through the same answers the
    /// window uses.
    pub fn palette_pick(&mut self, index: usize) -> Result<(), String> {
        let shown = palette::rows(
            self.palette.mode,
            &self.palette.query,
            &self.corpus,
            &self.shortcuts,
        );
        let Some(row) = shown.get(index) else {
            return Err(format!(
                "only {} row{} are shown",
                shown.len(),
                crate::ui::widgets::plural_suffix(shown.len())
            ));
        };
        self.palette.active = index;
        let answer = palette::Answer::of(row);
        self.palette.close();
        match answer {
            palette::Answer::Run(id) => match commands::by_id(id) {
                Some(command) => {
                    self.run_command(command);
                    Ok(())
                }
                None => Err(format!("the registry has no command '{id}'")),
            },
            palette::Answer::Go(target) => {
                self.go_to(target);
                Ok(())
            }
            palette::Answer::Close => Err("the row asks to close the palette".to_string()),
        }
    }

    /// One step of the palette's vocabulary: `open`, `close`, `type=TEXT`, `up`, `down`,
    /// `pick=N` (`palette:` for Ctrl+K, `goto:` for Ctrl+P).
    pub fn palette_step(&mut self, mode: palette::Mode, step: &str) -> Result<(), String> {
        let (verb, rest) = step.split_once('=').unwrap_or((step, ""));
        let verb = verb.trim();
        let value = rest.trim();
        match verb {
            "open" => {
                if !self.palette.open || self.palette.mode != mode {
                    self.open_palette(mode);
                }
                Ok(())
            }
            "close" => {
                self.palette.close();
                Ok(())
            }
            "type" => {
                if !self.palette.open || self.palette.mode != mode {
                    self.open_palette(mode);
                }
                self.palette.query = value.to_string();
                self.palette.active = 0;
                Ok(())
            }
            "down" | "up" => {
                if !self.palette.open || self.palette.mode != mode {
                    self.open_palette(mode);
                }
                self.ensure_corpus();
                let shown = palette::rows(
                    self.palette.mode,
                    &self.palette.query,
                    &self.corpus,
                    &self.shortcuts,
                );
                self.palette
                    .move_active(if verb == "down" { 1 } else { -1 }, shown.len());
                Ok(())
            }
            "pick" => {
                let index: usize = value
                    .parse()
                    .map_err(|_| format!("palette:pick needs a whole number: '{value}'"))?;
                if !self.palette.open || self.palette.mode != mode {
                    self.open_palette(mode);
                }
                self.ensure_corpus();
                self.palette_pick(index)
            }
            other => Err(format!(
                "unknown palette step '{other}' (open, close, type=, up, down, pick=)"
            )),
        }
    }

    /// One step of the shortcut overlay's vocabulary: `open`, `close`, `rebind=ID,CHORD`,
    /// `reset=ID`, `reset-all`.
    pub fn keys_step(&mut self, step: &str) -> Result<(), String> {
        let (verb, rest) = step.split_once('=').unwrap_or((step, ""));
        let verb = verb.trim();
        let value = rest.trim();
        match verb {
            "open" => {
                self.overlay.open = true;
                self.overlay.message = None;
                Ok(())
            }
            "close" => {
                self.overlay.close();
                Ok(())
            }
            "rebind" => {
                let (id, text) = value
                    .split_once(',')
                    .ok_or_else(|| format!("keys:rebind needs ID,CHORD: '{value}'"))?;
                let chord = Chord::parse(text.trim())?;
                let rebound = self.shortcuts.rebind(id.trim(), chord)?;
                self.overlay.message = Some(match rebound.displaced {
                    Some(other) => format!("{id} is now {chord}; {other} lost its key"),
                    None => format!("{} is now {chord}", id.trim()),
                });
                self.overlay.open = true;
                self.save_keys();
                Ok(())
            }
            "reset" => {
                self.shortcuts.reset(value);
                self.save_keys();
                Ok(())
            }
            "reset-all" => {
                self.shortcuts.reset_all();
                self.overlay.message = Some("every command has its default key".to_string());
                self.save_keys();
                Ok(())
            }
            other => Err(format!(
                "unknown keys step '{other}' (open, close, rebind=, reset=, reset-all)"
            )),
        }
    }

    /// Write the settings (the game folder and the key overrides) to the settings file.
    fn save_keys(&mut self) {
        self.settings.keys = self.shortcuts.overrides().clone();
        let saved = self.settings_write();
        if saved.is_ok() {
            self.settings_dirty = false;
        }
        match saved {
            Ok(path) => {
                let changed = self.settings.keys.len();
                self.notice = Some(Notice::Info(if changed == 0 {
                    "Every key is the default again".to_string()
                } else {
                    format!(
                        "{changed} key{} saved to {}",
                        crate::ui::widgets::plural_suffix(changed),
                        path.display()
                    )
                }));
            }
            Err(why) => {
                self.settings_dirty = true;
                self.notice = Some(Notice::Error(format!(
                    "The keys work for this session only: {why}"
                )));
            }
        }
    }

    /// Write the editor settings; the file written, or why it could not be.
    ///
    /// A test never writes the machine's settings file (AGENTS.md: a test must not depend on the
    /// user's application data), so the overrides stay in memory for the run.
    fn settings_write(&self) -> Result<PathBuf, String> {
        #[cfg(test)]
        {
            Ok(PathBuf::from("(in memory)"))
        }
        #[cfg(not(test))]
        {
            let path = self
                .settings_file
                .clone()
                .ok_or_else(|| "the editor has no place to keep settings".to_string())?;
            self.settings.clone().sanitised().save_to(&path)?;
            Ok(path)
        }
    }

    /// The left rail: the owner's sections, the one on show marked.
    fn rail_bar(&mut self, ui: &mut egui::Ui) {
        let active = self.section();
        let badges = chrome::RailBadge::of(&self.problems);
        let mut chosen = None;
        let panel = egui::Panel::left("section-rail")
            .exact_size(RAIL_WIDTH)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(style::EMBER_FORGE.bg0)
                    .inner_margin(egui::Margin::symmetric(2, style::SPACE_2 as i8)),
            )
            .show(ui, |ui| {
                chosen = chrome::rail(ui, active, &badges);
            });
        // The rail's one edge: a line beside it.
        let rect = panel.response.rect;
        ui.painter().vline(
            rect.right() - 0.5,
            rect.y_range(),
            egui::Stroke::new(1.0, style::EMBER_FORGE.line),
        );
        if let Some(section) = chosen {
            self.open_section(section);
        }
    }

    /// The bottom dock: Problems, History, Output, over the workspace only (right of the rail).
    fn dock_bar(&mut self, ui: &mut egui::Ui) {
        let undo = self.undo_state(false);
        let redo = self.undo_state(true);
        let check = self.project_dir().map(|_| {
            "Check the project's files, links, scripts and mod conflicts (it reads the folder)"
        });
        let model = DockModel {
            problems: &self.problems,
            check,
            coverage: (self.tab == Tab::Factions && self.problems.is_checked(Source::Faction))
                .then_some(crate::ui::problems::FACTION_COVERAGE),
            original: self.settings.original_check,
            undo: undo.enabled.then_some(undo.why.as_str()),
            redo: redo.enabled.then_some(redo.why.as_str()),
            history: &self.history,
            joins_history: self.tab_joins_history(),
            log: &self.log,
        };
        let mut state = self.dock;
        let mut response = DockResponse::default();
        let mut panel = egui::Panel::bottom("dock");
        panel = match state.height {
            // A pinned height (the scripted runner sets one for a capture): the dock shows it
            // exactly.
            Some(height) => panel.exact_size(height.clamp(48.0, 640.0)),
            None => panel
                .resizable(true)
                .default_size(DOCK_HEIGHT)
                .size_range(48.0..=480.0),
        };
        let panel = panel
            .frame(egui::Frame::NONE.fill(style::EMBER_FORGE.bg0).inner_margin(
                egui::Margin::symmetric(style::SPACE_2 as i8, style::SPACE_1 as i8),
            ))
            .show(ui, |ui| {
                response = dock::dock(ui, &mut state, &model);
            });
        let rect = panel.response.rect;
        ui.painter().hline(
            rect.x_range(),
            rect.top() + 0.5,
            egui::Stroke::new(1.0, style::EMBER_FORGE.line),
        );
        self.dock = state;
        // The Fix button a Problems row laid out, for a click step's probe (`problems.fix`).
        self.problems_fix_at = response.problems.fix_at;
        if response.undo {
            self.undo();
        }
        if response.redo {
            self.redo();
        }
        if let Some(step) = response.jump {
            self.jump_to_step(step);
        }
        if let Some(on) = response.original {
            self.set_original_check(on);
        }
        if let Some(jump) = response.problems.jump.clone() {
            self.go_to_problem(&jump);
        }
        if let Some(fix) = response.problems.fix.clone() {
            self.apply_fix(fix);
        }
    }

    /// Keep the Output tab's log in step with the editor's messages: a new notice is one line.
    fn follow_notice(&mut self) {
        let current = self.notice.clone();
        if current.is_some() && current != self.log_seen {
            if let Some(notice) = &current {
                let line = if notice.is_error() {
                    LogLine::error(notice.text())
                } else {
                    LogLine::info(notice.text())
                };
                // A scripted run's log names every notice, so a capture's author can tell what a
                // step did without opening the dock.
                if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                    eprintln!("editor: {}", notice.text());
                }
                self.log.push(line);
                // A long session's log is the last 200 lines; the older ones are gone.
                if self.log.len() > 200 {
                    self.log.remove(0);
                }
            }
            self.log_seen = current;
        }
    }

    /// Show one dock tab (`dock:output`), as a click on the tab does.
    pub fn show_dock_tab(&mut self, tab: dock::DockTab) {
        self.dock.tab = tab;
    }

    /// Pin the dock's height (`dock:problems,280`): a capture shows more than the default three
    /// rows. `None` gives the resizable default back.
    pub fn show_dock_height(&mut self, height: Option<f32>) {
        self.dock.height = height;
    }

    /// The heavy loads running now, each with its status line (EDAUD-46): the status bar names
    /// them, and [`Self::cancel_job`] abandons the named one. The package panel's publish has
    /// its own Cancel where it shows.
    pub fn job_lines(&self) -> Vec<(String, &'static str)> {
        let mut out = Vec::new();
        if let Some(job) = self.data.load_job() {
            out.push((job.line(), "database"));
        }
        if let Some(job) = self.data.dbedit.load_job() {
            out.push((job.line(), "raw-database"));
        }
        if let Some(job) = self.campaign.load_job() {
            out.push((job.line(), "campaign"));
        }
        if let Some(job) = self.campaign.progression_job() {
            out.push((job.line(), "chain"));
        }
        if let Some(job) = self.cinematic.load_job() {
            out.push((job.line(), "cutscenes"));
        }
        if let Some(line) = self.particles.load_job_line() {
            out.push((line, "effects"));
        }
        if let Some(line) = self.check_job_line() {
            out.push((line, "check"));
        }
        out
    }

    /// Abandon the heavy load the status bar names (EDAUD-46): the thread's read runs to its
    /// end detached, nothing is applied.
    pub fn cancel_job(&mut self, kind: &str) {
        match kind {
            "database" => self.data.cancel_load(),
            "raw-database" => self.data.dbedit.cancel_load(),
            "campaign" => self.campaign.cancel_load(),
            "chain" => self.campaign.cancel_progression(),
            "cutscenes" => self.cinematic.cancel_load(),
            "effects" => self.particles.cancel_load(),
            "check" => self.cancel_check(),
            _ => {}
        }
    }

    /// Check mod off the UI thread (EDAUD-46): the project's validation reads the mod's files on
    /// its own thread; the result is applied in [`Self::follow_check`].
    pub fn start_check(&mut self, dir: std::path::PathBuf, install: Option<std::path::PathBuf>) {
        self.check_job = Some(crate::background::Job::start(
            "Checking the mod",
            move |report| {
                report.step("reading the project's files");
                crate::package::steps::check_project(&dir, install.as_deref())
            },
        ));
    }

    /// Read the Map tab's object library again (FACTION-01-6): the repair wrote the mod's own
    /// `sql_object.lua`, and the library the open map draws its objects from still holds the
    /// rows it read before. The read runs on its own thread (EDAUD-46's pattern — the scripts
    /// and the install's art are seconds of work); [`Self::follow_map_library`] applies the
    /// result, and the shell builds the viewport's scene with it.
    pub fn start_map_library_reload(&mut self) {
        if self.map_library_job.is_some() {
            return;
        }
        let install = self.install_dir();
        let mod_dir = self.project_dir();
        self.map_library_job = Some(crate::background::Job::start(
            "Reading the object library",
            move |report| {
                report.step("reading the install's object library");
                let install = install.unwrap_or_default();
                let db = crate::catalog::icons::database_of(&install)
                    .ok_or_else(|| "the install's database does not read".to_string())?;
                let art = crate::install::open_art(&install, &db)
                    .map_err(|e| format!("the install's art does not open: {e}"))?;
                report.step("reading the mod's object rows");
                Ok(crate::place::scene::map_library(&art, mod_dir.as_deref()))
            },
        ));
    }

    /// The install check both Undead entrances share (GAMEDATA-UNDEAD item 3a): the example
    /// builds from the player's install, so without a game folder that reads there is nothing
    /// to build from, and both entrances refuse with the same sentence.
    fn undead_example_install(&self) -> Result<(), String> {
        let reads = self
            .install_dir()
            .as_deref()
            .is_some_and(crate::ui::first_run::is_game_folder);
        if reads {
            Ok(())
        } else {
            Err(
                "The Undead example builds from your SpellForce install: set the game folder \
                 in the title bar's Game folder (or on the start page) first, then open the \
                 example."
                    .to_string(),
            )
        }
    }

    /// The Undead example's folder ask, refused with a clear sentence when no install is set
    /// (GAMEDATA-UNDEAD item 3a).
    pub fn undead_example_ask(&mut self) -> Result<(), String> {
        self.undead_example_install()?;
        self.ask_undead_example();
        Ok(())
    }

    /// Build the Undead example into `dir` off the UI thread (EDAUD-46's pattern, GAMEDATA-UNDEAD
    /// item 3a): the recipe and the install are read on the job, the project opens when the job
    /// has ended ([`Self::follow_undead_example`]). Refused with a sentence while a build is
    /// already running, and with a clear sentence when the folder is not empty - the build
    /// never overwrites a modder's own edits.
    pub fn undead_example_start(&mut self, dir: &std::path::Path) -> Result<(), String> {
        if self.undead_job.is_some() {
            return Err(
                "The Undead example is already being built - wait for it to finish \
                        before starting it again."
                    .to_string(),
            );
        }
        self.undead_example_install()?;
        if dir
            .read_dir()
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false)
        {
            return Err(format!(
                "The Undead example builds into an empty folder: {} already holds files, \
                 and the example never overwrites your own edits - pick an empty folder.",
                dir.display()
            ));
        }
        let install = self.install_dir().unwrap_or_default();
        let dir = dir.to_path_buf();
        self.undead_job = Some(crate::background::Job::start(
            "Building the Undead example",
            move |report| {
                report.step("building the example from the recipe and your install");
                crate::faction::undead_example::build(&install, &dir)?;
                Ok(dir)
            },
        ));
        Ok(())
    }

    /// Apply the Undead example's build when its thread has ended: the project it wrote opens
    /// like any other (`Action::OpenPath`, the start page closes). A thread that never started
    /// or died without a result clears the job and says so (EDAUD-46 review).
    pub fn follow_undead_example(&mut self) {
        let Some(job) = self.undead_job.as_mut() else {
            return;
        };
        match job.poll() {
            crate::background::Polled::Running => {}
            crate::background::Polled::Failed(failure) => {
                self.undead_job = None;
                self.notice = Some(Notice::Error(format!(
                    "the Undead example was not built: {}",
                    failure.describe()
                )));
            }
            crate::background::Polled::Done(result) => {
                self.undead_job = None;
                match result {
                    Ok(dir) => {
                        let path = dir.join(crate::faction::undead_example::PROJECT_FILE);
                        self.notice = Some(Notice::Info(format!(
                            "The Undead example is built in {}",
                            dir.display()
                        )));
                        self.act(Action::OpenPath(path));
                    }
                    Err(why) => {
                        self.notice = Some(Notice::Error(format!(
                            "the Undead example was not built: {why}"
                        )));
                    }
                }
            }
        }
    }

    /// Apply the re-read object library when its thread has ended (the shell builds the scene
    /// with it). A thread that never started or died without a result clears the job and says
    /// so; the drawing keeps the library it had.
    pub fn follow_map_library(&mut self) {
        let Some(job) = self.map_library_job.as_mut() else {
            return;
        };
        match job.poll() {
            crate::background::Polled::Running => {}
            crate::background::Polled::Failed(failure) => {
                self.map_library_job = None;
                self.notice = Some(Notice::Error(format!(
                    "the object library was not read again: {}",
                    failure.describe()
                )));
            }
            crate::background::Polled::Done(result) => {
                self.map_library_job = None;
                match result {
                    Ok(library) => {
                        self.map_library = Some(std::sync::Arc::new(library));
                    }
                    Err(why) => {
                        self.notice = Some(Notice::Error(format!(
                            "the object library was not read again: {why}"
                        )));
                    }
                }
            }
        }
    }

    /// Apply the check's result when its thread has ended, and chain the original check when the
    /// settings ask for one (EDAUD-46). A thread that never started or died without a result (a
    /// panic included) clears the job and says so (EDAUD-46 review).
    pub fn follow_check(&mut self, original_check: bool) {
        let Some(job) = self.check_job.as_mut() else {
            return;
        };
        match job.poll() {
            crate::background::Polled::Running => {}
            crate::background::Polled::Failed(failure) => {
                self.check_job = None;
                self.notice = Some(Notice::Error(format!(
                    "the check failed: {}",
                    failure.describe()
                )));
            }
            crate::background::Polled::Done(checked) => {
                self.check_job = None;
                self.apply_check(checked, original_check);
            }
        }
    }

    /// Apply the chained original check's rows when its thread has ended (EDAUD-46). A thread
    /// that never started or died without a result clears the job and says so (EDAUD-46 review).
    pub fn follow_original_check(&mut self) {
        let Some(job) = self.original_job.as_mut() else {
            return;
        };
        match job.poll() {
            crate::background::Polled::Running => {}
            crate::background::Polled::Failed(failure) => {
                self.original_job = None;
                self.notice = Some(Notice::Error(format!(
                    "the original check failed: {}",
                    failure.describe()
                )));
            }
            crate::background::Polled::Done(rows) => {
                self.original_job = None;
                self.problems
                    .set(crate::ui::problems::Source::Original, rows);
            }
        }
    }

    /// Wait for the check's threads and apply everything: the shell's scripted path uses this,
    /// so the run's next steps see the Problems list (EDAUD-46).
    pub fn check_finish(&mut self, original_check: bool) {
        if let Some(job) = self.check_job.take() {
            if let Some(checked) = job.finish() {
                self.apply_check(checked, original_check);
            }
        }
        if let Some(job) = self.original_job.take() {
            if let Some(rows) = job.finish() {
                self.problems
                    .set(crate::ui::problems::Source::Original, rows);
            }
        }
    }

    /// The running check the status bar names (EDAUD-46).
    pub fn check_job_line(&self) -> Option<String> {
        if let Some(job) = &self.check_job {
            return Some(job.line());
        }
        self.original_job.as_ref().map(|job| job.line())
    }

    /// Abandon a running check: the threads' reads run to their end detached, nothing is
    /// applied (EDAUD-46).
    pub fn cancel_check(&mut self) {
        if let Some(job) = self.check_job.as_mut() {
            job.cancel();
        }
        self.check_job = None;
        if let Some(job) = self.original_job.as_mut() {
            job.cancel();
        }
        self.original_job = None;
    }

    /// Abandon every heavy load at once (EDAUD-46 review): the results were read for the
    /// project, mod folder or game folder that was open when they started, so a change of any
    /// of those must not apply them into the project that replaced it. The threads' reads run
    /// to their end detached, nothing is applied.
    pub fn abandon_heavy_loads(&mut self) {
        self.cancel_check();
        self.data.cancel_load();
        self.data.dbedit.cancel_load();
        self.campaign.cancel_load();
        self.campaign.cancel_progression();
        self.cinematic.cancel_load();
        self.particles.cancel_load();
        self.package.cancel_publish();
    }

    /// A finished check: the log line per finding, the counts and the Problems dock; the
    /// original check's threads read the database and run the rules (EDAUD-46).
    fn apply_check(&mut self, checked: crate::package::steps::CheckReport, original_check: bool) {
        for finding in &checked.report.findings {
            eprintln!(
                "editor: check {:?} {}: {}",
                finding.severity, finding.subject, finding.message
            );
        }
        let summary = checked.summary();
        eprintln!("editor: {summary}");
        let dir = checked
            .project_file
            .as_deref()
            .map(crate::package::validate::project_dir)
            .unwrap_or_default();
        let checked_project = checked.project_file.is_some();
        self.set_check(checked.report, &dir);
        if checked_project && original_check {
            // The original rules' base is the open document's baseline (the player's database);
            // without one the thread reads the install's own GameData.cff. The baseline clone
            // copies parsed tables in memory, and it is the price of reading nothing twice.
            let base = self
                .data
                .dbedit
                .doc
                .as_ref()
                .map(|doc| doc.baseline().clone());
            let install = self.install_dir();
            self.original_job = Some(crate::background::Job::start(
                "Checking the original",
                move |report| {
                    report.step("reading the original database");
                    let loaded = match (&base, &install) {
                        (None, Some(install)) => sf_data::Database::load(
                            &crate::install::data_dir(install).join("GameData.cff"),
                        )
                        .ok(),
                        _ => None,
                    };
                    let base = base.as_ref().or(loaded.as_ref());
                    match crate::original::check(&dir, install.as_deref(), base) {
                        Ok(notes) => {
                            for note in &notes {
                                eprintln!("editor: original check: {}", note.line());
                            }
                            crate::original::problems(&notes, &dir)
                        }
                        Err(e) => vec![crate::ui::problems::Problem::new(
                            crate::ui::problems::Severity::Error,
                            crate::ui::problems::Source::Original,
                            "original",
                            format!("the check could not run: {e}"),
                        )],
                    }
                },
            ));
        } else {
            self.problems.clear(crate::ui::problems::Source::Original);
        }
    }

    /// Take a finished `Check mod` into the Problems service: its rows replace the package
    /// source's, and the status line counts the whole Problems list.
    pub fn set_check(&mut self, report: crate::package::validate::Report, dir: &std::path::Path) {
        let blocking = report.blocks_export();
        self.problems.set(
            Source::Package,
            crate::package::validate::problems(&report, dir),
        );
        // Only the package's own blocking finding makes the check itself an error (a scripted
        // step fails on a new error notice); `follow_check_notice` then follows the list.
        let notice = self.check_notice_of(blocking);
        self.notice = Some(notice.clone());
        self.check_notice = Some(notice);
        self.dock.tab = dock::DockTab::Problems;
    }

    /// The status line of a check: the counts of the one Problems list.
    fn check_notice_of(&self, error: bool) -> Notice {
        let counts = self.problems.counts();
        let line = format!(
            "check: {} error{}, {} warning{}, {} note{}",
            counts.errors,
            crate::ui::widgets::plural_suffix(counts.errors),
            counts.warnings,
            crate::ui::widgets::plural_suffix(counts.warnings),
            counts.infos,
            crate::ui::widgets::plural_suffix(counts.infos)
        );
        if error {
            Notice::Error(line)
        } else {
            Notice::Info(line)
        }
    }

    /// While the status line shows a check's counts, keep them those of the Problems list: a live
    /// source (a typed script error, say) changes the list after the check ran. Any other
    /// message ends this.
    fn follow_check_notice(&mut self) {
        if self.check_notice.is_none() || self.notice != self.check_notice {
            self.check_notice = None;
            return;
        }
        let now = self.check_notice_of(self.problems.counts().errors > 0);
        if self.check_notice.as_ref().map(Notice::text) != Some(now.text()) {
            self.notice = Some(now.clone());
            self.check_notice = Some(now);
        }
    }

    /// Whether an undo (`redo` false) or a redo can do anything, with the sentence to show.
    ///
    /// The Map tab has two histories: e-mapview's terrain journal (heights, tiles, water, in the
    /// order they were made) and e-place's placement history. [`Journal`] says which one took the
    /// last edit; the tooltip names it.
    fn undo_state(&self, redo: bool) -> Quick {
        let verb = if redo { "Redo" } else { "Undo" };
        let shortcut = self.key_of(if redo { "edit.redo" } else { "edit.undo" });
        let possible = |ok: bool, what: &str| {
            if ok {
                Quick::on(format!("{verb} the last {what} edit ({shortcut})"))
            } else {
                Quick::off(format!(
                    "No {what} edit to {} ({shortcut})",
                    verb.to_ascii_lowercase()
                ))
            }
        };
        // An editor that joined the project History names the step Ctrl+Z / Ctrl+Y would take,
        // whichever editor made it.
        if self.tab_joins_history() {
            let step = if redo {
                self.history.redo_step()
            } else {
                self.history.undo_step()
            };
            if let Some(step) = step {
                return Quick::on(format!(
                    "{verb} \u{201c}{}\u{201d} ({}, {shortcut})",
                    step.name(),
                    step.owner().title()
                ));
            }
        }
        match self.tab {
            Tab::Map => {
                if !self.terrain.has_map() {
                    return Quick::off("Open a map to undo an edit on it");
                }
                let terrain = if redo {
                    self.terrain.can_redo()
                } else {
                    self.terrain.can_undo()
                };
                let placements = if redo {
                    self.place.can_redo()
                } else {
                    self.place.can_undo()
                };
                match self.journal.last() {
                    MapEdit::Placements if placements => {
                        Quick::on(format!("{verb} the last placement edit ({shortcut})"))
                    }
                    MapEdit::Terrain if terrain => match self.terrain.last_edit() {
                        Some(kind) if !redo => Quick::on(format!(
                            "{verb} the last {} edit ({shortcut})",
                            kind.label().to_ascii_lowercase()
                        )),
                        _ => Quick::on(format!("{verb} the map's last edit ({shortcut})")),
                    },
                    _ if terrain || placements => {
                        let what = if placements && !terrain {
                            "placement"
                        } else {
                            "map"
                        };
                        Quick::on(format!("{verb} the last {what} edit ({shortcut})"))
                    }
                    _ => Quick::off(format!(
                        "No map edit to {} ({shortcut})",
                        verb.to_ascii_lowercase()
                    )),
                }
            }
            Tab::Data | Tab::Factions => possible(
                self.data
                    .dbedit
                    .doc
                    .as_ref()
                    .is_some_and(crate::dbedit::model::TableDoc::can_undo),
                "table",
            ),
            // The tab joins the project History (UX-16); this arm answers only when the list has
            // no step, and it names the editor instead of a private row that no longer exists.
            Tab::Spells => Quick::off(format!(
                "No spell edit to {} ({shortcut})",
                verb.to_ascii_lowercase()
            )),
            Tab::Scripts => {
                if self.script.readonly {
                    Quick::off("This is the game's script: type in it to make your mod's copy")
                } else {
                    possible(self.script.buffer.can_undo(), "script")
                }
            }
            Tab::Campaign => {
                // The editor has joined the project History (UX-18); this arm answers only when
                // the history has no step yet and names the editor's own stack.
                possible(self.campaign.can_undo(), "campaign")
            }
            // The tab joins the project History (EDT-06); this arm answers only when the list
            // has no step.
            Tab::Particles => Quick::off(format!(
                "No effect edit to {} ({shortcut})",
                verb.to_ascii_lowercase()
            )),
            Tab::Cinematics => {
                if redo {
                    possible(self.cinematic.can_redo(), "cutscene")
                } else {
                    possible(self.cinematic.can_undo(), "cutscene")
                }
            }
            Tab::ModSettings | Tab::Settings => {
                Quick::off("There is nothing to undo in the settings")
            }
            // The hub's edits write the mod at once (a skin replacement) or have no stack of
            // their own; the layout tool's edits wait for Save but keep no undo.
            Tab::Assets => Quick::off("There is nothing to undo in the assets"),
        }
    }

    /// The Ctrl+O key: the same as File → Open project. The shell's key code calls this.
    pub fn request_open(&mut self) {
        self.ask_load();
    }

    /// Open the Assets hub on a page (the rail item, an old script name, a step).
    pub fn open_assets_page(&mut self, page: crate::assets::Page) {
        self.assets.open_page(page);
        self.select_tab(Tab::Assets);
        self.section = Some(Section::Assets);
        self.start_open = false;
    }

    /// Open the import panel: the Assets hub's Import page (it used to open as a window).
    pub fn open_import(&mut self) {
        self.open_assets_page(crate::assets::Page::Import);
        self.act(Action::ImportOpened);
    }

    /// Every editor whose work waits for Save (UX-07), in the order the Save writes them. A new
    /// project that has no file yet and no edit lists nothing: it is [`Self::never_saved`].
    pub fn dirty_items(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        if self.dirty {
            out.push("project");
        }
        if self.terrain.is_dirty() || self.place.has_unsaved_edits() {
            out.push("map");
        }
        if self.data.has_unsaved() {
            out.push("game data");
        }
        if self.faction.ai.has_unsaved() {
            out.push("AI profiles");
        }
        if self.script.buffer.is_dirty() && !self.script.readonly {
            out.push("script");
        }
        if self.campaign.has_unsaved() {
            out.push("campaign");
        }
        // The saved-game quest book is written by its own Write under the one Save (EDAUD-01).
        if self.savequest.has_unsaved() {
            out.push("save game");
        }
        if self.particles.has_unsaved() {
            out.push("effects");
        }
        if self.uilayout.has_unsaved() {
            out.push("UI layout");
        }
        if crate::staged::pending_count() > 0 {
            out.push("edited files");
        }
        out
    }

    /// Whether there is unsaved work: a changed project, a changed map, or any editor's edit
    /// that waits for the one Save.
    pub fn has_unsaved(&self) -> bool {
        !self.dirty_items().is_empty()
    }

    /// Whether the project has no file yet. Nothing is lost with it while nothing was edited,
    /// but Save has something to do: name the file.
    pub fn never_saved(&self) -> bool {
        self.path.is_none()
    }

    /// Whether the one Save would do anything.
    pub fn can_save(&self) -> bool {
        self.has_unsaved() || self.never_saved()
    }

    /// Undo on the active tab. An editor that has joined the project History (Maps, Game data,
    /// Factions, Spells, Cutscenes, Campaign, Scripts, Effects) takes the last project step,
    /// whichever editor made it.
    pub fn undo(&mut self) -> bool {
        if self.tab_joins_history() {
            return self.history_undo();
        }
        match self.tab {
            Tab::Map => self.map_undo(false),
            Tab::Data | Tab::Factions => self
                .data
                .dbedit
                .doc
                .as_mut()
                .is_some_and(crate::dbedit::model::TableDoc::undo),
            // Reached only if the Spells tab ever stops joining the project History; today its
            // Ctrl+Z goes through `history_undo`.
            Tab::Spells => self.data.spells_mut().undo(),
            Tab::Scripts => self.script.undo(),
            Tab::Campaign => self.campaign.undo(),
            Tab::Particles => self.particles.undo(),
            Tab::Cinematics => match self.cinematic.undo() {
                Ok(()) => true,
                Err(e) => {
                    self.failed(e);
                    false
                }
            },
            Tab::ModSettings | Tab::Settings => {
                self.off("there is nothing to undo in the settings")
            }
            Tab::Assets => self.off("there is nothing to undo in the assets"),
        }
    }

    /// Redo on the active tab: the mirror of [`Self::undo`].
    pub fn redo(&mut self) -> bool {
        if self.tab_joins_history() {
            return self.history_redo();
        }
        match self.tab {
            Tab::Map => self.map_undo(true),
            Tab::Data | Tab::Factions => self
                .data
                .dbedit
                .doc
                .as_mut()
                .is_some_and(crate::dbedit::model::TableDoc::redo),
            // The mirror of the undo arm above.
            Tab::Spells => self.data.spells_mut().redo(),
            Tab::Scripts => self.script.redo(),
            // The quest book's undo stack is the campaign editor's; the project History routes it
            // (UX-18), so this arm is only reached when the tab does not join it.
            Tab::Campaign => self.campaign.redo(),
            Tab::Particles => self.particles.redo(),
            Tab::Cinematics => match self.cinematic.redo() {
                Ok(()) => true,
                Err(e) => {
                    self.failed(e);
                    false
                }
            },
            Tab::ModSettings | Tab::Settings => {
                self.off("there is nothing to redo in the settings")
            }
            Tab::Assets => self.off("there is nothing to redo in the assets"),
        }
    }

    /// Whether the active tab's editor feeds the project History (so undo/redo act on it): the
    /// Map tab (both the terrain and the placement stacks), the Game data tab (which hosts the
    /// Factions view too), the Spells editor (UX-16), the Cutscenes tab, the Campaign editor
    /// (UX-18), the Scripts editor (UX-19) and the Effects editor (EDT-06).
    fn tab_joins_history(&self) -> bool {
        matches!(
            self.tab,
            Tab::Map
                | Tab::Data
                | Tab::Factions
                | Tab::Spells
                | Tab::Cinematics
                | Tab::Campaign
                | Tab::Scripts
                | Tab::Particles
                // The Assets hub's licence steps and the Project page's typed fields join too
                // (EDAUD-06); their undo is no longer the plain refusal.
                | Tab::Assets
                | Tab::ModSettings
        )
    }

    /// Undo the project history's last step on the stack that owns it.
    fn history_undo(&mut self) -> bool {
        self.follow_edits();
        if !self.history.can_undo() {
            return self.off("there is nothing in the project history to undo");
        }
        let Some(step) = self.history.undo_step().cloned() else {
            return false;
        };
        let mut refused: Option<String> = None;
        let done = match step.owner() {
            Owner::MapTerrain => {
                if self.terrain.has_map() {
                    let done = self.terrain.undo();
                    self.journal.note(MapEdit::Terrain);
                    done
                } else {
                    false
                }
            }
            Owner::MapPlacements => {
                let done = match self.terrain.map.as_mut() {
                    Some(map) => self.place.undo(map),
                    None => false,
                };
                self.journal.note(MapEdit::Placements);
                done
            }
            Owner::GameData | Owner::Faction => self
                .data
                .dbedit
                .doc
                .as_mut()
                .is_some_and(crate::dbedit::model::TableDoc::undo),
            // The AI profiles are a document of their own (EDITOR-FACTION-14).
            Owner::FactionAi => {
                let done = self.faction.ai.undo();
                self.data.dbedit.bump();
                done
            }
            // The spell editor's own document (UX-16).
            Owner::Spells => self.data.spells_mut().undo(),
            Owner::Cutscene => match self.cinematic.undo() {
                Ok(()) => true,
                Err(error) => {
                    refused = Some(error);
                    false
                }
            },
            Owner::Campaign => self.campaign.undo(),
            Owner::Scripts => self.script.undo(),
            Owner::Effect => {
                let done = self.particles.undo();
                self.data.spells_mut().refresh_cues();
                done
            }
            // The saved-game quest book (EDAUD-02): its edits are routed like every other
            // editor's, so the Campaign tab's Ctrl+Z reaches the book too.
            Owner::SaveGame => self.savequest.undo(),
            // The project file's fields (EDAUD-06): only the fields the committed session
            // changed go back; the current values wait on the redo stack. The edit stays
            // unsaved until one Save.
            Owner::Project => match self.project_undo.pop() {
                Some(delta) => {
                    delta.apply(&mut self.project, false);
                    self.project_redo.push(delta);
                    true
                }
                None => false,
            },
            // The import records' licence write (EDAUD-06): the manifest before the batch
            // licence is restored; the catalogue re-reads its records.
            Owner::Assets => {
                let done = self.assets.undo_licence();
                if done {
                    self.import.invalidate_finished();
                }
                done
            }
        };
        if !done {
            self.notice = Some(Notice::Error(refused.unwrap_or_else(|| {
                format!(
                    "The {} editor no longer holds that edit: {}",
                    step.owner().title(),
                    step.name()
                )
            })));
            return false;
        }
        self.history.step_back();
        if !step.owner().is_map() {
            self.notice = Some(Notice::Info(format!("Undid: {}", step.name())));
        }
        true
    }

    /// Redo the project history's next step on the stack that owns it.
    fn history_redo(&mut self) -> bool {
        self.follow_edits();
        if !self.history.can_redo() {
            return self.off("there is nothing to redo");
        }
        let Some(step) = self.history.redo_step().cloned() else {
            return false;
        };
        let mut refused: Option<String> = None;
        let done = match step.owner() {
            Owner::MapTerrain => {
                if self.terrain.has_map() {
                    let done = self.terrain.redo();
                    self.journal.note(MapEdit::Terrain);
                    done
                } else {
                    false
                }
            }
            Owner::MapPlacements => {
                let done = match self.terrain.map.as_mut() {
                    Some(map) => self.place.redo(map),
                    None => false,
                };
                self.journal.note(MapEdit::Placements);
                done
            }
            Owner::GameData | Owner::Faction => self
                .data
                .dbedit
                .doc
                .as_mut()
                .is_some_and(crate::dbedit::model::TableDoc::redo),
            Owner::FactionAi => {
                let done = self.faction.ai.redo();
                self.data.dbedit.bump();
                done
            }
            // The spell editor's own document (UX-16).
            Owner::Spells => self.data.spells_mut().redo(),
            Owner::Cutscene => match self.cinematic.redo() {
                Ok(()) => true,
                Err(error) => {
                    refused = Some(error);
                    false
                }
            },
            Owner::Campaign => self.campaign.redo(),
            Owner::Scripts => self.script.redo(),
            Owner::Effect => {
                let done = self.particles.redo();
                self.data.spells_mut().refresh_cues();
                done
            }
            // The mirror of the undo arm above (EDAUD-02).
            Owner::SaveGame => self.savequest.redo(),
            // The mirror of the project arm above (EDAUD-06).
            Owner::Project => match self.project_redo.pop() {
                Some(delta) => {
                    delta.apply(&mut self.project, true);
                    self.project_undo.push(delta);
                    true
                }
                None => false,
            },
            // The mirror of the assets arm above (EDAUD-06).
            Owner::Assets => {
                let done = self.assets.redo_licence();
                if done {
                    self.import.invalidate_finished();
                }
                done
            }
        };
        if !done {
            self.notice = Some(Notice::Error(refused.unwrap_or_else(|| {
                format!(
                    "The {} editor no longer holds that edit: {}",
                    step.owner().title(),
                    step.name()
                )
            })));
            return false;
        }
        self.history.step_forward();
        if !step.owner().is_map() {
            self.notice = Some(Notice::Info(format!("Redid: {}", step.name())));
        }
        true
    }

    /// Make step `index` of the project history the last applied one: undo down to it or redo up
    /// to it, then show the editor that owns it.
    pub fn jump_to_step(&mut self, index: usize) -> bool {
        self.follow_edits();
        let Some(plan) = self.history.plan(index) else {
            return self.off("there is no such step in the project history");
        };
        for _ in 0..plan.undo {
            if !self.history_undo() {
                return false;
            }
        }
        for _ in 0..plan.redo {
            if !self.history_redo() {
                return false;
            }
        }
        let Some(step) = self.history.steps().get(index).cloned() else {
            return false;
        };
        let route = step.owner().route();
        match Section::ALL
            .into_iter()
            .find(|section| section.route() == Some(route))
        {
            Some(section) => self.open_section(section),
            None => self.open_route(route),
        }
        self.notice = Some(Notice::Info(format!(
            "Jumped to step {} of {}: {}",
            index + 1,
            self.history.len(),
            step.name()
        )));
        true
    }

    /// Undo (or redo) the map's last edit: the history the journal names, else the other one when
    /// the named one has nothing left (e-mapview's terrain journal, or e-place's placements).
    fn map_undo(&mut self, redo: bool) -> bool {
        if !self.terrain.has_map() {
            return self.off("open a map to undo an edit on it");
        }
        let terrain_can = if redo {
            self.terrain.can_redo()
        } else {
            self.terrain.can_undo()
        };
        let place_can = if redo {
            self.place.can_redo()
        } else {
            self.place.can_undo()
        };
        let placements = match self.journal.last() {
            MapEdit::Placements => place_can || !terrain_can,
            MapEdit::Terrain => !terrain_can && place_can,
        };
        if placements {
            let Some(map) = self.terrain.map.as_mut() else {
                return false;
            };
            let done = if redo {
                self.place.redo(map)
            } else {
                self.place.undo(map)
            };
            if !done {
                self.notice = Some(Notice::Info(
                    "Nothing left to undo in the placements".into(),
                ));
            }
            self.journal.note(MapEdit::Placements);
            return done;
        }
        let done = if redo {
            self.terrain.redo()
        } else {
            self.terrain.undo()
        };
        if !done {
            self.notice = Some(Notice::Info("Nothing to undo on the map".to_string()));
        }
        self.journal.note(MapEdit::Terrain);
        self.follow_terrain_notice();
        done
    }

    /// Say in the status line that an action had nowhere to go.
    fn off(&mut self, why: &str) -> bool {
        self.notice = Some(Notice::Info(why.to_string()));
        false
    }

    /// Ask for a save (the title bar's Save, Ctrl+S): the project and the map.
    pub fn request_save(&mut self) {
        self.act(Action::SaveProject);
    }

    /// Follow the map between frames: a new map resets the tile watch and the journal, the placed
    /// set follows the map's records, and a tile stroke is timed (the shell measures the ground's
    /// rebuild from [`MapTab::paint_started`]).
    fn watch_map(&mut self) {
        let seen = self
            .terrain
            .map
            .as_ref()
            .map(|map| (map.source.clone(), map.side()));
        if seen != self.map_seen {
            self.map_seen = seen;
            self.journal.forget();
            self.forget_map_history();
            // Another map (or none) is not the one the pick was asked on (EDAUD-23).
            self.disarm_cell_pick();
            if let Some(map) = self.terrain.map.as_ref() {
                let (side, tiles) = (map.side(), map.tiles().tiles().to_vec());
                self.map_tab.opened(side, &tiles);
            }
            self.placed = map_tab::placed_set(&self.place);
            return;
        }
        let Some(map) = self.terrain.map.as_ref() else {
            return;
        };
        if let Some(changes) = self.map_tab.tiles.changed(map.tiles().tiles()) {
            self.map_tab.paint_cells = changes.count();
            self.map_tab.paint_started = Some(std::time::Instant::now());
            self.map_tab.quads_changed = changes.quads;
        }
        // The placements are edited in the right bar and on the map: the filter follows.
        self.placed = map_tab::placed_set(&self.place);
    }

    /// The status line's autosave word: how long ago the newest snapshot of the open project was
    /// written; `None` while there is no snapshot (or no project).
    fn autosave_line(&self, now: u64) -> Option<String> {
        if self.no_project() {
            return None;
        }
        let newest = self.snapshots.first()?;
        Some(format!(
            "autosaved {}",
            settings::when_label(newest.meta.created, now)
        ))
    }

    /// The status line: the game data's state, the project, the selection, then the language and
    /// the editor's last message at the right edge.
    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let install = self.install_dir();
        let no_project = self.no_project();
        let section = self.section();
        let selected = if no_project {
            "Start page"
        } else {
            section.map_or(self.tab.title(), Section::title)
        };
        let about = if no_project {
            "Recent projects, templates and the game folder"
        } else {
            section.map_or_else(|| self.tab.summary(), Section::summary)
        };
        let project_line = if no_project {
            "No project open".to_string()
        } else {
            self.project_line()
        };
        let notice_error = self.notice.as_ref().is_some_and(Notice::is_error);
        let full_notice = self
            .notice
            .as_ref()
            .map(|notice| notice.text().to_string())
            .unwrap_or_else(|| "ready".to_string());
        let language = crate::ui::language_name(usize::from(self.settings.language));
        egui::Panel::bottom("status")
            .exact_size(STATUS_BAR_HEIGHT)
            .frame(
                egui::Frame::NONE
                    .fill(style::EMBER_FORGE.bg0)
                    .inner_margin(egui::Margin::symmetric(style::SPACE_3 as i8, 2)),
            )
            .show(ui, |ui| {
                // Two columns that never overlap: the state words get what the language and the
                // notice leave. Both columns clip to their own rect, so a label that is still too
                // wide is cut at its column's edge instead of being drawn over its neighbour
                // (EDT-11's status-line row, round 25).
                let total = ui.available_width();
                let height = ui.available_height();
                let font = egui::TextStyle::Small.resolve(ui.style());
                let language_width = status_text_width(ui, &language, &font);
                // A message may take 45 % of the bar at most: a long file path is elided in its
                // middle instead of pushing the state words out or over them. The 70 % cap on
                // the whole right column can leave it less than that on a narrow bar, so the
                // notice is elided to the room the column really has.
                let wanted = ((total - language_width) * 0.45).clamp(120.0, total * 0.55);
                let budget = notice_room(total, language_width, wanted);
                let notice_text = elide_notice(ui, &full_notice, budget, &font);
                let notice_width = status_text_width(ui, &notice_text, &font);
                let (left_width, _right_width) =
                    status_columns(total, language_width, notice_width);
                // The bar's own layout is top-down; the two columns sit side by side in one row.
                // The left column is capped and clipped; the right one (language, then the
                // message) takes the rest and lays out from its right edge, so the message stays
                // at the bar's right and can never reach back over the state words.
                ui.horizontal_centered(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(left_width, height),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                            ui.spacing_mut().item_spacing.x = style::SPACE_2;
                            match &install {
                                Some(_) => {
                                    ui.label(
                                        Icon::Check.rich(style::ICON_SMALL, style::EMBER_FORGE.ok),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new("Game data loaded")
                                                .small()
                                                .color(style::EMBER_FORGE.ok),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(
                                        "The install's GameData.cff, its art and its scripts are \
                                     readable",
                                    );
                                }
                                None => {
                                    ui.label(
                                        Icon::Alert
                                            .rich(style::ICON_SMALL, style::EMBER_FORGE.warn),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new("No game folder yet")
                                                .small()
                                                .color(style::EMBER_FORGE.warn),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(
                                        "Choose your SpellForce folder above to read its data",
                                    );
                                }
                            }
                            ui.separator();
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(selected)
                                        .small()
                                        .strong()
                                        .color(style::EMBER_FORGE.dim),
                                )
                                .truncate(),
                            )
                            .on_hover_text(about);
                            ui.separator();
                            let project_label = ui.add(
                                egui::Label::new(
                                    egui::RichText::new(project_line)
                                        .small()
                                        .color(style::EMBER_FORGE.dim),
                                )
                                .truncate(),
                            );
                            if let Some(path) = &self.path {
                                let _ = project_label.on_hover_text(path.display().to_string());
                            }
                            if let Some(line) = self.autosave_line(settings::now_secs()) {
                                ui.separator();
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(line)
                                            .small()
                                            .color(style::EMBER_FORGE.mute),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(
                                    "The newest snapshot in the mod's .autosave folder \
                                 (Settings: Autosave)",
                                );
                            }
                            // The heavy loads running now, each named with its progress, and
                            // the Cancel that abandons its result (EDAUD-46).
                            for (line, kind) in self.job_lines() {
                                ui.separator();
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(line)
                                            .small()
                                            .color(style::EMBER_FORGE.warn),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(
                                    "The read runs off the UI thread; the window stays live",
                                );
                                if ui.small_button("Cancel").clicked() {
                                    self.cancel_job(kind);
                                }
                            }
                            if self.tab == Tab::Map && !no_project {
                                ui.separator();
                                if let Some(kind) = self.terrain.last_edit() {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(format!(
                                                "last edit: {}",
                                                kind.label()
                                            ))
                                            .small()
                                            .color(style::EMBER_FORGE.mute),
                                        )
                                        .truncate(),
                                    );
                                } else if self.place.can_undo() {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(format!(
                                                "last edit: {}",
                                                self.journal.last().label()
                                            ))
                                            .small()
                                            .color(style::EMBER_FORGE.mute),
                                        )
                                        .truncate(),
                                    );
                                }
                                if let Some(held) = self.place.held.as_ref() {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(format!("holding {}", held.name))
                                                .small()
                                                .color(style::EMBER_FORGE.mute),
                                        )
                                        .truncate(),
                                    );
                                }
                                if self.terrain.has_map() {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(format!(
                                                "{} placed row{}",
                                                self.placed.len(),
                                                crate::ui::widgets::plural_suffix(
                                                    self.placed.len()
                                                )
                                            ))
                                            .small()
                                            .color(style::EMBER_FORGE.mute),
                                        )
                                        .truncate(),
                                    );
                                }
                                if let Some(line) = self.map_tab.paint_line() {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(line)
                                                .small()
                                                .color(style::EMBER_FORGE.mute),
                                        )
                                        .truncate(),
                                    );
                                }
                            }
                        },
                    );
                    // The right column: the table language the editor reads, then the last message
                    // (its path elided in the middle; the full words are on the hover).
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                        ui.spacing_mut().item_spacing.x = style::SPACE_2;
                        // No `truncate()` here: it makes the label take the whole remaining
                        // width and draw left-aligned, which pushed the message to the left
                        // edge of its column. The text is already elided to fit; the column's
                        // clip rect is the final guard.
                        ui.add(egui::Label::new(
                            egui::RichText::new(language)
                                .small()
                                .color(style::EMBER_FORGE.mute),
                        ))
                        .on_hover_text(
                            "The language the text table is read in (Settings: Editor, \
                             Language)",
                        );
                        ui.separator();
                        let response = ui.add(notice_label(
                            &notice_text,
                            notice_error,
                            self.notice.is_none(),
                        ));
                        if notice_text != full_notice {
                            response.on_hover_text(full_notice);
                        }
                    });
                });
            });
    }

    /// The Map tab's two panes (UX-15): the palette on the left, the contextual inspector on the
    /// right. Both are drawn in the shell's side bars; the floating controls over the view and the
    /// toolbar row belong to the centre ([`Editor::centre`]).
    fn map_bars(&mut self, ui: &mut egui::Ui) {
        let mut bars = self.bars.clone();
        let mut edited = false;
        bars::side_bar(ui, Side::Left, &mut bars.left, |ui| {
            let map = self.terrain.map.as_ref();
            let _ = map_tab::palette_pane(ui, &mut self.place, &mut self.catalog, map);
        });
        bars::side_bar(ui, Side::Right, &mut bars.right, |ui| {
            let answer = map_tab::inspector(ui, &mut self.terrain, &mut self.place, &mut self.data);
            edited |= answer.edited;
        });
        self.bars = bars;
        if edited {
            self.follow_terrain_notice();
            self.journal.note(MapEdit::Placements);
        }
    }

    /// One step of the tool strip's vocabulary (`strip:paint`, `strip:startpoints`,
    /// `strip:select`): the same call the strip's click makes, so a capture drives the real path
    /// (UX-15).
    pub fn strip_step(&mut self, text: &str) {
        match crate::terrain::tool_strip::MapTool::from_name(text) {
            Some(tool) => {
                crate::terrain::tool_strip::pick(tool, &mut self.terrain, &mut self.place);
                self.notice = Some(Notice::Info(format!("tool: {}", tool.label())));
            }
            None => self.failed(format!("scripted strip: {text:?} is not a map tool")),
        }
    }

    /// The active tab's view (or the start page while it is on show).
    fn centre(&mut self, ui: &mut egui::Ui) {
        let margin = if self.tab == Tab::Map && !self.start_open {
            0.0
        } else {
            style::SPACE_3
        };
        if self.start_open {
            let install = self.install_dir();
            let install_reads = install
                .as_deref()
                .is_some_and(crate::ui::first_run::is_game_folder);
            let view = start::PageView {
                recent: &self.settings.recent,
                install: install.as_deref(),
                install_reads,
                // A project is always there behind the page: a saved one or the new one.
                has_project: true,
                now: settings::now_secs(),
            };
            let mut action = None;
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::NONE
                        .fill(style::EMBER_FORGE.bg1)
                        .inner_margin(egui::Margin::same(margin as i8)),
                )
                .show(ui, |ui| {
                    action = start::page(ui, &view, &mut self.start_undead_button);
                });
            match action {
                Some(start::Action::NewProject) => self.open_new_project(Template::Blank),
                Some(start::Action::NewProjectWith(template)) => self.open_new_project(template),
                Some(start::Action::OpenProject) => self.act(Action::OpenProject),
                Some(start::Action::OpenMap) => self.act(Action::OpenMap),
                Some(start::Action::OpenRecent(path)) => self.act(Action::OpenPath(path)),
                Some(start::Action::OpenUndeadExample) => self.act(Action::UndeadExample),
                Some(start::Action::Settings) => self.open_settings(),
                None => {}
            }
            return;
        }
        let tab = self.tab;
        // The Map tab's rectangle is the 3-D view: the shell blits the scene into the surface
        // before this egui pass, so the panel must leave the rectangle unpainted — then the map
        // shows through and every egui window, popup and tooltip drawn above the viewport stays
        // visible. A Map tab with no map keeps the panel fill for its empty state.
        let frame = if tab == Tab::Map && self.terrain.has_map() {
            egui::Frame::NONE.inner_margin(egui::Margin::same(margin as i8))
        } else {
            egui::Frame::NONE
                .fill(style::EMBER_FORGE.bg1)
                .inner_margin(egui::Margin::same(margin as i8))
        };
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            // Each tab keeps its own widget ids (scroll positions, collapsing state), so a
            // look at another tab does not reset the one you come back to.
            ui.push_id(tab.id(), |ui| match tab {
                // e-mapview's viewport: the 3-D map, its camera and its tools' input. The
                // placement tool gets the click first, and the terrain viewport is drawn
                // without this frame's primary press so the brush cannot paint under it.
                Tab::Map => {
                    // The map's own keys (V, 1, 2, 3, B, S, P, M) pick a tool; a single key is the
                    // map's, not the global registry's (typing must stay possible).
                    let _ = map_tab::keys(ui.ctx(), &mut self.terrain, &mut self.place);
                    if self.terrain.has_map() {
                        let toolbar = map_tab::toolbar(ui, &mut self.terrain);
                        if toolbar.edited {
                            self.journal.note(MapEdit::Terrain);
                        }
                        ui.separator();
                    }
                    self.place.hover = self.place.scripted_hover.or(self.terrain.hover);
                    let painting = !self.terrain.tool_released;
                    let placing = map_tab::place_takes_pointer(&self.place, painting)
                        && !self
                            .map_tab
                            .areas
                            .as_ref()
                            .zip(ui.ctx().input(|i| i.pointer.latest_pos()))
                            .is_some_and(|(areas, pos)| map_tab::pointer_in_controls(areas, pos));
                    self.terrain.pointer_taken = placing;
                    let mut placed = false;
                    if placing {
                        let edited = match self.terrain.map.as_mut() {
                            Some(map) => crate::place::handle_input(ui.ctx(), &mut self.place, map),
                            None => false,
                        };
                        if edited {
                            placed = true;
                        }
                        // A type dragged out of the palette and released over the map places
                        // once (UX-15); the palette's drag armed it, so the ghost was there.
                        if let Some(map) = self.terrain.map.as_mut() {
                            if map_tab::drop_dragged(ui.ctx(), &mut self.place, map) {
                                placed = true;
                            }
                        }
                        if placed {
                            self.journal.note(MapEdit::Placements);
                        }
                        map_tab::consume_primary_press(ui.ctx());
                    }
                    let response = map_tab::viewport(ui, &mut self.terrain);
                    if !self.terrain.has_map() {
                        let rect = response.rect;
                        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                        if style::empty_state(
                            &mut inner,
                            "Open a map to start editing it",
                            "Open a map…",
                            "Choose a map from the game folder or a map file (Ctrl+O)",
                        ) {
                            self.act(Action::OpenMap);
                        }
                    }
                    if response.edited {
                        self.journal.note(MapEdit::Terrain);
                    }
                    if self.terrain.has_map() {
                        let overlay = map_tab::overlays(
                            ui,
                            response.rect,
                            &mut self.terrain,
                            &mut self.place,
                        );
                        // The project's named map markers over the view (EDAUD-49).
                        map_tab::draw_markers(
                            ui,
                            response.rect,
                            &self.terrain,
                            &self.project.markers,
                            self.terrain.map.as_ref().map(|map| map.source.as_path()),
                        );
                        self.map_tab.areas = Some(map_tab::overlay_areas(response.rect));
                        if let Some(tool) = overlay.picked_tool {
                            let applied = crate::terrain::tool_strip::pick(
                                tool,
                                &mut self.terrain,
                                &mut self.place,
                            );
                            if applied.released {
                                self.follow_terrain_notice();
                            }
                        }
                    }
                    if placed {
                        self.placed = map_tab::placed_set(&self.place);
                    }
                    // This frame's hover is next frame's placement cell; a scripted
                    // `place:hover` stands in while no pointer is over the viewport.
                    self.place.hover = self.place.scripted_hover.or(self.terrain.hover);
                    // A placement action asks the camera to go somewhere.
                    if let Some((x, y)) = self.place.focus_request.take() {
                        self.terrain.look_at(x, y);
                    }
                }
                Tab::Data => {
                    let placed = if self.terrain.has_map() {
                        Some(&self.placed)
                    } else {
                        None
                    };
                    let _ = data_tab::data_tab(ui, &mut self.data_tab, &mut self.data, placed);
                    // A Used-by link to a table the catalogue does not list: show it in Raw
                    // tables, at the row it named (UX-14).
                    if let Some((chunk, key)) = self.data.take_raw_jump() {
                        self.data_tab.family = data_tab::Family::AllTables;
                        self.data.dbedit.go_to_row(chunk, key);
                    }
                }
                Tab::Factions => self.draw_faction_tab(ui),
                Tab::Spells => {
                    // UX-16: the spell editor's own rail view (the Game data chip keeps it too).
                    if let Some(line) = self.data.load_job_line() {
                        ui.label(line);
                    }
                    crate::spells::show(ui, self.data.spells_mut());
                }
                Tab::Particles => {
                    // e-particles' editor: the tree, the tracks and the live 3-D preview.
                    let _ = crate::particles::show(ui, &mut self.particles);
                    // A second effect asked for while this one had unsaved changes (EDAUD-05).
                    if let Some(name) = self.particles.take_pending_open() {
                        self.ask_guard(Guarded::OpenEffect(name));
                    }
                }
                Tab::Campaign => {
                    // The saved-game book is a fold behind the toolbar's button (UX-18), or shown
                    // when a `savegame:PATH` step opened one.
                    if self.campaign.savegame_open || self.savequest.save().is_some() {
                        crate::savegame::show(ui, &mut self.savequest);
                        ui.separator();
                    }
                    crate::campaign::show(ui, &mut self.campaign, &self.project.markers);
                    // A named place the quest form saved (EDAUD-49): one marker per name on its
                    // map, kept with the project; the edit stays unsaved until one Save.
                    if let Some((name, map, cell, radius)) = self.campaign.take_marker_add() {
                        self.project
                            .markers
                            .retain(|m| m.map != map || m.name != name);
                        self.project.markers.push(crate::project::MapMarker {
                            name,
                            map,
                            cell,
                            radius,
                        });
                        self.dirty = true;
                    }
                    // A marker combo's Remove (EDAUD-49 review): the marker leaves the
                    // project, the edit stays unsaved until one Save.
                    if let Some((name, map)) = self.campaign.take_marker_remove() {
                        self.project
                            .markers
                            .retain(|m| m.map != map || m.name != name);
                        self.dirty = true;
                    }
                    self.follow_campaign_requests();
                }
                Tab::Cinematics => crate::cinematic::show(ui, &mut self.cinematic),
                Tab::Scripts => {
                    // The section's own Save and Problems buttons and its shortcuts are reported
                    // through the project History and the one dock (UX-19): undo and redo route
                    // there, so the editor keeps no undo row of its own.
                    let script =
                        crate::script::view::show(ui, &mut self.script, self.catalog.catalog());
                    if script.undo {
                        self.undo();
                    }
                    if script.redo {
                        self.redo();
                    }
                    // The toolbar's Save is the editor's one project Save, as Ctrl+S is.
                    if script.save {
                        self.request_save();
                    }
                    if script.problems {
                        self.show_dock_tab(dock::DockTab::Problems);
                    }
                    // A second script asked for while this one had unsaved changes: the
                    // save-first question takes the answer, then opens it (EDAUD-05).
                    if let Some(path) = self.script.take_pending_open() {
                        self.ask_guard(Guarded::OpenScript(path));
                    }
                }
                Tab::Assets => self.draw_assets_tab(ui),
                Tab::ModSettings => self.project_hub(ui),
                Tab::Settings => self.draw_settings_tab(ui),
            });
        });
        // A picker in the tab just drawn may have chosen another language: the one setting takes
        // it, so the status line and the next tab entry read the same index (B8).
        self.sync_language();
    }

    /// Place the selected faction's start kit on the open map: the AI & start tab's button and
    /// the `faction:place-start-kit` step share this. The kit's buildings go into the map's
    /// starting-buildings chunk (0xB) around the map's first start point, owner `seat`, one
    /// undo step of the placement history (RTS-01-41).
    fn place_start_kit(&mut self, seat: u16) -> Result<String, String> {
        let revision = self.data.dbedit.revision();
        let Some(faction) = self.selected_faction(revision) else {
            return Err("no faction is selected (pick one on the Factions tab first)".to_string());
        };
        let kit = faction.start.buildings.clone();
        if kit.is_empty() {
            return Err(format!("{}'s start kit places no buildings", faction.name));
        }
        let Some(map) = self.terrain.map.as_mut() else {
            return Err("no map is open (open or create one first)".to_string());
        };
        let Some(start) = map.document().views.start_points.first().copied() else {
            return Err("the open map has no start point to place the kit at".to_string());
        };
        let (sx, sy) = (start.w0, start.w1);
        let race = faction.race;
        let name = faction.name.clone();
        let placed = self
            .place
            .place_start_kit(map, &kit, race, seat, (sx, sy))?;
        Ok(format!(
            "{name}: start kit placed at the map's first start point ({sx},{sy}), owner {seat}: \
             {placed} building{} into chunk 0xB",
            crate::ui::widgets::plural_suffix(placed)
        ))
    }

    /// The Factions rail item: the faction editor over the Data tab's document, so an edit here
    /// is one ordinary overlay change and Save (Ctrl+S) writes it with the rest.
    fn draw_faction_tab(&mut self, ui: &mut egui::Ui) {
        let install = self.data.dbedit.install().to_string();
        let revision = self.data.dbedit.revision();
        // The project's looks (colour/crest, EDITOR-FACTION-8) follow the project.
        let project = self.project_dir();
        self.faction
            .set_project(project.as_deref(), &self.project.mod_id);
        let Some(mut doc) = self.data.dbedit.take_doc() else {
            if let Some(line) = self.data.load_job_line() {
                ui.label(line);
                return;
            }
            if style::empty_state(
                ui,
                "The faction editor reads the game's data tables",
                "Open Game data",
                "Load the game data on the Game data tab (or set the game folder in the title \
                 bar); the faction editor then lists every race.",
            ) {
                self.act(Action::Select(Tab::Data));
            }
            return;
        };
        let tech = self.data.tech_mut();
        let outcome = crate::faction::view::show(
            ui,
            &mut doc,
            &mut self.faction,
            tech,
            &install,
            project.as_deref(),
            revision,
        );
        self.data.dbedit.put_doc(doc);
        if outcome.ai_edited {
            self.data.dbedit.bump();
        }
        if let Some(artifacts) = outcome.artifacts {
            self.data.dbedit.remember_faction_artifacts(artifacts);
            self.dirty = true;
        }
        if outcome.edited {
            self.data.dbedit.bump();
            self.dirty = true;
        }
        // A Fix whose owner is a later work package: show the row where it is edited today.
        if let Some((chunk, key)) = outcome.open_row {
            self.data_tab.family = data_tab::Family::AllTables;
            self.data.dbedit.request_row(chunk, key);
            self.select_tab(Tab::Data);
        }
        // "Try on a skirmish map": the shell writes the map and starts the game.
        if let Some(request) = outcome.try_map {
            self.act(Action::TryFaction(request));
        }
        // "Open the Undead example" (GAMEDATA-UNDEAD item 3): the same ask the start page's
        // button makes, from the Factions page.
        if self.faction.pending_open_example {
            self.faction.pending_open_example = false;
            self.act(Action::UndeadExample);
        }
        // The AI & start tab's "place the start kit" button: the same placement the
        // `faction:place-start-kit` step runs, with its refusal as the tab's notice.
        if let Some(seat) = self.faction.pending_place_kit.take() {
            match self.place_start_kit(seat) {
                Ok(line) => self.faction.notice = Some((false, line)),
                Err(e) => self.faction.notice = Some((true, e)),
            }
        }
    }

    /// The New/Duplicate faction dialog: drawn outside the panels (see
    /// [`crate::faction::view::wizard_request`]), so it is not clipped by the centre.
    fn faction_wizard(&mut self, ctx: &egui::Context) {
        let revision = self.data.dbedit.revision();
        // Each of the two dialogs checks its own open state (`wizard_request` returns nothing
        // while the wizard is closed).
        let request = match self.data.dbedit.doc.as_ref() {
            Some(doc) => {
                crate::faction::view::wizard_request(&mut self.faction, ctx, doc, revision)
            }
            None => None,
        };
        if let Some(request) = request {
            if let Err(e) = self.create_faction(request) {
                self.faction.notice = Some((true, e));
            }
        }
        // The try-on-a-skirmish-map dialog (EDT-04) draws here too: outside the panels.
        if self.faction.try_map.is_open() {
            let name = self
                .faction
                .race
                .and_then(|race| self.faction.facts.cached(race))
                .map_or_else(String::new, |entry| entry.faction.name.clone());
            if let Some(request) =
                crate::faction::try_map::window(ctx, &mut self.faction.try_map, &name)
            {
                self.act(Action::TryFaction(request));
            }
        }
    }

    /// Run the one new-faction command and show the created race.
    fn create_faction(
        &mut self,
        request: crate::faction::view::CreateRequest,
    ) -> Result<u8, String> {
        let (race, summary) =
            self.data
                .dbedit
                .create_faction_with(request.template, &request.name, request.kit)?;
        self.faction.close_wizard();
        self.faction.select_race(race);
        self.faction.set_tab(crate::faction::view::Tab::Overview);
        // The identity step's colour and crest are the project's presentation of the race, written
        // beside the tech graph's node positions (EDITOR-FACTION-8).
        if self.faction.looks.set(race, request.look) {
            self.dirty = true;
        }
        self.faction.notice = Some((false, summary.clone()));
        self.notice = Some(Notice::Info(summary));
        self.dirty = true;
        Ok(race)
    }

    /// One `faction:` scripted step (the shell hands it here, one per frame): the editor's own
    /// words (`tab=`, `race=`, `select=`, `search=`, `wizard…`, `name=`, `look=`, `crest=`,
    /// `fill`, `try…`) plus `load=INSTALL` and `new=SOURCE[:NAME]`, which own the document.
    pub fn faction_step(&mut self, text: &str) -> Result<(), String> {
        let (verb, rest) = text.split_once('=').unwrap_or((text, ""));
        let value = rest.trim();
        match verb.trim().to_ascii_lowercase().as_str() {
            "load" => {
                self.data.load(std::path::Path::new(value));
                // The run's next steps need the document: wait for the load's thread
                // (EDAUD-46), like the shell's database step does.
                self.data.follow_load_blocking();
                self.select_tab(Tab::Factions);
                Ok(())
            }
            "new" => {
                let request = crate::faction::view::parse_create(value)?;
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                self.create_faction(request).map(|_| ())
            }
            // A Look & names name edit: the text id, the language and the words.
            "name" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let name = self.selected_faction_name()?;
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let result = crate::faction::look::set_name(&mut doc, &name, value);
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(line) => {
                        self.data.dbedit.bump();
                        self.dirty = true;
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // Fill every missing translation of the faction's names from English.
            "fill" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err("faction:fill: no faction is loaded".to_string());
                };
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let result = crate::faction::look::fill_all_missing(&mut doc, &faction);
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(filled) if filled.is_empty() => {
                        self.notice = Some(Notice::Info(
                            "faction:fill: every name has every language".to_string(),
                        ));
                        Ok(())
                    }
                    Ok(filled) => {
                        self.data.dbedit.bump();
                        self.dirty = true;
                        let written: usize =
                            filled.iter().map(|(_, languages)| languages.len()).sum();
                        let line = format!(
                            "filled {written} missing translation{} in {} text row{} from \
                             English",
                            crate::ui::widgets::plural_suffix(written),
                            filled.len(),
                            crate::ui::widgets::plural_suffix(filled.len())
                        );
                        self.faction.look.show_filled(&filled);
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // A scripted scroll of a faction panel (`faction:scroll=N`): the roster details'
            // and the tech inspector's ScrollAreas take it on their next frame (the
            // scenario's captures show the sections below the fold).
            "scroll" => {
                let offset: f32 = value
                    .trim()
                    .parse()
                    .map_err(|_| format!("faction:scroll needs a number: '{value}'"))?;
                self.faction.roster.pending_scroll = Some(offset);
                self.data.tech_mut().pending_scroll = Some(offset);
                self.faction.ai_scroll = Some(offset);
                Ok(())
            }
            // The Look & names tab's colour and crest (its own state takes them next frame).
            "look" | "colour" | "crest" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                self.faction.look.apply_step(text)
            }
            // The faction's start kit placed on the open map (UX-13): the AI & start tab's
            // button runs the same placement (see [`Self::place_start_kit`]); SEAT is the
            // owner, 1 by default.
            "place-start-kit" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let seat = value.parse::<u16>().unwrap_or(1);
                let line = self.place_start_kit(seat)?;
                self.notice = Some(Notice::Info(line));
                Ok(())
            }
            // The try-on-a-skirmish-map tool (EDT-04).
            "tryopen" | "trystem" | "trywrite" | "tryplay" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err(format!("faction:{verb}: no faction is loaded"));
                };
                let look = self.faction.looks.look(faction.race);
                let install = self.data.dbedit.install().to_string();
                let project = self.project_dir();
                let module = self.project.mod_id.clone();
                self.faction.try_map.apply_step(
                    text,
                    &faction,
                    look,
                    &install,
                    project.as_deref(),
                    Some(&module),
                )
            }
            // The wizard's Create button, pressed by a scripted run after its four steps.
            "wizard-create" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let request = self
                    .faction
                    .wizard_create_request()
                    .ok_or_else(|| "faction:wizard-create: the wizard is not open".to_string())?;
                self.create_faction(request).map(|_| ())
            }
            // Rename the faction's own name in one language: `rename=LANG,WORDS`.
            "rename" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err("faction:rename: no faction is loaded".to_string());
                };
                let (language, words) = value
                    .split_once(',')
                    .ok_or_else(|| "faction:rename needs LANG|*,WORDS".to_string())?;
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let result = if language.trim() == "*" {
                    crate::faction::look::set_name(
                        &mut doc,
                        &faction.name,
                        &format!("{},*,{words}", faction.name_text),
                    )
                } else {
                    let language: u8 = language
                        .trim()
                        .parse()
                        .map_err(|_| "faction:rename needs a language number first".to_string())?;
                    crate::faction::look::rename_faction(&mut doc, &faction, language, words)
                };
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(line) => {
                        self.data.dbedit.bump();
                        self.dirty = true;
                        self.faction
                            .look
                            .show_card(crate::faction::look::Focus::Text(faction.name_text));
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // One AI profile control, as a script can press it: `ai=VERB[,...]`
            // (`faction::ai_view::parse_edit`), through the same code the buttons call.
            "ai" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                self.faction.set_tab(crate::faction::view::Tab::AiAndStart);
                let project = self.project_dir();
                self.faction
                    .set_project(project.as_deref(), &self.project.mod_id);
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err("faction:ai: no faction is loaded".to_string());
                };
                let edit = crate::faction::ai_view::parse_edit(&faction, &self.faction.ai, value)?;
                if crate::faction::ai_view::apply(&mut self.faction.ai, &faction, edit)? {
                    self.data.dbedit.bump();
                }
                Ok(())
            }
            // The add libraries, as a script can call them: `add=unit[,ID]` /
            // `add=building[,ID]`. Without an id the first row of another race is taken, so a
            // scenario needs no fixed id from the shipped table.
            "add" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let (kind, id) = value
                    .split_once(',')
                    .map_or((value, ""), |(kind, id)| (kind, id));
                let kind = kind.trim().to_ascii_lowercase();
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err("faction:add: no faction is loaded".to_string());
                };
                let (source_word, upgrade_building) = if kind == "upgrade" {
                    match id.split_once(',') {
                        Some((source, building)) => {
                            let building: u16 = building
                                .trim()
                                .parse()
                                .map_err(|_| "faction:add=upgrade: BUILDING is not an id")?;
                            (source, Some(building))
                        }
                        None => (id, None),
                    }
                } else {
                    (id, None)
                };
                let explicit = if source_word.trim().is_empty() {
                    None
                } else {
                    Some(source_word.trim().parse::<u16>().map_err(|_| {
                        format!("faction:add: '{}' is not an id", source_word.trim())
                    })?)
                };
                let source = match (kind.as_str(), explicit) {
                    ("unit", Some(id)) | ("building", Some(id)) | ("upgrade", Some(id)) => id,
                    ("unit", None) => self.pick_foreign_unit(faction.race)?,
                    ("building", None) => self.pick_foreign_building(faction.race)?,
                    ("upgrade", None) => self
                        .data
                        .dbedit
                        .doc
                        .as_ref()
                        .and_then(|doc| {
                            doc.keys(crate::faction::model::UPGRADES)
                                .into_iter()
                                .find_map(|key| u16::try_from(key).ok())
                        })
                        .ok_or_else(|| "no research row of the game is available".to_string())?,
                    (other, _) => {
                        return Err(format!(
                            "faction:add takes unit, building or upgrade, not '{other}'"
                        ))
                    }
                };
                let mod_dir = self.project_dir();
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                match kind.as_str() {
                    "upgrade" => {
                        let building = match upgrade_building.or(self.data.tech_mut().selected) {
                            Some(building) => building,
                            None => {
                                self.data.dbedit.put_doc(doc);
                                return Err(
                                    "faction:add=upgrade needs a selected building or BUILDING"
                                        .to_string(),
                                );
                            }
                        };
                        let result = crate::faction::wizard::add_upgrade_from(
                            &mut doc,
                            faction.race,
                            building,
                            source,
                        );
                        self.data.dbedit.put_doc(doc);
                        match result {
                            Ok(added) => {
                                self.faction.set_tab(crate::faction::view::Tab::Buildings);
                                self.data.tech_mut().selected = Some(building);
                                self.data.dbedit.bump();
                                self.dirty = true;
                                self.faction.notice = Some((false, added.step.clone()));
                                self.notice = Some(Notice::Info(added.step));
                                Ok(())
                            }
                            Err(e) => Err(e),
                        }
                    }
                    "unit" => {
                        let result = crate::faction::wizard::add_unit_from(
                            &mut doc,
                            faction.race,
                            source,
                            mod_dir.as_deref(),
                        );
                        self.data.dbedit.put_doc(doc);
                        match result {
                            Ok(added) => {
                                self.faction.try_map.added = Some(added.unit);
                                self.faction.set_tab(crate::faction::view::Tab::Roster);
                                self.data.dbedit.bump();
                                self.dirty = true;
                                self.faction.notice = Some((false, added.step.clone()));
                                self.notice = Some(Notice::Info(added.step));
                                Ok(())
                            }
                            Err(e) => Err(e),
                        }
                    }
                    _ => {
                        let result = crate::faction::wizard::add_building_from(
                            &mut doc,
                            faction.race,
                            source,
                            None,
                            mod_dir.as_deref(),
                        );
                        self.data.dbedit.put_doc(doc);
                        match result {
                            Ok(added) => {
                                self.data
                                    .dbedit
                                    .remember_faction_artifacts(added.artifacts.clone());
                                self.faction.try_map.added = Some(added.building);
                                self.faction.set_tab(crate::faction::view::Tab::Buildings);
                                let tech = self.data.tech_mut();
                                tech.selected = Some(added.building);
                                tech.graph.reveal = Some(added.building);
                                self.data.dbedit.bump();
                                self.dirty = true;
                                self.faction.notice = Some((false, added.step.clone()));
                                self.notice = Some(Notice::Info(added.step));
                                Ok(())
                            }
                            Err(e) => Err(e),
                        }
                    }
                }
            }
            // A built branch removing a roster unit or a building, as `remove=unit,ID` /
            // `remove=building,ID`.
            "remove" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let (kind, id) = value
                    .split_once(',')
                    .ok_or_else(|| "faction:remove needs unit,ID or building,ID".to_string())?;
                let kind = kind.trim().to_ascii_lowercase();
                let id: u16 = id
                    .trim()
                    .parse()
                    .map_err(|_| format!("faction:remove: '{id}' is not an id"))?;
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err("faction:remove: no faction is loaded".to_string());
                };
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let result = match kind.as_str() {
                    "unit" => crate::faction::edits::remove_unit(&mut doc, faction.race, id),
                    "building" => {
                        let race = faction.race;
                        let owned = doc
                            .value_of(crate::faction::model::BUILDINGS, i64::from(id), "RaceID")
                            .and_then(|v| v.as_i64())
                            .is_some_and(|r| r == i64::from(race));
                        if !owned {
                            Err(format!("building {id} is not a building of race {race}"))
                        } else {
                            let name =
                                doc.display_name(crate::faction::model::BUILDINGS, i64::from(id));
                            let step = format!(
                                "{}: building #{} removed",
                                faction.name,
                                if name.trim().is_empty() {
                                    format!("#{id}")
                                } else {
                                    name.trim().to_string()
                                }
                            );
                            crate::faction::view::as_step(&mut doc, step.clone(), |doc| {
                                doc.remove_row(crate::faction::model::BUILDINGS, i64::from(id))
                                    .map_err(|e| e.to_string())
                            })
                            .map(|()| step)
                        }
                    }
                    other => Err(format!(
                        "faction:remove takes unit or building, not '{other}'"
                    )),
                };
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(line) => {
                        self.data.dbedit.bump();
                        self.dirty = true;
                        if kind == "unit" {
                            self.faction.roster.selected = None;
                        }
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // Replace a building's costs: `building-cost=BUILDING,GOOD,AMOUNT[...]`.
            "building-cost" | "unit-cost" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let (id, costs) = value
                    .split_once(',')
                    .ok_or_else(|| format!("faction:{verb} needs ID,GOOD,AMOUNT"))?;
                let id: u16 = id
                    .trim()
                    .parse()
                    .map_err(|_| format!("faction:{verb}: '{id}' is not an id"))?;
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err(format!("faction:{verb}: no faction is loaded"));
                };
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let parsed = crate::faction::edits::parse_costs(&doc, costs);
                let result = parsed.and_then(|costs| {
                    if verb == "building-cost" {
                        crate::faction::edits::set_building_costs(
                            &mut doc,
                            faction.race,
                            id,
                            &costs,
                        )
                    } else {
                        crate::faction::edits::set_unit_costs(&mut doc, faction.race, id, &costs)
                    }
                });
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(line) => {
                        self.data.dbedit.bump();
                        self.dirty = true;
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // Set the one building a unit requires (2001): `unit-at=UNIT,BUILDING` (0 clears it).
            "unit-at" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let (unit, building) = value
                    .split_once(',')
                    .ok_or_else(|| "faction:unit-at needs UNIT,BUILDING".to_string())?;
                let unit: u16 = unit
                    .trim()
                    .parse()
                    .map_err(|_| "faction:unit-at: UNIT is not an id".to_string())?;
                let building: u16 = building
                    .trim()
                    .parse()
                    .map_err(|_| "faction:unit-at: BUILDING is not an id".to_string())?;
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err("faction:unit-at: no faction is loaded".to_string());
                };
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let result = crate::faction::edits::set_unit_building(
                    &mut doc,
                    faction.race,
                    unit,
                    building,
                );
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(line) => {
                        self.data.dbedit.bump();
                        self.dirty = true;
                        self.faction.set_tab(crate::faction::view::Tab::Roster);
                        self.faction.roster.selected = Some(unit);
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // One plan item's icon mesh: `icon=ITEM,MESH`.
            "icon" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let (item, mesh) = value
                    .split_once(',')
                    .ok_or_else(|| "faction:icon needs ITEM,MESH".to_string())?;
                let item: u16 = item
                    .trim()
                    .parse()
                    .map_err(|_| "faction:icon: ITEM is not an id".to_string())?;
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err("faction:icon: no faction is loaded".to_string());
                };
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let result =
                    crate::faction::edits::set_plan_icon(&mut doc, faction.race, item, mesh.trim());
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(line) => {
                        self.data.dbedit.bump();
                        self.dirty = true;
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // The race's own worker body items: `worker-body=PLAIN[,EMPLOYED]`.
            "worker-body" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let mut parts = value.split(',').map(str::trim);
                let parse = |word: Option<&str>, what: &str| -> Result<u16, String> {
                    word.ok_or_else(|| "faction:worker-body needs PLAIN[,EMPLOYED]".to_string())?
                        .parse()
                        .map_err(|_| format!("faction:worker-body: {what} is not an item id"))
                };
                let plain = parse(parts.next(), "PLAIN")?;
                let employed = match parts.next() {
                    Some("") | None => plain,
                    Some(word) => word.parse().map_err(|_| {
                        "faction:worker-body: EMPLOYED is not an item id".to_string()
                    })?,
                };
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err("faction:worker-body: no faction is loaded".to_string());
                };
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let result =
                    crate::faction::edits::set_worker_body(&mut doc, faction.race, plain, employed);
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(line) => {
                        self.data.dbedit.bump();
                        self.dirty = true;
                        self.faction.set_tab(crate::faction::view::Tab::Economy);
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // A building's model row from the shipped library: `building-model=BUILDING,SOURCE`.
            "building-model" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let (building, source) = value
                    .split_once(',')
                    .ok_or_else(|| "faction:building-model needs BUILDING,SOURCE".to_string())?;
                let building: u16 = building
                    .trim()
                    .parse()
                    .map_err(|_| "faction:building-model: BUILDING is not an id".to_string())?;
                let source: u16 = source
                    .trim()
                    .parse()
                    .map_err(|_| "faction:building-model: SOURCE is not an id".to_string())?;
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err("faction:building-model: no faction is loaded".to_string());
                };
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let mut artifacts = self
                    .data
                    .dbedit
                    .faction_artifacts
                    .take()
                    .unwrap_or_else(|| crate::faction::artifacts::ScriptArtifacts::from_doc(&doc));
                let result = crate::faction::edits::set_building_model(
                    &mut doc,
                    &mut artifacts,
                    faction.race,
                    building,
                    source,
                );
                self.data.dbedit.faction_artifacts = Some(artifacts);
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(line) => {
                        self.data.dbedit.bump();
                        self.dirty = true;
                        self.faction.model_choice.insert(building, source);
                        self.faction.set_tab(crate::faction::view::Tab::Buildings);
                        self.data.tech_mut().selected = Some(building);
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // A building's prerequisite and hit points, as the Buildings & tech inspector edits
            // them: `requires=BUILDING,REQUIRES` and `life=BUILDING,N`.
            "requires" | "life" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let (building, number) = value
                    .split_once(',')
                    .ok_or_else(|| format!("faction:{verb} needs BUILDING,N"))?;
                let building: u16 = building
                    .trim()
                    .parse()
                    .map_err(|_| format!("faction:{verb}: BUILDING is not an id"))?;
                let number: u16 = number
                    .trim()
                    .parse()
                    .map_err(|_| format!("faction:{verb}: N is not a whole number"))?;
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err(format!("faction:{verb}: no faction is loaded"));
                };
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let result = if verb == "requires" {
                    crate::faction::edits::set_building_requires(
                        &mut doc,
                        faction.race,
                        building,
                        number,
                    )
                } else {
                    crate::faction::edits::set_building_life(
                        &mut doc,
                        faction.race,
                        building,
                        number,
                    )
                };
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(line) => {
                        self.data.dbedit.bump();
                        self.dirty = true;
                        self.faction.set_tab(crate::faction::view::Tab::Buildings);
                        self.data.tech_mut().selected = Some(building);
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // Rename one referenced table row's name across every language:
            // `rename-building=ID,NAME`, `rename-unit=`, `rename-upgrade=`, `rename-item=`,
            // `rename-object=`.
            "rename-building" | "rename-unit" | "rename-upgrade" | "rename-item"
            | "rename-object" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let (id, words) = value
                    .split_once(',')
                    .ok_or_else(|| format!("faction:{verb} needs ID,NAME"))?;
                let id: u16 = id
                    .trim()
                    .parse()
                    .map_err(|_| format!("faction:{verb}: ID is not a whole number"))?;
                let chunk = match verb {
                    "rename-building" => crate::faction::model::BUILDINGS,
                    "rename-unit" => crate::faction::model::UNITS,
                    "rename-upgrade" => crate::faction::model::UPGRADES,
                    "rename-item" => crate::faction::model::ITEMS,
                    _ => crate::faction::model::OBJECTS,
                };
                if !self
                    .data
                    .dbedit
                    .doc
                    .as_ref()
                    .is_some_and(|doc| doc.row_exists(chunk, i64::from(id)))
                {
                    return Err(format!("faction:{verb}: no row {id} in table {chunk}"));
                }
                let revision = self.data.dbedit.revision();
                let rune_race = self
                    .selected_faction(revision)
                    .map(|faction| faction.rune_race);
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let plan_items: Vec<u16> = if matches!(
                    chunk,
                    crate::faction::model::BUILDINGS | crate::faction::model::UNITS
                ) {
                    let field = if chunk == crate::faction::model::BUILDINGS {
                        "BuildingID"
                    } else {
                        "UnitID"
                    };
                    doc.keys(crate::faction::model::ITEMS)
                        .into_iter()
                        .filter(|key| {
                            doc.value_of(crate::faction::model::ITEMS, *key, field)
                                .and_then(|v| v.as_i64())
                                == Some(i64::from(id))
                                && rune_race.is_some_and(|rune| {
                                    doc.value_of(crate::faction::model::ITEMS, *key, "ItemType2")
                                        .and_then(|v| v.as_i64())
                                        == Some(i64::from(rune))
                                })
                        })
                        .filter_map(|key| u16::try_from(key).ok())
                        .collect()
                } else {
                    Vec::new()
                };
                let result = crate::faction::look::rename_row_text(&mut doc, chunk, id, words)
                    .and_then(|line| {
                        for item in plan_items {
                            crate::faction::look::rename_row_text(
                                &mut doc,
                                crate::faction::model::ITEMS,
                                item,
                                words,
                            )?;
                        }
                        Ok(line)
                    });
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(line) => {
                        self.data.dbedit.bump();
                        self.dirty = true;
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // Rename every worker rune of the selected race: `rename-runes=NAME`.
            "rename-runes" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err("faction:rename-runes: no faction is loaded".to_string());
                };
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let mut result = Ok(String::new());
                let mut renamed = 0usize;
                for rune in &faction.worker_runes {
                    result = crate::faction::look::rename_row_text(
                        &mut doc,
                        crate::faction::model::ITEMS,
                        rune.item,
                        value,
                    );
                    if result.is_err() {
                        break;
                    }
                    renamed += 1;
                }
                self.data.dbedit.put_doc(doc);
                match result {
                    Ok(_) => {
                        let line = format!(
                            "{renamed} worker rune name{}: {value}",
                            crate::ui::widgets::plural_suffix(renamed)
                        );
                        self.data.dbedit.bump();
                        self.dirty = true;
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            _ => {
                self.select_tab(Tab::Factions);
                self.faction.apply_step(text)
            }
        }
    }

    /// The selected race's model at this document revision, for a step that edits it.
    fn selected_faction(&mut self, revision: u64) -> Option<crate::faction::Faction> {
        let race = self.faction.race?;
        let doc = self.data.dbedit.doc.as_ref()?;
        self.faction
            .facts
            .get(doc, race, revision)
            .map(|entry| entry.faction.clone())
    }

    /// The selected race's name, for a History sentence.
    fn selected_faction_name(&mut self) -> Result<String, String> {
        let revision = self.data.dbedit.revision();
        self.selected_faction(revision)
            .map(|faction| faction.name)
            .ok_or_else(|| "no faction is selected".to_string())
    }

    /// One `faction.*` probe value (the shell's `probe:KEY` step): the Factions editor's state
    /// and, for a rule's answer, the same evaluation the checklist runs.
    pub(crate) fn faction_probe(&self, key: &str) -> Result<String, String> {
        // The repair scenario's check of what the mod's own sql_object.lua draws at the legacy
        // key and at the race's monument kind (FACTION-01-6).
        if key == "faction.monument-models" {
            let doc = self
                .data
                .dbedit
                .doc
                .as_ref()
                .ok_or("no database is loaded")?;
            let mod_dir = self
                .project_dir()
                .ok_or("Save the project first: the probe reads the mod's files")?;
            let race = self.faction.race.ok_or("no race is selected")?;
            return crate::faction::repair::model_sentence(doc, &mod_dir, race);
        }
        let doc = self.data.dbedit.doc.as_ref();
        self.faction.probe(key, doc)
    }

    /// The first building row of another race that is not a headquarters root (a gated building,
    /// so the copy does not take a second HQ) — the add library's id-less pick.
    fn pick_foreign_building(&self, race: u8) -> Result<u16, String> {
        let Some(doc) = self.data.dbedit.doc.as_ref() else {
            return Err("no database is loaded".to_string());
        };
        let foreign = |key: &i64| {
            doc.value_of(crate::faction::model::BUILDINGS, *key, "RaceID")
                .and_then(|value| value.as_i64())
                .is_some_and(|id| id != i64::from(race))
        };
        let gated = |key: &i64| {
            doc.value_of(
                crate::faction::model::BUILDINGS,
                *key,
                "DependentBuildingID",
            )
            .and_then(|value| value.as_i64())
            .is_some_and(|id| id != 0)
        };
        doc.keys(crate::faction::model::BUILDINGS)
            .into_iter()
            .filter(foreign)
            .find(gated)
            .or_else(|| {
                doc.keys(crate::faction::model::BUILDINGS)
                    .into_iter()
                    .find(foreign)
            })
            .and_then(|key| u16::try_from(key).ok())
            .ok_or_else(|| "no building of another race is in this database".to_string())
    }

    /// The first unit row whose creature belongs to another race and that has a cost row (a real
    /// army unit, not an NPC's row) — the add library's id-less pick.
    fn pick_foreign_unit(&self, race: u8) -> Result<u16, String> {
        let Some(doc) = self.data.dbedit.doc.as_ref() else {
            return Err("no database is loaded".to_string());
        };
        let foreign = |key: &i64| {
            let creature = doc
                .value_of(crate::faction::model::UNITS, *key, "CreoID")
                .and_then(|value| value.as_i64())
                .unwrap_or(0);
            creature != 0
                && doc
                    .value_of(crate::faction::model::CREATURES, creature, "Race")
                    .and_then(|value| value.as_i64())
                    .is_some_and(|id| id != i64::from(race))
        };
        let trained = |key: &i64| {
            !doc.child_rows(crate::faction::model::UNIT_COSTS, *key)
                .is_empty()
        };
        doc.keys(crate::faction::model::UNITS)
            .into_iter()
            .filter(foreign)
            .find(trained)
            .or_else(|| {
                doc.keys(crate::faction::model::UNITS)
                    .into_iter()
                    .find(foreign)
            })
            .and_then(|key| u16::try_from(key).ok())
            .ok_or_else(|| "no unit of another race is in this database".to_string())
    }

    /// The Assets rail item (UX-20): the hub over the project's and the install's files, the
    /// import page and the two UI tools.
    fn draw_assets_tab(&mut self, ui: &mut egui::Ui) {
        let install = self.install_dir();
        let mod_dir = self.project_dir();
        let mut host = crate::assets::view::Host {
            import: &mut self.import,
            media: &mut self.media,
            skins: &mut self.uiskin,
            layouts: &mut self.uilayout,
            install,
            mod_dir,
            doc: self.data.dbedit.doc.as_ref(),
        };
        crate::assets::view::show(ui, &mut self.assets, &mut host);
        // The shortlist lives in the project file (EDITOR-ASSETS-8): a star is a project edit.
        if self.assets.favourites_dirty() {
            self.project.favourites = self.assets.favourite_names();
            self.assets.clear_favourites_dirty();
            self.dirty = true;
        }
        if let Some(jump) = self.assets.take_jump() {
            self.follow_asset_jump(jump);
        }
    }

    /// The project's notices: the terrain panel's newest message becomes the status line's once.
    fn follow_terrain_notice(&mut self) {
        let current = self.terrain.notice.clone();
        if current.is_some() && current != self.terrain_notice_seen {
            self.notice = current.clone().map(Notice::Info);
            self.terrain_notice_seen = current;
        }
    }

    /// The Project rail item (UX-22): the hub's overview, live check and Play settings, then the
    /// project file's own fields and the package. One page, one scroll.
    fn project_hub(&mut self, ui: &mut egui::Ui) {
        let dir = self.project_dir();
        let path = self.path.clone();
        let install = self.install_dir();
        let language = self.settings.language;
        let choices = self.play_choices();
        let dirty = self.dirty || self.has_unsaved();
        let saved = path.as_ref().is_some_and(|path| path.is_file());
        let view = crate::hub::View {
            path: path.as_deref(),
            dir: dir.as_deref(),
            install: install.as_deref(),
            language,
            choices: &choices,
            dirty,
            saved,
        };
        // One typed session is one undo step (EDAUD-06): the hub's typed install field starts
        // it, its commit (or an atomic control's click) records it.
        let before = self.project.clone();
        let mut hub = crate::hub::Response::default();
        egui::ScrollArea::vertical()
            .id_salt("project-page")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                hub = crate::hub::show(ui, &mut self.hub, &mut self.project, &self.problems, &view);
                ui.add_space(style::SPACE_4);
                ui.separator();
                self.project_fields(ui);
            });
        if hub.changed {
            self.dirty = true;
            if self.project_editing.is_none() {
                self.project_editing = Some(before);
            }
        }
        if hub.committed {
            self.commit_project_edit("the Play settings");
        }
        if hub.install_changed {
            let typed = self.project.play.install.trim().to_string();
            if !typed.is_empty() {
                let folder = PathBuf::from(&typed);
                if folder.is_dir() && crate::ui::first_run::is_game_folder(&folder) {
                    self.set_game_folder(folder);
                }
            }
        }
        if hub.language_changed {
            if let Some(language) = self.project.play.language {
                self.settings.language = language;
                self.settings_dirty = true;
                self.apply_language();
            }
        }
        if hub.auto_check {
            self.act(Action::CheckMod);
        }
        match hub.action {
            Some(crate::hub::Action::Open(tab)) => self.select_tab(tab),
            Some(crate::hub::Action::Jump(jump)) => self.go_to_problem(&jump),
            Some(crate::hub::Action::Fix(fix)) => self.apply_fix(fix),
            Some(crate::hub::Action::Check) => self.act(Action::CheckMod),
            Some(crate::hub::Action::Play) => self.act(Action::Play),
            None => {}
        }
    }

    /// Record the typed session's step (EDAUD-06): the project state before the first
    /// keystroke enters the undo stack, the redo branch is dropped, and the project History
    /// names the step. A session that changed nothing records nothing.
    fn commit_project_edit(&mut self, what: &str) {
        let Some(before) = self.project_editing.take() else {
            return;
        };
        if before == self.project {
            return;
        }
        // Only the fields the session changed are kept (EDAUD-06): the undo restores those, so
        // a favourite or an imported content file typed later is not reverted with the name.
        self.project_undo
            .push(ProjectDelta::between(&before, &self.project));
        if self.project_undo.len() > 100 {
            self.project_undo.remove(0);
        }
        self.project_redo.clear();
        self.history.record(Owner::Project, what.to_string());
        self.dirty = true;
    }

    fn project_fields(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Project file and package")
                    .strong()
                    .size(style::HEADING),
            );
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("The file, its content and the package it exports.")
                    .small()
                    .weak(),
            );
        });
        ui.separator();
        // One typed session is one undo step (EDAUD-06): the state before the first keystroke
        // is kept until a field is left (focus, or Enter), then recorded.
        let before = self.project.clone();
        let mut dirty = false;
        let mut committed = false;
        egui::Grid::new("project-form")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("Mod name (id)").on_hover_text("The short name the game knows this mod by: letters, digits and dashes, no spaces");
                let field = ui.add(crate::ui::widgets::line_edit(&mut self.project.mod_id));
                dirty |= field.changed();
                committed |= field_committed(&field, ui);
                ui.end_row();
                ui.label("Display name").on_hover_text("The name players see when they pick the mod");
                let field = ui.add(crate::ui::widgets::line_edit(&mut self.project.display_name));
                dirty |= field.changed();
                committed |= field_committed(&field, ui);
                ui.end_row();
                ui.label("Version").on_hover_text("Your mod's version, for example 0.1.0");
                let field = ui.add(crate::ui::widgets::line_edit(&mut self.project.version));
                dirty |= field.changed();
                committed |= field_committed(&field, ui);
                ui.end_row();
            });
        ui.add_space(8.0);
        ui.label(egui::RichText::new("Needs these mods (one id per line)").strong());
        let mut deps = self.project.dependencies.join("\n");
        let deps_field = ui.add(egui::TextEdit::multiline(&mut deps).desired_rows(3));
        if deps_field.changed() {
            self.project.dependencies = deps
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            dirty = true;
        }
        committed |= field_committed(&deps_field, ui);
        if dirty && self.project_editing.is_none() {
            self.project_editing = Some(before);
        }
        if committed {
            self.commit_project_edit("the project's fields");
        }
        ui.add_space(8.0);
        ui.label(egui::RichText::new("Content files").strong());
        if self.project.content.is_empty() {
            ui.label(
                egui::RichText::new(
                    "None yet. Edit a map, a table or a script and save to add files.",
                )
                .weak(),
            );
        } else {
            for file in &self.project.content {
                ui.label(format!("{}  [{}]", file.path, file.kind));
            }
        }
        if dirty {
            self.dirty = true;
        }
        ui.add_space(10.0);
        if let Err(e) = self.project.validate() {
            ui.colored_label(
                style::EMBER_FORGE.error,
                format!("This project cannot be saved or packaged yet: {e}"),
            );
        } else {
            ui.label(egui::RichText::new("The project is valid.").weak());
        }
        ui.add_space(10.0);
        ui.separator();
        // The package is built from the saved project on disk, so it needs a path and no
        // unsaved edits.
        match self.path.clone() {
            Some(path) => {
                if self.dirty {
                    ui.label(
                        egui::RichText::new(
                            "Unsaved edits: save first, the package reads the files.",
                        )
                        .weak(),
                    );
                }
                let mods_dir = self.mods_dir();
                crate::package::show(ui, &mut self.package, &path, mods_dir.as_deref());
            }
            None => {
                ui.label(egui::RichText::new("To share this mod, save the project first (Ctrl+S); then you can package it here.").weak());
            }
        }
        // The game's UI art and the HUD's layouts live in the Assets hub since UX-20; the glyph
        // labelled path is one click from here, so the old two folds have one successor.
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Interface skins and layouts").strong());
            ui.label(
                egui::RichText::new("moved to the Assets section")
                    .small()
                    .weak(),
            );
        });
        ui.label(
            egui::RichText::new(
                "The game's own interface art by screen, and where the HUD's and the menus' \
                 buttons sit, are edited in Content → Assets.",
            )
            .small()
            .weak(),
        );
        if ui.button("Open the interface tools").clicked() {
            self.open_assets_page(crate::assets::Page::Skins);
        }
    }
}

/// The catalogue kind a searchable table belongs to (`dbedit::simple::SEARCHED`); the races are
/// the factions' own list, so they answer `None` here.
fn kind_of_chunk(chunk: u16) -> Option<Kind> {
    match chunk {
        crate::catalog::kinds::UNITS => Some(Kind::Units),
        crate::catalog::kinds::BUILDINGS => Some(Kind::Buildings),
        crate::catalog::kinds::ITEMS => Some(Kind::Items),
        crate::catalog::kinds::OBJECTS => Some(Kind::Objects),
        crate::catalog::kinds::SPELL_LINES => Some(Kind::Spells),
        _ => None,
    }
}

/// Every `.map` under the install's `map/` folder and the mod folder, by file stem: what Go to
/// anything offers. Bounded (a mod folder is small; an install holds a few hundred maps), and a
/// folder that cannot be read names nothing.
fn map_files(
    install: Option<&std::path::Path>,
    mod_dir: Option<&std::path::Path>,
) -> Vec<(String, PathBuf)> {
    /// The most maps the list keeps.
    const MAPS: usize = 1500;
    /// How deep the walk goes (an install's `map/` folder nests campaign, mp and addon folders).
    const DEPTH: usize = 4;
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let roots = [
        install.map(|path| path.join("map")),
        mod_dir.map(std::path::Path::to_path_buf),
    ];
    for root in roots.into_iter().flatten() {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![(root, 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            if out.len() >= MAPS || depth > DEPTH {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push((path, depth + 1));
                    continue;
                }
                let is_map = path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("map"));
                if !is_map {
                    continue;
                }
                if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                    out.push((stem.to_string(), path));
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

/// The text table's chunk id (2016): one row per text id and language.
const TEXT_TABLE: u16 = 2016;

/// One Go to anything list of ids with their display words (texts, spell lines).
type GoList = Vec<(u16, String)>;

/// The first `most` characters of a text, on one line, for a palette row.
fn first_words(text: &str, most: usize) -> String {
    let line = text.split(['\r', '\n']).next().unwrap_or(text).trim();
    if line.chars().count() <= most {
        return line.to_string();
    }
    let cut: String = line.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// The effect names the mod's `object/*.lua` scripts save (`EffectSave("name")`), each once:
/// what Go to anything offers as effects before the Effects editor's library is loaded.
fn effect_names(mod_dir: Option<&std::path::Path>) -> Vec<String> {
    /// The most scripts read, and the largest one, so a huge mod folder stays bounded.
    const FILES: usize = 64;
    const BYTES: u64 = 4 * 1024 * 1024;
    const NAMES: usize = 2000;
    let Some(dir) = mod_dir else {
        return Vec::new();
    };
    let mut paths = crate::staged::read_dir(&dir.join("object"));
    paths.sort();
    let mut names: Vec<String> = Vec::new();
    let mut read = 0usize;
    for path in paths {
        if read >= FILES {
            break;
        }
        let is_lua = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("lua"));
        if !is_lua {
            continue;
        }
        let Some(bytes) = crate::staged::read(&path) else {
            continue;
        };
        if bytes.len() as u64 > BYTES {
            continue;
        }
        read += 1;
        for name in crate::particles::mod_effects::saved_names(&bytes).unwrap_or_default() {
            if names.len() >= NAMES {
                return names;
            }
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// The cutscene scripts under the install's Lua text and the mod's `script/` tree, by platform
/// and file name: the game's naming rule (`n0_Cutscene<Name>.lua`) is what marks them.
fn cutscene_corpus(
    install: Option<&std::path::Path>,
    mod_dir: Option<&std::path::Path>,
) -> Vec<(u32, String)> {
    /// The most cutscenes the list keeps.
    const MOST: usize = 600;
    let mut out: Vec<(u32, String)> = Vec::new();
    if let Some(install) = install {
        let root = crate::cinematic::parse::lua_root(install);
        for file in crate::cinematic::parse::discover(&root) {
            out.push((file.platform, file.name));
        }
    }
    if let Some(mod_dir) = mod_dir {
        let script = mod_dir.join("script");
        for entry in std::fs::read_dir(&script).into_iter().flatten().flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(folder) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(platform) = folder
                .strip_prefix(['p', 'P'])
                .and_then(|digits| digits.parse::<u32>().ok())
            else {
                continue;
            };
            for file in std::fs::read_dir(&path).into_iter().flatten().flatten() {
                let name = file.file_name().to_string_lossy().into_owned();
                if !name.to_ascii_lowercase().ends_with(".lua")
                    || !crate::cinematic::parse::cutscene_named(&name)
                {
                    continue;
                }
                if !out
                    .iter()
                    .any(|(at, known)| *at == platform && *known == name)
                {
                    out.push((platform, name));
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    out.truncate(MOST);
    out
}

/// The NPCs the script list names (`n<NPC>.lua`), each once with its file: what Go to anything
/// offers as NPC dialog trees.
fn npc_corpus(files: &[crate::script::sources::ScriptFile]) -> Vec<(u32, String)> {
    /// The most NPCs the list keeps.
    const MOST: usize = 4000;
    let mut out: Vec<(u32, String)> = Vec::new();
    for file in files {
        if out.len() >= MOST {
            break;
        }
        let Some(name) = file.path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(npc) = crate::campaign::scripts::npc_of_file(name) else {
            continue;
        };
        if out.iter().any(|(known, _)| *known == npc) {
            continue;
        }
        out.push((npc, format!("NPC {npc} · {}", file.label)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run the panels for one frame with no window and no input; returns what egui produced.
    fn frame(editor: &mut Editor) -> egui::FullOutput {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 900.0),
            )),
            ..egui::RawInput::default()
        };
        // Two passes: the first lays the panels out, the second draws them from the settled
        // state (egui's own rule for a frame that changes sizes).
        let mut output = ctx.run_pass(input.clone(), |ctx| editor.ui(ctx));
        output.textures_delta.clear();
        let mut output = ctx.run_pass(input, |ctx| editor.ui(ctx));
        output.textures_delta.clear();
        output
    }

    #[test]
    fn a_new_editor_starts_on_a_valid_empty_project() {
        let editor = Editor::new();
        assert!(editor.project.content.is_empty());
        assert!(editor.project.dependencies.is_empty());
        assert_eq!(editor.path, None);
        assert!(!editor.dirty);
        assert_eq!(editor.tab, Tab::Map);
        assert!(editor.project.validate().is_ok());
    }

    /// The scripted `newproject:NAME,FOLDER` step fills the dialog and presses Create in one
    /// step: it returns the project to write, or the dialog's refusal, and never its own guess.
    #[test]
    fn the_scripted_new_project_step_fills_and_confirms() {
        let mut editor = Editor::new();
        let root =
            std::env::temp_dir().join(format!("editor-script-newproject-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let spec = format!("OpenForce Test,{}", root.display());
        let action = editor.script_new_project(&spec).expect("the step creates");
        let Action::CreateProject(request) = action else {
            panic!("the step must ask for the project to be written");
        };
        assert_eq!(request.project.mod_id, "openforce-test");
        assert_eq!(request.project.display_name, "OpenForce Test");
        assert_eq!(request.folder, root);
        assert_eq!(request.path(), root.join("openforce-test.sfedit"));
        assert!(
            !request.path().exists(),
            "the editor does not write; the shell does"
        );
        let _ = std::fs::remove_dir_all(&root);

        // No name: the dialog's own refusal, and nothing to write.
        assert!(editor
            .script_new_project(&format!(",{}", root.display()))
            .is_none());
        assert!(editor
            .new_project_problem()
            .is_some_and(|why| why.contains("Type a name")));
        assert!(
            editor.new_project.is_some(),
            "the dialog stays up with the reason"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// EDAUD-47: the scripted `newmap:` step fills the dialog and presses Create through the
    /// dialog's own check; the editor asks the shell for the write, it does not write itself.
    #[test]
    fn the_scripted_new_map_step_fills_and_confirms() {
        let mut editor = Editor::new();
        let root =
            std::env::temp_dir().join(format!("editor-script-newmap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("maps").join("made.map");
        editor
            .new_map_step(&format!(
                "open,side=512,tile=9,height=120,climate=3,path={}",
                path.display()
            ))
            .expect("the step fills the dialog");
        let state = editor.new_map.as_ref().expect("the dialog is open");
        assert_eq!(
            (state.side, state.tile, state.height, state.climate),
            (512, 9, 120, 3)
        );
        assert_eq!(state.path, path.display().to_string());
        editor.new_map_step("create").expect("the step creates");
        assert!(editor.new_map.is_none(), "the dialog closes");
        let actions = editor.take_actions();
        let Some(Action::CreateMap(request)) = actions.first() else {
            panic!("the step must ask for the map to be written: {actions:?}");
        };
        assert_eq!(request.path, path);
        assert_eq!((request.side, request.tile), (512, 9));
        assert!(!path.exists(), "the editor does not write; the shell does");
        // The dialog's own refusal comes back and keeps the dialog up.
        editor.new_map_step("open,side=100").expect("fills");
        assert!(editor.new_map_step("create").is_err());
        assert!(editor.new_map.is_some());
        editor.new_map_step("cancel").expect("closes");
        assert!(editor.new_map.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A new mod is proposed under the install's mods folder, named by the mod's id - never at
    /// the game root; a rename before Create moves the folder.
    #[test]
    fn a_new_project_defaults_under_the_installs_mods_folder() {
        let root = std::env::temp_dir().join(format!("editor-mods-default-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let mut editor = Editor::new();
        // The map's own tree is the first install the editor reads; with no map open, the run's.
        editor.terrain.install = None;
        editor.install = Some(root.clone());
        let mods = editor.mods_dir().expect("an install names its mods folder");
        assert_eq!(mods, root.join("mods"));

        editor.open_new_project(crate::ui::start::Template::Blank);
        let state = editor.new_project.as_ref().expect("the dialog opens");
        assert_eq!(state.folder, mods.display().to_string());
        assert!(state.follows_name);

        // A name moves the proposed folder; the scripted step with no folder creates there.
        let action = editor
            .script_new_project("My Mod")
            .expect("the step creates");
        let Action::CreateProject(request) = action else {
            panic!("the step must ask for the project to be written");
        };
        assert_eq!(request.folder, mods.join("my-mod"));
        assert!(
            !request.folder.exists(),
            "the editor does not write; the shell does"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A project with no file yet is proposed under the mods folder too, never at its root.
    #[test]
    fn a_never_saved_project_is_proposed_under_the_mods_folder() {
        let mut editor = Editor::new();
        editor.terrain.install = None;
        editor.install = Some(PathBuf::from("C:/Games/SpellForce"));
        editor.project.mod_id = "demo".to_string();
        let mods = editor.mods_dir().expect("an install names its mods folder");
        assert_eq!(
            editor.untitled_path(),
            mods.join("demo").join("demo.sfedit")
        );
    }

    #[test]
    fn the_save_first_question_comes_only_when_work_would_be_lost() {
        let mut editor = Editor::new();
        assert!(!editor.has_edits(), "a fresh editor holds no work");
        assert!(
            !editor.ask_guard(Guarded::Quit),
            "nothing to lose, no question"
        );
        assert!(editor.guard().is_none());
        editor.dirty = true;
        assert!(editor.has_edits());
        assert!(editor.ask_guard(Guarded::OpenProject));
        assert_eq!(
            editor.guard().map(|guard| guard.then.clone()),
            Some(Guarded::OpenProject),
            "the question remembers what was asked"
        );
        assert!(editor.cancel_guard());
        assert!(editor.guard().is_none(), "Cancel takes the question away");
        assert!(editor.has_edits(), "Cancel leaves the work alone");
    }

    /// A save image whose `DB.sav` dump carries one active quest row (the save editor's own
    /// synthetic save; game data is never committed).
    fn save_image() -> Vec<u8> {
        use sf_gamesave::scripts::{QuestBook, QuestRow, HUMAN_PLAYER};
        let container = |chunks: &[(u32, u16, Vec<u8>)]| -> Vec<u8> {
            let mut out = Vec::new();
            for word in [0xDD72_DD12u32, 3, 1, 0xA1, 0] {
                out.extend_from_slice(&word.to_le_bytes());
            }
            for (id, version, payload) in chunks {
                out.extend_from_slice(&id.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
                out.extend_from_slice(&version.to_le_bytes());
                out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
                out.extend_from_slice(payload);
            }
            out
        };
        let book = QuestBook {
            head: 1,
            rows: vec![QuestRow {
                player: HUMAN_PLAYER,
                quest: 424,
                state: 3,
                counter: 0,
                order: 0,
                spare: 0,
            }],
        }
        .encode();
        let mut dump = vec![0u8; 63];
        dump[..6].copy_from_slice(b"DB.sav");
        dump.extend_from_slice(&container(&[(0x0812, 2, book)]));
        container(&[(0x24, 1, dump)])
    }

    /// A saved-game quest-book edit is unsaved work: the save-first question covers it, and the
    /// book's write settles it (EDAUD-01).
    #[test]
    fn the_save_games_edits_are_unsaved_work() {
        use crate::savegame::book::QuestState;
        let dir =
            std::env::temp_dir().join(format!("editor-savequest-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("input.sav");
        std::fs::write(&path, save_image()).unwrap();
        let mut editor = Editor::new();
        // No install: the book opens, its titles stay ids.
        editor.savequest.set_install(std::path::Path::new(""));
        editor.savequest.open_path(&path);
        assert!(editor.savequest.save().is_some(), "the save opened");
        assert!(!editor.has_unsaved());
        editor
            .savequest
            .stage(sf_gamesave::scripts::HUMAN_PLAYER, 424, QuestState::SOLVED);
        editor.savequest.apply_pending();
        assert!(
            editor.dirty_items().contains(&"save game"),
            "the book's edit is listed: {:?}",
            editor.dirty_items()
        );
        assert!(editor.ask_guard(Guarded::Quit), "the guard covers the book");
        editor.cancel_guard();
        editor.savequest.write();
        assert!(
            !editor.dirty_items().contains(&"save game"),
            "the write settles it"
        );
        assert!(!editor.has_unsaved());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDAUD-32: the mod's other scripts are checked in the background, so the Problems list
    /// holds them even though their file is not the one open.
    #[test]
    fn the_other_mod_scripts_are_checked_behind_the_open_one() {
        let dir =
            std::env::temp_dir().join(format!("editor-script-scan-feed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("script")).unwrap();
        std::fs::write(dir.join("script").join("good.lua"), b"x = 1\n").unwrap();
        std::fs::write(dir.join("script").join("bad.lua"), b"if x then\n  y = 1\n").unwrap();
        let mut editor = Editor::new();
        editor.path = Some(dir.join("test.sfedit"));
        editor.script.set_sources(Some(&dir), None);
        editor.script.rescan();
        editor.select_tab(Tab::Scripts);
        // The scan starts on the first feed and its results arrive from the worker thread.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            editor.refresh_script_problems();
            let places: Vec<String> = editor
                .problems
                .rows_of(Source::Script)
                .iter()
                .map(|row| row.place.clone())
                .collect();
            if places.iter().any(|place| place.starts_with("bad.lua")) {
                assert!(
                    !places.iter().any(|place| place.starts_with("good.lua")),
                    "the good script has no row: {places:?}"
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the background scan never reported bad.lua: {places:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDAUD-02: a saved-game quest-book edit enters the project History under `Owner::SaveGame`,
    /// so the Campaign tab's Ctrl+Z undoes it and Ctrl+Y brings it back - the book is no longer
    /// the one editor whose edits only its button can undo.
    #[test]
    fn a_save_game_edit_is_a_project_history_step() {
        use crate::savegame::book::QuestState;
        let dir =
            std::env::temp_dir().join(format!("editor-savequest-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("input.sav");
        std::fs::write(&path, save_image()).unwrap();
        let mut editor = Editor::new();
        editor.savequest.set_install(std::path::Path::new(""));
        editor.savequest.open_path(&path);
        editor.follow_edits();
        editor
            .savequest
            .stage(sf_gamesave::scripts::HUMAN_PLAYER, 424, QuestState::SOLVED);
        editor.savequest.apply_pending();
        editor.follow_edits();
        assert_eq!(editor.history.len(), 1, "one applied edit, one step");
        let step = editor.history.undo_step().expect("a step");
        assert_eq!(step.owner(), Owner::SaveGame);
        assert_eq!(step.name(), "quest 424 -> solved");
        let state_of = |editor: &Editor| {
            editor
                .savequest
                .save()
                .and_then(|save| {
                    save.rows()
                        .iter()
                        .find(|r| r.player == sf_gamesave::scripts::HUMAN_PLAYER && r.quest == 424)
                })
                .map(|r| r.state)
        };
        editor.select_tab(Tab::Spells);
        assert!(editor.undo(), "the project undo routes the book's edit");
        assert_eq!(
            state_of(&editor),
            Some(3),
            "the row is back at its read state"
        );
        assert!(editor.redo(), "the redo brings the edit back");
        assert_eq!(state_of(&editor), Some(QuestState::SOLVED.0));
        editor.follow_edits();
        assert_eq!(editor.history.len(), 1, "undo and redo record no steps");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The save-first question is a modal (EDAUD-51): while it is up, a click lands on its
    /// backdrop and not on the editor behind it.
    #[test]
    fn the_save_guard_eats_clicks_on_the_editor_behind_it() {
        let ctx = egui::Context::default();
        crate::ui::style::apply(&ctx);
        let mut editor = Editor::new();
        editor.dirty = true;
        assert!(editor.ask_guard(Guarded::Quit));
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let frame = |editor: &mut Editor, events: Vec<egui::Event>| -> (egui::Rect, bool) {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..egui::RawInput::default()
            };
            let mut rect = egui::Rect::NOTHING;
            let mut hit = false;
            let mut output = ctx.run_ui(input, |ui| {
                let response = ui.button("Behind the guard");
                rect = response.rect;
                hit = response.clicked();
                editor.guard_window(ui.ctx());
            });
            // Nothing applies the font-atlas deltas here; they must not be dropped unhandled.
            output.textures_delta.clear();
            (rect, hit)
        };
        let (rect, hit) = frame(&mut editor, Vec::new());
        assert!(!hit);
        let at = rect.center();
        frame(&mut editor, vec![egui::Event::PointerMoved(at)]);
        let press = |pressed: bool| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        frame(&mut editor, vec![press(true)]);
        let (_, hit) = frame(&mut editor, vec![press(false)]);
        assert!(!hit, "the modal backdrop takes the click");
    }

    /// The Campaign tab's link-unit button sends the modder to the Map tab's Story character
    /// field of the selected unit (EDAUD-22); the typed map-file write it replaced is gone, so a
    /// link and the map's own edits go through one document and one Save (EDAUD-03).
    #[test]
    fn the_link_unit_button_goes_to_the_maps_story_field() {
        let dir = std::env::temp_dir().join(format!("editor-link-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("link.map");
        std::fs::write(&path, crate::place::model::tests_support::sample_map()).unwrap();
        let mut editor = Editor::new();
        editor.terrain.open(&path).expect("the map opens");
        {
            let map = editor.terrain.map.as_mut().expect("open");
            crate::place::state(&mut editor.place, map, None, None);
            assert!(editor.place.place_pick(
                map,
                &crate::place::Pick::new(crate::place::Family::Unit, 300, "a"),
                (1, 1)
            ));
            editor.place.selection = crate::place::Selection::Unit(0);
        }
        editor.campaign.ask_select_on_map();
        editor.follow_campaign_requests();
        assert_eq!(editor.tab, Tab::Map);
        assert!(editor.place.focus_story, "the NPC field takes the focus");
        // The request is spent: a second frame asks nothing.
        editor.place.focus_story = false;
        editor.follow_campaign_requests();
        assert!(!editor.place.focus_story);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDAUD-23: an armed cell pick is disarmed when the user leaves the Map tab, changes the
    /// map or the project, so a later click is never thrown to the Campaign tab; and the pick
    /// does not start the Story-character link a select-on-map would.
    #[test]
    fn an_armed_cell_pick_disarms_on_a_tab_map_or_project_change() {
        let dir = std::env::temp_dir().join(format!("editor-cell-pick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pick.map");
        std::fs::write(&path, crate::place::model::tests_support::sample_map()).unwrap();
        let mut editor = Editor::new();

        // Arming shows the Map tab and holds the target.
        editor
            .campaign
            .ask_cell_pick(crate::campaign::PickTarget::AddPortalCell);
        editor.follow_campaign_requests();
        assert_eq!(editor.tab, Tab::Map);
        assert!(editor.place.cell_pick, "the pick is armed");
        assert!(editor.pending_cell_target.is_some());

        // A leave from the Map tab disarms it: the next click places or selects.
        editor.select_tab(Tab::Campaign);
        assert!(!editor.place.cell_pick, "the tab change disarmed the pick");
        assert!(editor.pending_cell_target.is_none(), "the target is gone");
        assert_eq!(editor.campaign.take_cell_pick_request(), None);

        // With a unit selected, the pick still does not start the Story-character link:
        // ask_cell_pick is no select-on-map.
        editor.terrain.open(&path).expect("the map opens");
        editor.watch_map();
        {
            let map = editor.terrain.map.as_mut().expect("open");
            crate::place::state(&mut editor.place, map, None, None);
            assert!(editor.place.place_pick(
                map,
                &crate::place::Pick::new(crate::place::Family::Unit, 300, "a"),
                (1, 1)
            ));
            editor.place.selection = crate::place::Selection::Unit(0);
        }
        editor
            .campaign
            .ask_cell_pick(crate::campaign::PickTarget::AddPortalCell);
        editor.follow_campaign_requests();
        assert!(editor.place.cell_pick);
        assert!(!editor.place.focus_story, "no Story-character link started");
        assert_eq!(editor.tab, Tab::Map);

        // A map change (open, close, swap) disarms it too.
        let second = dir.join("pick2.map");
        std::fs::write(&second, crate::place::model::tests_support::sample_map()).unwrap();
        editor.terrain.open(&second).expect("the second map opens");
        editor.watch_map();
        assert!(!editor.place.cell_pick, "the map change disarmed the pick");
        assert!(editor.pending_cell_target.is_none());

        // A project change (new) disarms it as well.
        editor
            .campaign
            .ask_cell_pick(crate::campaign::PickTarget::AddPortalCell);
        editor.follow_campaign_requests();
        assert!(editor.place.cell_pick);
        editor.new_project();
        assert!(
            !editor.place.cell_pick,
            "the project change disarmed the pick"
        );
        assert!(editor.pending_cell_target.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discarding_drops_the_staged_files_and_the_edits() {
        let dir = std::env::temp_dir().join(format!("editor-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::staged::set_root(Some(dir.clone()));
        crate::staged::write(&dir.join("data/2002.json"), b"{}").unwrap();
        let mut editor = Editor::new();
        editor.dirty = true;
        assert!(editor.has_edits());
        editor.discard_edits();
        assert_eq!(crate::staged::pending_count(), 0, "nothing waits any more");
        assert!(!editor.has_edits());
        assert!(editor.data.dbedit.doc.is_none(), "the table edits are gone");
        assert!(editor.script.buffer.text().is_empty());
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_title_carries_the_unsaved_marker() {
        let project = Project::new();
        assert_eq!(
            window_title(&project, None, false, true),
            "New mod — OpenForce Editor"
        );
        assert_eq!(
            window_title(
                &project,
                Some(std::path::Path::new("x/demo.sfedit")),
                true,
                true
            ),
            "demo * — OpenForce Editor"
        );
        assert_eq!(
            window_title(&project, None, false, false),
            "OpenForce Editor",
            "the start page's empty project is not named"
        );
    }

    #[test]
    fn the_status_line_names_the_file_and_the_save_state() {
        let mut editor = Editor::new();
        assert!(editor.project_line().contains("(no file yet)"));
        assert!(editor.project_line().contains("not saved yet"));
        editor.dirty = true;
        assert!(editor.project_line().contains("unsaved"));
        editor.saved(PathBuf::from("demo.sfedit"));
        assert!(editor.project_line().contains("demo.sfedit"));
        assert!(!editor.project_line().contains("unsaved"));
    }

    /// The window title's marker is the same state the project chip and the status line show:
    /// it appears with a waiting edit and goes when the edit is taken back (round 25, the
    /// "unsaved title over a saved header" check).
    #[test]
    fn the_window_title_marker_follows_the_real_unsaved_state() {
        let mut editor = Editor::new();
        assert!(!editor.has_unsaved());
        let title = window_title(&editor.project, None, editor.has_unsaved(), true);
        assert!(!title.contains('*'), "{title}");
        editor.dirty = true;
        let title = window_title(&editor.project, None, editor.has_unsaved(), true);
        assert!(title.contains('*'), "{title}");
        // The edit is taken back (what an Undo to the clean text does): the marker goes.
        editor.dirty = false;
        let title = window_title(&editor.project, None, editor.has_unsaved(), true);
        assert!(!title.contains('*'), "{title}");
    }

    /// The status bar's two columns fit their bar at every size the editor runs at: the right
    /// column (language + notice) takes at most 70 % and the left always has its rest.
    #[test]
    fn the_status_bar_columns_never_overlap() {
        for total in [640.0_f32, 800.0, 1024.0, 1280.0, 1600.0, 1920.0] {
            for language in [0.0_f32, 40.0, 120.0] {
                for notice in [40.0_f32, 300.0, 900.0] {
                    let (left, right) = status_columns(total, language, notice);
                    assert!(
                        left + right <= total,
                        "{total} / {language} / {notice}: {left} + {right}"
                    );
                    assert!(left >= 0.0 && right >= 0.0, "{left} {right}");
                }
            }
        }
    }

    /// A path's middle is what goes when a notice is too long; its first part and its file's
    /// name stay, and a middle-elided text is never longer than its budget.
    #[test]
    fn a_long_status_notice_is_elided_in_its_middle() {
        assert_eq!(
            shorten_path("D:\\a\\b\\e2_Saltmarch.map"),
            "D:\\\u{2026}\\b\\e2_Saltmarch.map"
        );
        assert_eq!(shorten_path("a/b"), "a/b", "a short path stays as it is");
        let text = "Created D:/very/long/folder/x.map (3 staged files written)";
        let elided = middle_elided(text, 30);
        assert!(elided.starts_with("Created"), "{elided}");
        assert!(elided.ends_with("written)"), "{elided}");
        assert_eq!(elided.chars().count(), 30, "{elided}");
    }

    /// The elided notice fits the width it is given and keeps the state word and the file name,
    /// so the status line never draws it over the project line (EDT-11's status row).
    #[test]
    fn the_elided_notice_fits_its_budget_and_keeps_the_state_words() {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let mut checked = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = egui::TextStyle::Small.resolve(ui.style());
            let text = "Created D:\\spellforce_reconstruction\\Rust\\target\\editor-runs\\quest_save\\work\\project\\maps\\e2_Saltmarch.map";
            let elided = elide_notice(ui, text, 280.0, &font);
            assert!(elided.starts_with("Created"), "{elided}");
            assert!(elided.contains("e2_Saltmarch.map"), "{elided}");
            assert!(
                status_text_width(ui, &elided, &font) <= 281.0,
                "{elided} is still too wide"
            );
            checked = true;
        });
        output.textures_delta.clear();
        assert!(checked, "the frame ran");
    }

    /// The quest_save/spells_view case: a "Created <project> in <folder>" notice on the 1280-point
    /// status bar. Its small-font width fitted the 45 % budget, so the old code returned it whole
    /// and in the body font it was ~18 % wider than its column: the right column clipped its left
    /// edge ("ed Editorproof Quests in D:\…"). The long path is now always shortened in its
    /// middle, and the label is drawn in the font the column was measured with (round 25b).
    #[test]
    fn the_quest_notice_is_shortened_in_its_middle_and_drawn_in_its_measured_font() {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let mut checked = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = egui::TextStyle::Small.resolve(ui.style());
            let notice = "Created Editorproof Quests in D:\\spellforce_reconstruction\\Rust\\target\\editor-runs\\quest_save\\work\\project";
            let language = "English";
            // The status bar is the window's width less the frame's 12-point side margins.
            let total = 1280.0 - 2.0 * style::SPACE_3;
            let language_width = status_text_width(ui, language, &font);
            let wanted = ((total - language_width) * 0.45).clamp(120.0, total * 0.55);
            let budget = notice_room(total, language_width, wanted);
            let elided = elide_notice(ui, notice, budget, &font);
            assert!(elided.starts_with("Created"), "{elided}");
            assert!(elided.contains('\u{2026}'), "{elided}");
            assert!(elided.ends_with("project"), "{elided}");
            let measured = status_text_width(ui, &elided, &font);
            assert!(measured <= budget, "{elided} is wider than {budget}");
            // One font: the drawn label is as wide as the measurement. The old body-size label
            // was ~18 % wider and overran the column's left edge.
            let response = ui.add(notice_label(&elided, false, false));
            assert!(
                (response.rect.width() - measured).abs() <= 1.0,
                "label {} vs measured {measured}",
                response.rect.width()
            );
            checked = true;
        });
        output.textures_delta.clear();
        assert!(checked, "the frame ran");
    }

    #[test]
    fn the_status_line_says_how_old_the_newest_autosave_is() {
        let mut editor = Editor::new();
        assert_eq!(editor.autosave_line(1_000), None, "no snapshot yet");
        editor.saved(PathBuf::from("demo.sfedit"));
        editor.snapshots = vec![Snapshot {
            dir: PathBuf::from("a"),
            name: "a".to_string(),
            meta: settings::SnapshotMeta {
                created: 700,
                project: "demo".to_string(),
                files: 1,
                bytes: 1,
            },
        }];
        assert_eq!(
            editor.autosave_line(1_000).as_deref(),
            Some("autosaved 5 min ago")
        );
    }

    #[test]
    fn save_marks_the_project_clean_and_new_resets_it() {
        let mut editor = Editor::new();
        editor.project.mod_id = "changed".to_string();
        editor.dirty = true;
        editor.saved(PathBuf::from("a.sfedit"));
        assert!(!editor.dirty);
        editor.new_project();
        assert_eq!(editor.project.mod_id, "new-mod");
        assert_eq!(editor.path, None);
        assert!(!editor.dirty);
        assert_eq!(editor.terrain.last_edit(), None);
    }

    #[test]
    fn every_tab_draws_inside_the_shell() {
        // The rail lists every section; the shell's centre must answer each tab.
        for tab in crate::sections::TABS {
            let mut editor = Editor::new();
            editor.select_tab(tab);
            let output = frame(&mut editor);
            assert!(!output.shapes.is_empty(), "{} drew nothing", tab.title());
        }
    }

    #[test]
    fn switching_tabs_keeps_the_editor_state_and_asks_the_shell() {
        let mut editor = Editor::new();
        editor.select_tab(Tab::Data);
        assert_eq!(editor.tab, Tab::Data);
        assert_eq!(editor.take_actions(), vec![Action::Select(Tab::Data)]);
        // Picking the tab it is already on asks for nothing.
        editor.select_tab(Tab::Data);
        assert!(editor.take_actions().is_empty());
        // The bars are the Map tab's; the other tabs use the whole centre.
        editor.select_tab(Tab::Map);
        let output = frame(&mut editor);
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn the_file_menu_asks_for_the_open_dialog() {
        let mut editor = Editor::new();
        editor.ask_open();
        assert!(editor.dialog.is_some());
        assert_eq!(editor.dialog.as_ref().map(|d| d.mode), Some(Dialog::Open));
        editor.ask_save();
        assert_eq!(editor.dialog.as_ref().map(|d| d.mode), Some(Dialog::Save));
        // The dialog starts on the project's path once the project has one.
        editor.path = Some(PathBuf::from("projects/demo.sfedit"));
        assert_eq!(editor.dialog_start(), PathBuf::from("projects/demo.sfedit"));
    }

    #[test]
    fn the_load_dialog_takes_a_project_or_a_map() {
        let mut editor = Editor::new();
        editor.ask_load();
        assert_eq!(editor.dialog.as_ref().map(|d| d.mode), Some(Dialog::Load));
        editor.dialog = Some(FileDialog {
            mode: Dialog::Load,
            path: "maps/demo.map".to_string(),
            title: "Load a project or a map",
        });
        assert_eq!(
            editor.confirm_dialog(),
            Some(Action::OpenMapPath(PathBuf::from("maps/demo.map")))
        );
        editor.dialog = Some(FileDialog {
            mode: Dialog::Load,
            path: "projects/demo".to_string(),
            title: "Load a project or a map",
        });
        assert_eq!(
            editor.confirm_dialog(),
            Some(Action::OpenPath(PathBuf::from("projects/demo.sfedit")))
        );
    }

    #[test]
    fn the_dialog_adds_the_project_extension_and_names_the_action() {
        let mut editor = Editor::new();
        editor.ask_save_at("projects/demo");
        let action = editor.confirm_dialog().expect("a path was typed");
        assert_eq!(
            action,
            Action::SavePath(PathBuf::from("projects/demo.sfedit"))
        );
        assert_eq!(editor.confirm_dialog(), None, "the dialog closes");
        editor.ask_open_at("  ");
        assert_eq!(editor.confirm_dialog(), None, "an empty path asks nothing");
    }

    #[test]
    fn undo_is_routed_by_the_active_tab() {
        // Nothing on the map: the Map tab says so instead of undoing something else.
        let mut editor = Editor::new();
        assert!(!editor.undo());
        assert!(editor.notice.as_ref().is_some_and(|n| !n.is_error()));
        // The settings have no history at all.
        editor.select_tab(Tab::ModSettings);
        assert!(!editor.undo());
        // The Scripts tab joins the project History now (UX-19); with no step, there is nothing.
        editor.select_tab(Tab::Scripts);
        assert!(!editor.undo());
        // A tab swap does not change what undo means for the map: e-mapview's own journal.
        editor.select_tab(Tab::Map);
        assert!(!editor.undo(), "there is no map edit to take back");
    }

    #[test]
    fn the_project_history_names_steps_from_two_editors_and_jumps_between_them() {
        use crate::ui::history::{Owner, Step};
        let mut editor = Editor::new();
        editor.data.dbedit.doc = Some(crate::dbedit::model::testutil::spells_doc());
        editor.select_tab(Tab::Data);
        let faction_step = Step::new(Owner::Faction, "Human Farm: hit points 900");
        {
            let doc = editor.data.dbedit.doc.as_mut().expect("a document");
            doc.as_step(faction_step.clone(), |doc| {
                doc.set_field(2002, 1, "ManaUsage", serde_json::json!(44))
            })
            .expect("the faction edit");
            doc.set_field(2002, 2, "ManaUsage", serde_json::json!(9))
                .expect("the game data edit");
        }
        editor.follow_edits();
        assert_eq!(editor.history.len(), 2);
        assert_eq!(editor.history.cursor(), 2);
        let undo = editor.bar_quicks().undo;
        assert!(undo.enabled);
        assert!(undo.why.contains("ManaUsage"), "{}", undo.why);
        let value = |editor: &Editor, key: i64| {
            editor
                .data
                .dbedit
                .doc
                .as_ref()
                .and_then(|doc| doc.value_of(2002, key, "ManaUsage"))
                .and_then(|value| value.as_u64())
        };
        // Ctrl+Z takes the last step, whichever editor made it.
        assert!(editor.undo());
        assert_eq!(value(&editor, 2), Some(20), "the game data edit went");
        assert_eq!(editor.history.cursor(), 1);
        assert_eq!(
            editor.history.undo_step().map(|step| step.name()),
            Some("Human Farm: hit points 900")
        );
        // Ctrl+Y puts it back.
        assert!(editor.redo());
        assert_eq!(value(&editor, 2), Some(9));
        assert_eq!(editor.history.cursor(), 2);
        // A jump back to the first step takes both back and shows the Factions view its owner
        // names.
        assert!(editor.jump_to_step(0));
        assert_eq!(editor.history.cursor(), 1);
        assert_eq!(value(&editor, 1), Some(44), "the faction edit stays");
        assert_eq!(value(&editor, 2), Some(20), "the later step is taken back");
        assert_eq!(editor.section(), Some(Section::Factions));
        // A jump forward to the last step applies it again.
        assert!(editor.jump_to_step(1));
        assert_eq!(editor.history.cursor(), 2);
        assert_eq!(value(&editor, 2), Some(9));
        assert_eq!(editor.section(), Some(Section::GameData));
        assert_eq!(editor.history.len(), 2, "jumping records no steps");
    }

    /// EDAUD-06: a project undo restores only the fields the step edited. A favourite and a
    /// content file added after the edit are no History steps, so they survive the undo and
    /// the redo brings the edited values back without touching them either.
    #[test]
    fn a_project_undo_restores_only_the_fields_the_step_edited() {
        let mut editor = Editor::new();
        // The typed session, as the project page runs it: the state before the first
        // keystroke waits, and leaving the field records the step.
        let before = editor.project.clone();
        editor.project.display_name = "Renamed mod".to_string();
        editor.project.version = "0.2.0".to_string();
        editor.project_editing = Some(before);
        editor.commit_project_edit("the project's fields");
        editor.follow_edits();
        assert_eq!(editor.history.len(), 1, "one session, one step");
        assert_eq!(
            editor.history.undo_step().map(|s| s.owner()),
            Some(Owner::Project)
        );

        // After the edit, two changes that are no History step: a starred asset and the
        // content file an import added.
        editor.project.favourites = vec!["texture/ember_sword.ktx2".to_string()];
        editor.project.content = vec![crate::project::ContentFile {
            path: "maps/added.map".to_string(),
            kind: "map".to_string(),
        }];

        // The undo takes the name and the version back and nothing else.
        assert!(editor.undo());
        assert_eq!(editor.project.display_name, "New mod");
        assert_eq!(editor.project.version, "0.1.0");
        assert_eq!(
            editor.project.favourites,
            vec!["texture/ember_sword.ktx2".to_string()],
            "the favourite is no History step, the undo leaves it"
        );
        assert_eq!(editor.project.content.len(), 1, "the content file survives");

        // The redo brings the edited values back; the non-steps still stay.
        assert!(editor.redo());
        assert_eq!(editor.project.display_name, "Renamed mod");
        assert_eq!(editor.project.version, "0.2.0");
        assert_eq!(editor.project.favourites.len(), 1);
        assert_eq!(editor.project.content.len(), 1);
    }

    /// EDAUD-49: a named map marker is saved with the project (no History step of its
    /// own, like a favourite), and a project undo does not take it back with the
    /// step's fields; the redo brings the edited fields without dropping it either.
    #[test]
    fn a_named_marker_survives_a_project_undo() {
        let mut editor = Editor::new();
        let before = editor.project.clone();
        editor.project.display_name = "Renamed mod".to_string();
        editor.project_editing = Some(before);
        editor.commit_project_edit("the project's fields");
        editor.follow_edits();

        // After the edit, the quest form's save-as-marker: the shell writes it with
        // the project and marks the project dirty, no History step.
        editor.project.markers.push(crate::project::MapMarker {
            name: "The old bridge".to_string(),
            map: "Campaign\\001_liannon".to_string(),
            cell: (120, 84),
            radius: 6,
        });
        editor.dirty = true;

        assert!(editor.undo());
        assert_eq!(editor.project.display_name, "New mod");
        assert_eq!(editor.project.markers.len(), 1, "the marker survives");
        assert_eq!(editor.project.markers[0].name, "The old bridge");

        assert!(editor.redo());
        assert_eq!(editor.project.display_name, "Renamed mod");
        assert_eq!(editor.project.markers.len(), 1);
    }

    /// EDAUD-49 review: the marker combo's Remove reaches the shell — the named marker leaves
    /// the project's markers and the project is dirty until one Save. The other markers and
    /// the maps stay.
    #[test]
    fn a_markers_remove_reaches_the_shell() {
        let mut editor = Editor::new();
        editor.select_tab(Tab::Campaign);
        for (name, map) in [
            ("Gate A", "Campaign\\001_liannon"),
            ("Gate B", "Campaign\\001_liannon"),
            ("Gate A", "Campaign\\002_nordmar"),
        ] {
            editor.project.markers.push(crate::project::MapMarker {
                name: name.to_string(),
                map: map.to_string(),
                cell: (12, 10),
                radius: 3,
            });
        }
        editor.campaign.quest_ui.marker_remove =
            Some(("Gate A".to_string(), "Campaign\\001_liannon".to_string()));
        let _ = frame(&mut editor);
        assert_eq!(
            editor.project.markers.len(),
            2,
            "only the named marker on its map is dropped"
        );
        assert_eq!(editor.project.markers[0].name, "Gate B");
        assert_eq!(editor.project.markers[1].map, "Campaign\\002_nordmar");
        assert!(editor.dirty, "the remove waits for one Save");
    }

    /// EDAUD-46 review: a check whose thread dies without a result (a panic included) is
    /// never mistaken for one still running — the job is cleared and the section says why.
    #[test]
    fn a_panicking_check_clears_its_job_and_says_so() {
        let mut editor = Editor::new();
        editor.check_job = Some(crate::background::Job::start(
            "Checking the mod",
            |_report| -> crate::package::steps::CheckReport {
                panic!("the check blew up");
            },
        ));
        for _ in 0..500 {
            editor.follow_check(false);
            if editor.check_job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(editor.check_job.is_none(), "the failed slot is cleared");
        let Some(Notice::Error(text)) = &editor.notice else {
            panic!("the failure is an error notice: {:?}", editor.notice);
        };
        assert!(text.contains("the check failed"), "{text}");
        assert!(text.contains("panic"), "{text}");
    }

    /// EDAUD-46 review: the chained original check's thread dying without a result clears its
    /// job and says so too.
    #[test]
    fn a_panicking_original_check_clears_its_job_and_says_so() {
        let mut editor = Editor::new();
        editor.original_job = Some(crate::background::Job::start(
            "Checking the original",
            |_report| -> Vec<crate::ui::problems::Problem> {
                panic!("the original check blew up");
            },
        ));
        for _ in 0..500 {
            editor.follow_original_check();
            if editor.original_job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(editor.original_job.is_none(), "the failed slot is cleared");
        let Some(Notice::Error(text)) = &editor.notice else {
            panic!("the failure is an error notice: {:?}", editor.notice);
        };
        assert!(text.contains("the original check failed"), "{text}");
    }

    /// EDAUD-46 review: a heavy load read for one project must not land in the project that
    /// replaced it — a new project abandons the running loads, and the finished read applies
    /// nothing.
    #[test]
    fn a_new_project_abandons_a_running_load() {
        let mut editor = Editor::new();
        editor
            .campaign
            .load(std::path::Path::new("Z:/no-such-install"));
        assert!(editor.campaign.load_job().is_some(), "the read is running");
        editor.new_project();
        assert!(
            editor.campaign.load_job().is_none(),
            "the read was abandoned with the old project"
        );
        // The thread's read runs to its end detached; whatever it found applies to nothing.
        std::thread::sleep(std::time::Duration::from_millis(300));
        editor.campaign.follow_load();
        assert!(!editor.campaign.is_loaded(), "nothing was applied");
        assert!(editor.campaign.progression_job().is_none());
    }

    /// EDAUD-46: the database load runs off the UI thread — the load's job is running right
    /// after the click (the window stays live), and the wait-for-it path applies the document,
    /// the catalogue and the spell view from the reads.
    #[test]
    fn a_database_load_runs_off_the_ui_thread() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        };
        let mut editor = Editor::new();
        editor.data.load(std::path::Path::new(&install));
        assert!(
            editor.data.load_job_line().is_some(),
            "the load's job is running; the window is not blocked"
        );
        // The scripted path waits for the thread and applies everything.
        editor.data.follow_load_blocking();
        assert!(editor.data.dbedit.doc.is_some(), "the document is applied");
        assert!(
            !editor
                .data
                .catalog
                .catalog()
                .entries(crate::catalog::Kind::Units)
                .is_empty(),
            "the catalogue is built from the same read"
        );
        assert!(
            editor
                .data
                .spells()
                .doc()
                .is_some_and(|doc| doc.has_table(2002)),
            "the spell view's document is applied"
        );
    }

    /// EDAUD-46: the campaign load (the install's database and its maps) runs off the UI
    /// thread; the wait-for-it path applies the chains.
    #[test]
    fn a_campaign_load_runs_off_the_ui_thread() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        };
        let mut editor = Editor::new();
        editor.campaign.load(std::path::Path::new(&install));
        assert!(
            editor.campaign.load_job().is_some(),
            "the load's job is running"
        );
        editor.campaign.follow_load_blocking();
        assert!(editor.campaign.is_loaded(), "the campaign data is applied");
        assert!(editor.campaign.chain().is_some(), "the chains are built");
    }

    /// EDAUD-46: a Check mod runs off the UI thread; the wait-for-it path applies the Problems
    /// and leaves no job behind.
    #[test]
    fn a_check_runs_off_the_ui_thread() {
        let dir = std::env::temp_dir().join(format!("editor-check-bg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp project");
        let project = crate::project::Project::new();
        let path = dir.join("demo.sfedit");
        std::fs::write(&path, project.to_json().expect("json")).expect("write");
        let mut editor = Editor::new();
        editor.start_check(dir.clone(), None);
        assert!(editor.check_job_line().is_some(), "the check is running");
        editor.check_finish(false);
        assert!(editor.check_job_line().is_none(), "the check is applied");
        assert!(editor.check_job.is_none() && editor.original_job.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cutscene_edit_is_one_project_history_step_and_ctrl_z_takes_it_back() {
        let dir = std::env::temp_dir().join(format!(
            "openforce-editor-cine-history-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let install = dir.join("install");
        let scripts = install.join("script").join("p1");
        std::fs::create_dir_all(&scripts).expect("the temp script tree");
        std::fs::write(
            scripts.join("n0_CutsceneT.lua"),
            "CreateCutScene\n{\n\tName = \"T\", CameraScript = \"\", PlayOnlyOnce = TRUE,\n\t\
             BeginConditions = {},\n\tBeginActions = {},\n\tTimedActions =\n\t{\n\t\t[0] = {},\n\t\
             \t[20] =\n\t\t{\n\t\t\tGoto {X = 1, Y = 2, NpcId = 5},\n\t\t},\n\t},\n}\n",
        )
        .expect("the temp cutscene script");
        let mod_dir = dir.join("mod");
        std::fs::create_dir_all(&mod_dir).expect("the temp mod folder");

        let mut editor = Editor::new();
        editor.select_tab(Tab::Cinematics);
        let mut cinematic = crate::cinematic::CinematicState::new();
        cinematic.load(&install);
        cinematic.set_mod_dir(Some(&mod_dir));
        // The scripted add needs the load's scripts: wait for the load's thread, exactly as the
        // shell's `cinematic:INSTALL` step does (EDAUD-46).
        cinematic.follow_load_blocking();
        cinematic
            .apply_step("add=LookAtDirection,actor:5,3")
            .expect("the cutscene edit");
        editor.cinematic = cinematic;

        // The edit is one named step, and Ctrl+Z on the Cutscenes tab routes to that editor's
        // stack through the project History (UX-06, UX-21).
        editor.follow_edits();
        assert_eq!(editor.history.len(), 1);
        assert_eq!(
            editor.history.undo_step().map(|step| step.owner()),
            Some(Owner::Cutscene)
        );
        let has_block = |editor: &Editor, name: &str| {
            editor.cinematic.timeline().is_some_and(|timeline| {
                timeline
                    .tracks
                    .iter()
                    .any(|track| track.items.iter().any(|item| item.name == name))
            })
        };
        assert!(has_block(&editor, "LookAtDirection"));
        assert!(editor.undo(), "Ctrl+Z takes the cutscene edit back");
        assert_eq!(editor.history.cursor(), 0);
        assert!(!has_block(&editor, "LookAtDirection"));
        assert!(editor.redo(), "Ctrl+Y brings it back");
        assert!(has_block(&editor, "LookAtDirection"));
        assert_eq!(editor.history.len(), 1, "undo and redo record no steps");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_title_bar_controls_say_what_they_need() {
        let editor = Editor::new();
        let quicks = editor.bar_quicks();
        // Play needs a map, Check mod a saved project; a new project is never saved.
        assert!(!quicks.play.enabled);
        assert!(quicks.play.why.contains("map"));
        assert!(!quicks.check.enabled);
        assert!(quicks.check.why.contains("Save"));
        assert!(quicks.save.enabled, "a new project has never been saved");
        assert!(quicks.save.why.contains("file"), "{}", quicks.save.why);
        for quick in [
            &quicks.undo,
            &quicks.redo,
            &quicks.save,
            &quicks.check,
            &quicks.play,
        ] {
            assert!(!quick.why.is_empty(), "a control always says something");
        }
        assert!(editor.can_save(), "a new project has never been saved");
    }

    /// Before any edit nothing is staged and nothing is unsaved: a new project says it has no
    /// file yet, and Save stays available to give it one.
    #[test]
    fn a_new_project_has_no_unsaved_work_before_an_edit() {
        let mut editor = Editor::new();
        assert_eq!(crate::staged::pending_count(), 0);
        for tab in [Tab::Spells, Tab::Scripts, Tab::Particles] {
            editor.select_tab(tab);
            let _ = frame(&mut editor);
            assert_eq!(editor.dirty_items(), Vec::<&str>::new(), "{}", tab.title());
        }
        assert!(!editor.has_unsaved() && !editor.has_edits());
        assert!(editor.never_saved() && editor.can_save());
        let line = editor.project_line();
        assert!(line.contains("not saved yet"), "{line}");
        assert!(!line.contains("unsaved"), "{line}");
        editor.dirty = true;
        assert_eq!(editor.dirty_items(), vec!["project"]);
        editor.saved(PathBuf::from("demo.sfedit"));
        assert!(!editor.can_save(), "a written project has nothing to save");
    }

    /// Ctrl+S on the Scripts tab is the editor's one project Save: one request to the shell, and
    /// the view does not write or stage the buffer on its own.
    #[test]
    fn ctrl_s_on_the_scripts_tab_is_the_one_project_save() {
        let mut editor = Editor::new();
        editor.select_tab(Tab::Scripts);
        assert!(editor.script.apply_typed("x = 1\n".to_string()));
        let ctx = egui::Context::default();
        let pass = |editor: &mut Editor, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1600.0, 900.0),
                )),
                events,
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_pass(input, |ctx| editor.ui(ctx));
            output.textures_delta.clear();
        };
        pass(&mut editor, Vec::new());
        let _ = editor.take_actions();
        pass(
            &mut editor,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                // What the window sends for Ctrl on Windows.
                modifiers: egui::Modifiers {
                    ctrl: true,
                    command: true,
                    ..egui::Modifiers::NONE
                },
            }],
        );
        let saves = editor
            .take_actions()
            .into_iter()
            .filter(|action| *action == Action::SaveProject)
            .count();
        assert_eq!(saves, 1);
        assert!(
            editor.script.buffer.is_dirty(),
            "the shell's one Save writes the buffer, not the view"
        );
    }

    #[test]
    fn the_campaign_tab_takes_its_undo_from_the_project_history() {
        // UX-18: the campaign editor has joined the project History; its named step is what
        // Ctrl+Z takes, and the old one-stack "no redo" row is gone.
        let mut editor = Editor::new();
        editor.select_tab(Tab::Campaign);
        let quicks = editor.bar_quicks();
        assert!(!quicks.undo.enabled);
        assert!(!quicks.redo.enabled);
        editor
            .history
            .record(Owner::Campaign, "quest 46: objective added");
        let quicks = editor.bar_quicks();
        assert!(quicks.undo.enabled, "{}", quicks.undo.why);
        assert!(quicks.undo.why.contains("quest 46"), "{}", quicks.undo.why);
        assert!(quicks.undo.why.contains("Campaign"), "{}", quicks.undo.why);
    }

    /// UX-16: the Spells rail item opens its own tab; the old names still resolve, and the Game
    /// data chip stays the in-tab alias for the same editor.
    #[test]
    fn the_spells_rail_item_opens_its_own_tab_and_the_old_names_follow() {
        use crate::sections::locate;
        let mut editor = Editor::new();
        editor.open_section(Section::Spells);
        assert_eq!(editor.tab, Tab::Spells);
        assert_eq!(editor.section(), Some(Section::Spells));
        // The old script names land on the same view.
        for name in ["Spells", "spells", "spell"] {
            let mut editor = Editor::new();
            editor.open_route(locate(name).expect("a route"));
            assert_eq!(editor.tab, Tab::Spells, "{name}");
        }
        // Game data still opens the catalogue; its Spells chip is the alias inside the tab.
        let mut editor = Editor::new();
        editor.open_route(locate("Game data").expect("a route"));
        assert_eq!(editor.tab, Tab::Data);
        editor.open_route(Route::on(Tab::Data, Focus::Spells));
        assert_eq!(editor.tab, Tab::Data);
    }

    /// UX-16: one level edit is one named project-History step, Ctrl+Z takes it on the spell
    /// document, Ctrl+Y puts it back, and the editor has no private undo row.
    #[test]
    fn a_spell_level_edit_is_one_history_step_and_ctrl_z_takes_it_back() {
        let mut editor = Editor::new();
        editor
            .data
            .spells_mut()
            .set_test_doc(crate::dbedit::model::testutil::spells_doc());
        editor.select_tab(Tab::Spells);
        let value = |editor: &mut Editor| {
            editor
                .data
                .spells_mut()
                .doc()
                .and_then(|doc| doc.value_of(2002, 1, "ManaUsage"))
                .and_then(|value| value.as_u64())
        };
        assert_eq!(value(&mut editor), Some(10));
        editor
            .data
            .spells_mut()
            .apply_step("set=1,ManaUsage,42")
            .expect("the level edit");
        editor.follow_edits();
        assert_eq!(editor.history.len(), 1, "one edit, one History step");
        assert_eq!(
            editor.history.undo_step().map(|step| step.owner()),
            Some(Owner::Spells)
        );
        assert!(
            editor
                .history
                .undo_step()
                .is_some_and(|step| step.name().contains("mana 10 -> 42")),
            "{:?}",
            editor.history.undo_step().map(|step| step.name())
        );
        assert_eq!(value(&mut editor), Some(42));
        let quicks = editor.bar_quicks();
        assert!(quicks.undo.enabled, "{}", quicks.undo.why);
        assert!(quicks.undo.why.contains("Spells"), "{}", quicks.undo.why);
        // Ctrl+Z routes the step to the spell document, not the Game data document.
        assert!(editor.undo());
        assert_eq!(value(&mut editor), Some(10));
        assert_eq!(editor.history.cursor(), 0);
        // Ctrl+Y brings it back.
        assert!(editor.redo());
        assert_eq!(value(&mut editor), Some(42));
        assert_eq!(editor.history.cursor(), 1);
        assert_eq!(editor.history.len(), 1, "undo and redo record no steps");
        // A rail jump to the step shows the Spells view that owns it.
        assert!(editor.jump_to_step(0));
        assert_eq!(editor.tab, Tab::Spells);
        assert_eq!(editor.section(), Some(Section::Spells));
    }

    /// UX-16: a cue's Show in Effects asks for the Effects tab; the request is taken once, and
    /// entering the tab copies the effect into the particle editor.
    #[test]
    fn the_effect_jump_opens_the_effects_tab_once() {
        let mut editor = Editor::new();
        editor.data.spells_mut().request_named_effect("FireBurst");
        editor.follow_spell_effect();
        assert_eq!(editor.tab, Tab::Particles);
        assert_eq!(editor.pending_effect.as_deref(), Some("FireBurst"));
        assert_eq!(editor.section(), Some(Section::Effects));
        // The request is drained: a second frame asks for nothing.
        editor.follow_spell_effect();
        assert_eq!(editor.pending_effect.as_deref(), Some("FireBurst"));
        // Entering the tab starts the library's read; the copy lands when the read's result
        // is applied (the panel's poll in the app, follow_load_blocking here).
        editor.prepare_tab();
        editor.particles.follow_load_blocking();
        editor.prepare_tab();
        assert_eq!(editor.pending_effect, None);
        // The copy itself needs the install's effect library.
        if editor.install_dir().is_none() {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        }
        let name = editor.particles.document().map(|doc| doc.name.clone());
        assert!(
            name.as_deref()
                .is_some_and(|name| name.contains("FireBurst")),
            "the effect is copied into the Effects editor: {name:?}"
        );
    }

    /// EDT-06: an effect edit enters the project History under `Owner::Effect`, and the project
    /// undo and redo act on the Effects editor's stack from any tab.
    #[test]
    fn an_effect_edit_is_a_project_history_step() {
        let mut editor = Editor::new();
        editor.select_tab(Tab::Particles);
        assert!(editor.tab_joins_history(), "the Effects tab has joined");
        assert!(!editor.bar_quicks().undo.enabled);
        editor.particles.apply_step("new=Ember").expect("new");
        editor.particles.apply_step("count=24").expect("edit");
        editor.follow_edits();
        assert_eq!(editor.history.len(), 1);
        let step = editor.history.undo_step().expect("a step");
        assert_eq!(step.owner(), Owner::Effect);
        assert_eq!(step.name(), "Ember: particle count");
        let count = |editor: &Editor| {
            editor
                .particles
                .document()
                .and_then(|doc| doc.movie_of(doc.root))
                .map(|movie| movie.particles)
        };
        editor.select_tab(Tab::Spells);
        assert!(editor.undo());
        assert_eq!(count(&editor), Some(12));
        assert_eq!(editor.history.cursor(), 0);
        assert!(editor.redo());
        assert_eq!(count(&editor), Some(24));
        editor.follow_edits();
        assert_eq!(editor.history.len(), 1, "undo and redo record no steps");
        assert!(editor.jump_to_step(0));
        assert_eq!(editor.tab, Tab::Particles);
    }

    /// EDITOR-FACTION-14: an AI control is one step of the project History under
    /// `Owner::FactionAi`, the project undo and redo act on the section from any tab, and the
    /// section's work counts for the one Save and the Problems checklist.
    #[test]
    fn an_ai_profile_control_is_one_project_history_step() {
        let mut editor = Editor::new();
        let Some(install) = editor.install_dir() else {
            println!("skip: no game folder");
            return;
        };
        editor.data.load(&install);
        // The read's thread applies the tables before the step runs (EDAUD-46).
        editor.data.follow_load_blocking();
        if editor.data.dbedit.doc.is_none() {
            println!("skip: the game data does not load");
            return;
        }
        editor.faction_step("race=1").expect("the human race opens");
        editor.follow_edits();
        let before = editor.history.len();
        editor
            .faction_step("ai=defence,fortified")
            .expect("the preset");
        editor.faction_step("ai=margin,0.1").expect("the margin");
        editor.faction_step("ai=add-unit").expect("a roster unit");
        editor.follow_edits();
        assert_eq!(editor.history.len(), before + 3, "one step per control");
        let step = editor.history.undo_step().expect("a step");
        assert_eq!(step.owner(), Owner::FactionAi);
        assert!(step.name().contains("AI army adds"), "{}", step.name());
        assert!(editor.dirty_items().contains(&"AI profiles"));
        assert!(
            !editor.dirty_items().contains(&"game data"),
            "an AI edit is no table edit"
        );
        let profile = |editor: &Editor| editor.faction.ai.profile(1);
        editor.select_tab(Tab::Spells);
        assert!(editor.undo());
        assert_eq!(profile(&editor).army, None);
        assert_eq!(profile(&editor).defence, Some(sf_ai::Defence::Fortified));
        assert!(editor.redo());
        assert!(profile(&editor).army.is_some());
        // The checklist reads the section: an id the race has not got is a warning row.
        editor
            .faction_step("ai=add-building,60000")
            .expect("an id is not the schema's business");
        editor.follow_edits();
        let revision = editor.data.dbedit.revision();
        editor.faction.facts.set_ai(&editor.faction.ai);
        let doc = editor.data.dbedit.doc.as_ref().expect("the tables");
        let facts = editor
            .faction
            .facts
            .get(doc, 1, revision)
            .expect("the race");
        let rule = facts
            .checklist
            .items
            .iter()
            .find(|item| item.id == "faction.ai")
            .expect("the AI rule");
        assert!(!rule.passed && rule.message.contains("60000"), "{rule:?}");
        // Problems lists that one row for the race: only the AI section touched it.
        let rows = editor.faction.facts.problems(doc, revision);
        let mine: Vec<_> = rows
            .iter()
            .filter(|row| row.place.starts_with("race 1 "))
            .collect();
        assert_eq!(mine.len(), 1, "{rows:?}");
        assert!(mine.iter().all(|row| row.message.contains("60000")));
        // Out of the schema's bounds: refused, and no step.
        let steps = editor.history.len();
        assert!(editor.faction_step("ai=margin,0.5").is_err());
        editor.follow_edits();
        assert_eq!(editor.history.len(), steps);
        // Undoing everything leaves nothing waiting for the Save.
        while editor.history.can_undo() {
            assert!(editor.undo());
        }
        assert!(!editor.faction.ai.has_unsaved());
        assert!(!editor.dirty_items().contains(&"AI profiles"));
    }

    #[test]
    fn the_scripts_tab_takes_its_undo_from_the_project_history() {
        // UX-19: the script editor feeds the project History; Ctrl+Z names the script step, and
        // the old private undo row is gone.
        let mut editor = Editor::new();
        editor.select_tab(Tab::Scripts);
        assert!(editor.tab_joins_history(), "the Scripts tab has joined");
        let quicks = editor.bar_quicks();
        assert!(!quicks.undo.enabled);
        assert!(!quicks.redo.enabled);
        editor.history.record(Owner::Scripts, "Quest.lua: typed");
        let quicks = editor.bar_quicks();
        assert!(quicks.undo.enabled, "{}", quicks.undo.why);
        assert!(quicks.undo.why.contains("Quest.lua"), "{}", quicks.undo.why);
        assert!(quicks.undo.why.contains("Scripts"), "{}", quicks.undo.why);
        // Redo needs an undone step; the one applied step is not it.
        assert!(!quicks.redo.enabled);
    }

    #[test]
    fn typing_in_a_game_script_makes_the_override_and_one_history_step() {
        let dir = std::env::temp_dir().join(format!(
            "openforce-editor-script-history-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mod_dir = dir.join("mod");
        let base_script = dir.join("install").join("script").join("gds");
        std::fs::create_dir_all(&mod_dir).expect("the temp mod folder");
        std::fs::create_dir_all(&base_script).expect("the temp script tree");
        let base = base_script.join("Quest.lua");
        std::fs::write(&base, "x = 1\n").expect("the temp script");

        let mut editor = Editor::new();
        editor
            .script
            .set_sources(Some(&mod_dir), Some(&dir.join("install")));
        editor.select_tab(Tab::Scripts);
        assert!(editor.script.open(&base));
        assert!(editor.script.readonly);

        // The first typed change makes the mod's copy and is its first undo entry.
        assert!(editor.script.apply_typed("x = 2\n".to_string()));
        assert!(!editor.script.readonly);
        let copy = mod_dir.join("script").join("gds").join("Quest.lua");
        assert_eq!(editor.script.buffer.path(), Some(copy.as_path()));
        editor.follow_edits();
        assert_eq!(editor.history.len(), 1, "one edit, one step");
        assert_eq!(
            editor
                .history
                .undo_step()
                .map(crate::ui::history::Step::owner),
            Some(Owner::Scripts)
        );
        assert_eq!(editor.history.cursor(), 1);

        // Ctrl+Z on the Scripts tab routes through the project History to the script buffer.
        assert!(editor.undo(), "Ctrl+Z takes the script edit back");
        assert_eq!(editor.script.buffer.text(), "x = 1\n");
        assert_eq!(editor.history.cursor(), 0);
        assert_eq!(editor.history.len(), 1, "undo records no step");
        assert!(editor.redo(), "Ctrl+Y brings it back");
        assert_eq!(editor.script.buffer.text(), "x = 2\n");
        assert_eq!(editor.history.len(), 1, "redo records no step");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_script_syntax_error_lands_in_the_problems_dock_at_its_line() {
        let dir = std::env::temp_dir().join(format!(
            "openforce-editor-script-problems-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mod_dir = dir.join("mod");
        let scripts = mod_dir.join("script");
        std::fs::create_dir_all(&scripts).expect("the temp script tree");
        let script = scripts.join("Broken.lua");
        std::fs::write(&script, "local a = 1\n\nx = = 1\n").expect("the temp script");

        let mut editor = Editor::new();
        editor.script.set_sources(Some(&mod_dir), None);
        editor.select_tab(Tab::Scripts);
        assert!(editor.script.open(&script));
        editor.script.refresh_problems();
        editor.refresh_problems(std::time::Instant::now());

        // The one Problems list holds it: the Script source, the line, and Go back to it.
        let rows = editor.problems.rows_of(Source::Script);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].severity, crate::ui::problems::Severity::Error);
        assert_eq!(rows[0].source, Source::Script);
        assert!(rows[0].place.ends_with("Broken.lua:3"), "{}", rows[0].place);
        assert_eq!(
            rows[0].jump,
            Some(Jump::Line {
                path: script.clone(),
                line: 3
            })
        );
        // It is the shared list the dock and the rail read, and the section opens that tab.
        assert!(editor.problem_counts().errors >= 1);
        editor.show_dock_tab(dock::DockTab::Problems);
        assert_eq!(editor.dock.tab, dock::DockTab::Problems);
        // The Go button re-opens the script at its line (the same path the row names).
        editor.go_to_problem(&Jump::Line {
            path: script.clone(),
            line: 3,
        });
        assert_eq!(editor.tab, Tab::Scripts);
        assert_eq!(editor.script.buffer.path(), Some(script.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDAUD-31: a syntax error in the game's read-only script is a note, not an error: it is not
    /// the mod's, cannot be fixed here, and must not count on the rail or beside Check mod.
    #[test]
    fn a_read_only_game_scripts_syntax_error_is_a_note_not_an_error() {
        let dir = std::env::temp_dir().join(format!(
            "openforce-editor-readonly-problems-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mod_dir = dir.join("mod");
        let base = dir.join("install").join("script").join("gds");
        std::fs::create_dir_all(&mod_dir).expect("the temp mod folder");
        std::fs::create_dir_all(&base).expect("the temp script tree");
        let script = base.join("Broken.lua");
        std::fs::write(&script, "local a = 1\n\nx = = 1\n").expect("the temp script");

        let mut editor = Editor::new();
        editor
            .script
            .set_sources(Some(&mod_dir), Some(&dir.join("install")));
        editor.select_tab(Tab::Scripts);
        assert!(editor.script.open(&script));
        assert!(editor.script.readonly);
        editor.script.refresh_problems();
        editor.refresh_problems(std::time::Instant::now());

        let rows = editor.problems.rows_of(Source::Script);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].severity, crate::ui::problems::Severity::Info);
        assert!(rows[0].message.contains("read-only"), "{}", rows[0].message);
        assert_eq!(
            editor.problem_counts(),
            ProblemCounts::new(true, 0, 0),
            "the note adds no error or warning to the title bar"
        );
        let badges = chrome::RailBadge::of(&editor.problems);
        assert!(
            badges.iter().all(|badge| badge.section != Section::Scripts),
            "{badges:?}"
        );
        // The same syntax error in a mod script stays an error.
        let own = mod_dir.join("script").join("Mine.lua");
        std::fs::create_dir_all(own.parent().expect("parent")).expect("the mod script tree");
        std::fs::write(&own, "x = = 1\n").expect("the temp mod script");
        assert!(editor.script.open(&own));
        assert!(!editor.script.readonly);
        editor.script.refresh_problems();
        editor.refresh_problems(std::time::Instant::now());
        assert_eq!(
            editor.problems.rows_of(Source::Script)[0].severity,
            crate::ui::problems::Severity::Error
        );
        assert_eq!(editor.problem_counts().errors, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Problems row's Go reaches the line of the script that is already open, even while the
    /// buffer is dirty (the live syntax check names the open buffer); a different script still
    /// waits for the Save (UX-22, found by the hub scenario).
    #[test]
    fn a_problems_go_reaches_the_open_scripts_line_while_it_is_dirty() {
        let dir =
            std::env::temp_dir().join(format!("editor-problem-open-line-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let scripts = dir.join("mod/script");
        std::fs::create_dir_all(&scripts).expect("the temp script tree");
        let script = scripts.join("Broken.lua");
        std::fs::write(&script, "local a = 1\n\nx = = 1\n").expect("the temp script");
        let other = scripts.join("Other.lua");
        std::fs::write(&other, "local b = 2\n").expect("the other script");

        let mut editor = Editor::new();
        let mod_dir = dir.join("mod");
        editor.script.set_sources(Some(&mod_dir), None);
        editor.select_tab(Tab::Scripts);
        assert!(editor.script.open(&script));
        editor.script.apply_step("type=-- a change").expect("typed");
        assert!(editor.script.buffer.is_dirty());
        // The row the live check feeds names the open buffer: Go shows its line.
        editor.go_to_problem(&Jump::Line {
            path: script.clone(),
            line: 3,
        });
        assert_eq!(editor.tab, Tab::Scripts);
        assert_eq!(editor.script.buffer.path(), Some(script.as_path()));
        assert!(
            editor
                .notice
                .as_ref()
                .is_some_and(|notice| notice.text().contains("Showing line 3")),
            "{:?}",
            editor.notice
        );
        // A different script is still refused while this buffer waits for Save.
        editor.go_to_problem(&Jump::Line {
            path: other,
            line: 1,
        });
        assert_eq!(editor.script.buffer.path(), Some(script.as_path()));
        assert!(editor
            .notice
            .as_ref()
            .is_some_and(|notice| notice.text().contains("save the open script")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_rail_section_opens_its_content() {
        // The rail's words are routes, and every item is one the centre or a window shows.
        for section in Section::ALL {
            let mut editor = Editor::new();
            editor.open_section(section);
            let output = frame(&mut editor);
            assert!(
                !output.shapes.is_empty(),
                "{} drew nothing",
                section.title()
            );
            let route = section.route().expect("every rail item opens something");
            assert_eq!(
                editor.section(),
                Some(section),
                "{} stays marked on the rail",
                section.title()
            );
            if let Some(tab) = route.tab_of() {
                assert_eq!(editor.tab, tab, "{} opens its tab", section.title());
            }
            if route == Route::ImportWindow {
                assert!(editor.import_open, "Assets opens the import window");
            }
        }
    }

    #[test]
    fn the_settings_item_is_a_tab_that_remembers_its_page() {
        let mut editor = Editor::new();
        editor.open_section(Section::Settings);
        assert_eq!(editor.tab, Tab::Settings);
        assert_eq!(editor.section(), Some(Section::Settings));
        let output = frame(&mut editor);
        assert!(!output.shapes.is_empty(), "the Settings tab draws");
        // A page chosen in the tab is remembered across looking at another tab, and closes
        // with the tab when another section is selected.
        editor.settings_state.page = settings::SettingsPage::Autosave;
        editor.settings_state.search = "language".to_string();
        let _ = frame(&mut editor);
        assert_eq!(editor.settings.settings_page, "autosave");
        editor.open_section(Section::Maps);
        assert_eq!(editor.tab, Tab::Map);
        assert_ne!(editor.section(), Some(Section::Settings));
        editor.open_section(Section::Settings);
        assert_eq!(editor.tab, Tab::Settings);
        assert_eq!(editor.settings_state.page, settings::SettingsPage::Autosave);
        assert_eq!(editor.settings_state.search, "language");
        // The remembered page is what a fresh editor reads back from the settings file.
        let mut fresh = Editor::with_settings(editor.settings.clone(), None);
        fresh.open_settings();
        assert_eq!(fresh.settings_state.page, settings::SettingsPage::Autosave);
    }

    #[test]
    fn the_settings_command_opens_the_settings_tab() {
        let mut editor = Editor::new();
        let command = crate::ui::commands::by_id("go.settings").expect("go.settings is registered");
        editor.run_command(command);
        assert_eq!(editor.tab, Tab::Settings);
        assert_eq!(editor.section(), Some(Section::Settings));
        let output = frame(&mut editor);
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn the_start_page_asks_for_the_dialog_and_hides_behind_a_project() {
        let mut editor = Editor::new();
        editor.show_start_page();
        let output = frame(&mut editor);
        assert!(!output.shapes.is_empty(), "the start page draws");
        assert!(editor.start_open);
        // A tab click leaves the page, as the rail's items do.
        editor.select_tab(Tab::Data);
        assert!(!editor.start_open);
        // The New-project dialog opens from the page's action.
        editor.open_new_project(crate::ui::start::Template::Quest);
        assert!(editor.new_project.is_some());
        let output = frame(&mut editor);
        assert!(!output.shapes.is_empty(), "the dialog draws over the page");
    }

    #[test]
    fn a_project_the_editor_opened_joins_the_recent_list() {
        let mut editor = Editor::new();
        let project = Project::new();
        editor.opened(project, PathBuf::from("C:\\mods\\demo\\demo.sfedit"));
        assert_eq!(editor.settings.recent.len(), 1);
        assert_eq!(editor.settings.recent[0].name, "New mod");
        assert!(!editor.start_open);
        // The session names the project and the tab, so a start can restore them.
        assert_eq!(
            editor.settings.session.project.as_deref(),
            Some(std::path::Path::new("C:\\mods\\demo\\demo.sfedit"))
        );
        assert_eq!(editor.settings.session.tab.as_deref(), Some("map"));
    }

    /// A bare project name lives in the working folder: its staged writes are held under `.`
    /// (not under an empty parent, which matched nothing and let edits reach the disk at once).
    #[test]
    fn a_bare_project_name_stages_under_the_working_folder() {
        let mut editor = Editor::new();
        editor.opened(Project::new(), PathBuf::from("demo.sfedit"));
        assert_eq!(editor.project_dir(), Some(PathBuf::from(".")));
        assert!(crate::staged::holds(std::path::Path::new(
            "./data/2016.json"
        )));
        crate::staged::set_root(None);
    }

    #[test]
    fn the_autosave_timer_asks_the_shell_once_its_interval_passed() {
        let mut editor = Editor::new();
        editor.path = Some(PathBuf::from("C:\\mods\\demo\\demo.sfedit"));
        editor.dirty = true;
        editor.autosave_at = std::time::Instant::now() - std::time::Duration::from_secs(60 * 60);
        let _ = frame(&mut editor);
        assert!(
            editor.take_actions().contains(&Action::Autosave),
            "a dirty project past the interval asks for a snapshot"
        );
        // The policy's switch turns it off.
        editor.settings.autosave.enabled = false;
        editor.autosave_at = std::time::Instant::now() - std::time::Duration::from_secs(60 * 60);
        let _ = frame(&mut editor);
        assert!(!editor.take_actions().contains(&Action::Autosave));
    }

    #[test]
    fn the_session_and_settings_survive_a_write_and_a_read() {
        let dir = std::env::temp_dir().join(format!("openforce-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("editor-settings.json");
        let mut editor = Editor::with_settings(EditorSettings::default(), Some(file.clone()));
        editor.settings.ui_scale = 1.25;
        editor.settings.language = 2;
        editor.path = Some(dir.join("demo.sfedit"));
        editor.settings_dirty = true;
        editor.persist_settings();
        assert!(file.is_file(), "the settings file is written");
        let back = EditorSettings::load_from(&file);
        assert_eq!(back.ui_scale, 1.25);
        assert_eq!(back.language, 2);
        assert_eq!(back.session.project, Some(dir.join("demo.sfedit")));
        assert_eq!(back.session.tab.as_deref(), Some("map"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_language_pickers_write_the_one_setting() {
        // B8: the Settings tab, the raw tables, the campaign and the cutscene pickers are one
        // setting; a choice in any of them is the one the status line and the other views read.
        let dir = std::env::temp_dir().join(format!("openforce-language-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("editor-settings.json");
        let mut editor = Editor::with_settings(EditorSettings::default(), Some(file.clone()));
        editor.data.dbedit.doc = Some(crate::dbedit::model::testutil::spells_doc());

        // The campaign picker: its own state now, the one setting this frame, on disk.
        editor.campaign.choose_language(2);
        editor.sync_language();
        assert_eq!(editor.settings.language, 2);
        assert_eq!(editor.campaign.language(), 2);
        assert_eq!(
            editor.cinematic.language(),
            2,
            "the cutscene editor reads the same setting"
        );
        assert_eq!(
            editor
                .data
                .dbedit
                .doc
                .as_ref()
                .map(crate::dbedit::model::TableDoc::language),
            Some(2),
            "the table document reads it too"
        );
        let back = EditorSettings::load_from(&file);
        assert_eq!(back.language, 2, "the choice is in the settings file");

        // The cutscene picker writes the same setting.
        editor.cinematic.choose_language(4);
        editor.sync_language();
        assert_eq!(editor.settings.language, 4);
        assert_eq!(editor.campaign.language(), 4);

        // The raw tables' picker edits the document; the next frame makes it the one setting.
        editor
            .data
            .dbedit
            .doc
            .as_mut()
            .expect("document")
            .set_language(0);
        editor.sync_language();
        assert_eq!(editor.settings.language, 0);
        assert_eq!(editor.campaign.language(), 0);
        assert_eq!(editor.cinematic.language(), 0);

        // A change in the Settings tab reaches both views without a tab entry.
        editor.settings.language = 3;
        editor.apply_language();
        assert_eq!(editor.campaign.language(), 3);
        assert_eq!(editor.cinematic.language(), 3);

        // Entering a tab opens it on the one setting (the pickers read it, not a view default).
        editor.settings.language = 4;
        editor.select_tab(Tab::Cinematics);
        editor.prepare_tab();
        assert_eq!(editor.cinematic.language(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_faction_and_spell_rail_items_open_their_views() {
        // Factions (UX-11) and Spells (UX-16) are editors of their own with a rail item each.
        let mut editor = Editor::new();
        editor.open_section(Section::Factions);
        assert_eq!(editor.tab, Tab::Factions);
        assert_eq!(editor.section(), Some(Section::Factions));
        editor.open_section(Section::Spells);
        assert_eq!(editor.tab, Tab::Spells);
        assert_eq!(editor.section(), Some(Section::Spells));
        // A plain Game data item shows the tab itself.
        editor.open_section(Section::GameData);
        assert_eq!(editor.section(), Some(Section::GameData));
        // A script name (`section:Factions`) takes the same route and marks the same rail item.
        editor.open_route(Route::tab(Tab::Factions));
        assert_eq!(editor.tab, Tab::Factions);
        assert_eq!(editor.section(), Some(Section::Factions));
    }

    #[test]
    fn the_palette_reaches_the_faction_commands() {
        let mut editor = Editor::new();
        if editor.install_dir().is_none() {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        }
        // New faction… shows the editor and opens its wizard.
        editor.run_command(crate::ui::commands::by_id("faction.new").unwrap());
        assert_eq!(editor.tab, Tab::Factions);
        assert!(editor.faction.dialog_open());
        // Duplicate does the same with the shown race prefilled; the document's read applies
        // first (EDAUD-46), and the held command runs when it is there.
        let mut editor = Editor::new();
        editor.run_command(crate::ui::commands::by_id("faction.duplicate").unwrap());
        assert_eq!(editor.tab, Tab::Factions);
        frames_until(&mut editor, |e| e.pending_faction.is_none());
        assert!(editor.faction.dialog_open());
        // Validate runs the same checklist the header button does and reports its counts.
        let mut editor = Editor::new();
        editor.run_command(crate::ui::commands::by_id("faction.validate").unwrap());
        assert_eq!(editor.tab, Tab::Factions);
        frames_until(&mut editor, |e| e.pending_faction.is_none());
        assert!(editor.data.dbedit.doc.is_some(), "the tables arrived");
        assert!(
            editor.faction.notice.is_some(),
            "Validate reports its counts"
        );
        // With the tables there it still shows the editor it reports in.
        editor.select_tab(Tab::Map);
        editor.run_command(crate::ui::commands::by_id("faction.validate").unwrap());
        assert_eq!(editor.tab, Tab::Factions);
        // A command whose read is cancelled is dropped with a message, not kept for later.
        let mut editor = Editor::new();
        editor.run_command(crate::ui::commands::by_id("faction.duplicate").unwrap());
        editor.cancel_job("database");
        editor.prepare_tab();
        assert_eq!(editor.pending_faction, None);
        assert!(!editor.faction.dialog_open());
        assert!(matches!(editor.notice, Some(Notice::Error(_))));
    }

    /// Run the frame's own step until `done`: what the window does while a load reads.
    fn frames_until(editor: &mut Editor, done: impl Fn(&Editor) -> bool) {
        let start = std::time::Instant::now();
        while !done(editor) {
            assert!(start.elapsed().as_secs() < 600, "the load never arrived");
            std::thread::sleep(std::time::Duration::from_millis(20));
            editor.prepare_tab();
        }
    }

    /// A project that opens on a quest or a spell waits for that tab's read frame by frame, and
    /// a cancelled read answers instead of waiting.
    #[test]
    fn a_saved_selection_waits_for_its_read() {
        let mut editor = Editor::new();
        if editor.install_dir().is_none() {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        }
        editor.pending_selection = Some("spell:1".to_string());
        editor.prepare_tab();
        assert_eq!(editor.tab, Tab::Spells);
        assert!(editor.pending_selection.is_some(), "the read still runs");
        frames_until(&mut editor, |e| e.pending_selection.is_none());
        assert_eq!(editor.selection_key(), "spell:1");
        editor.pending_selection = Some("quest:1:1".to_string());
        editor.prepare_tab();
        assert_eq!(editor.tab, Tab::Campaign);
        assert!(editor.campaign.load_job().is_some(), "read on its thread");
        editor.cancel_job("campaign");
        editor.prepare_tab();
        assert_eq!(editor.pending_selection, None);
        assert!(matches!(editor.notice, Some(Notice::Info(_))));
    }

    /// A palette Go to cutscene waits for the scripts' read frame by frame (EDLOAD-CUT): the
    /// read never blocks the UI thread, and the open lands when the scripts arrive.
    #[test]
    fn a_go_to_cutscene_waits_for_its_read() {
        let mut editor = Editor::new();
        if editor.install_dir().is_none() {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        }
        let name = "n0_CutsceneTheBeginning.lua".to_string();
        editor.go_to(Target::Cutscene {
            platform: 63,
            name: name.clone(),
        });
        assert_eq!(editor.tab, Tab::Cinematics);
        assert_eq!(
            editor
                .pending_cutscene
                .as_ref()
                .map(|(p, n)| (*p, n.as_str())),
            Some((63, name.as_str())),
            "the open waits for the scripts' read"
        );
        frames_until(&mut editor, |e| e.pending_cutscene.is_none());
        assert!(editor.cinematic.scene().is_some(), "the cutscene opened");
        // A second Go to when the scripts are there opens at once: no wait is held.
        editor.go_to(Target::Cutscene { platform: 63, name });
        assert!(editor.pending_cutscene.is_none(), "the scripts were read");
        assert!(editor.cinematic.scene().is_some());
    }

    /// A project folder named while the database still reads is adopted when the read lands
    /// (the record only counts once the folder was really read in): the Factions tab's autoload
    /// runs off the UI thread, and the frames step with prepare_tab, not follow_load_blocking.
    #[test]
    fn a_mod_folder_named_while_the_read_runs_is_adopted_when_it_lands() {
        let mut editor = Editor::new();
        if editor.install_dir().is_none() {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        }
        editor.select_tab(Tab::Factions);
        editor.prepare_tab();
        assert!(editor.data.load_job().is_some(), "the read runs");
        // The project's folder is named while the read still runs (the shell's set on entry):
        // its saved table change must reach the document that arrives afterwards.
        let dir = std::env::temp_dir().join(format!("sf-editor176-adopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(
            dir.join("data").join("2002.json"),
            br#"{ "rows": [ { "key": 1, "fields": { "ManaUsage": 42 } } ] }"#,
        )
        .unwrap();
        editor.data.set_mod_dir(&dir);
        frames_until(&mut editor, |e| e.data.dbedit.doc.is_some());
        let value = editor
            .data
            .dbedit
            .doc
            .as_ref()
            .and_then(|doc| doc.value_of(2002, 1, "ManaUsage"))
            .expect("the table's row");
        assert_eq!(
            value.as_f64(),
            Some(42.0),
            "the folder's saved change reached the document: {value}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The same race on the Spells tab: the spell view's document comes from the shared read,
    /// and the folder named while it ran is adopted when the document lands.
    #[test]
    fn a_spell_folder_named_while_the_read_runs_is_adopted_when_it_lands() {
        let mut editor = Editor::new();
        if editor.install_dir().is_none() {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        }
        editor.select_tab(Tab::Spells);
        editor.prepare_tab();
        assert!(editor.data.load_job().is_some(), "the read runs");
        let dir = std::env::temp_dir().join(format!("sf-editor176-spells-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(
            dir.join("data").join("2002.json"),
            br#"{ "rows": [ { "key": 1, "fields": { "ManaUsage": 42 } } ] }"#,
        )
        .unwrap();
        editor.data.set_mod_dir(&dir);
        frames_until(&mut editor, |e| e.data.spells().doc().is_some());
        let value = editor
            .data
            .spells()
            .doc()
            .and_then(|doc| doc.value_of(2002, 1, "ManaUsage"))
            .expect("the spell row");
        assert_eq!(
            value.as_f64(),
            Some(42.0),
            "the folder's saved change reached the spell document: {value}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An effect library that cannot be read answers Show in Effects once; it is not read again
    /// every frame.
    #[test]
    fn a_failed_effect_read_answers_once() {
        let mut editor = Editor::new();
        if editor.install_dir().is_none() {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        }
        editor.select_tab(Tab::Particles);
        editor.prepare_tab();
        editor.pending_effect = Some("FireBurst".to_string());
        editor
            .particles
            .load(std::path::Path::new("no-such-game-folder"));
        frames_until(&mut editor, |e| e.pending_effect.is_none());
        assert!(matches!(editor.notice, Some(Notice::Error(_))));
        assert!(!editor.particles.is_reading());
    }

    #[test]
    fn go_to_anything_reaches_a_campaign_quest() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        };
        let mut editor = Editor::new();
        editor.campaign.load(std::path::Path::new(&install));
        editor.campaign.follow_load_blocking();
        if !editor.campaign.is_loaded() {
            println!("skip: the campaign data does not load");
            return;
        }
        editor.campaign.select_map(1);
        let Some((name, platform, id)) = editor
            .campaign
            .quest_corpus()
            .into_iter()
            .find(|(_, platform, _)| *platform == 1)
        else {
            println!("skip: Liannon's book names no quest");
            return;
        };
        editor.ensure_corpus();
        let shown = palette::rows(
            palette::Mode::GoTo,
            &name,
            &editor.corpus,
            &editor.shortcuts,
        );
        let target = shown
            .iter()
            .find(|row| {
                matches!(
                    row.target,
                    Target::Quest {
                        platform: p,
                        id: i
                    } if p == platform && i == id
                )
            })
            .map(|row| row.target.clone());
        assert_eq!(
            target,
            Some(Target::Quest { platform, id }),
            "a quest is a Go to anything row: {:?}",
            shown
                .iter()
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>()
        );
        editor.go_to(Target::Quest { platform, id });
        assert_eq!(editor.tab, Tab::Campaign);
        assert_eq!(editor.section(), Some(Section::Campaign));
        assert_eq!(editor.campaign.quest_ui.selected, Some(id), "{name}");
    }

    /// EDAUD-21: the new Go to anything targets land in their editors. The text row opens in
    /// Game data and the spell line in the Spells editor; both need the install's tables, so the
    /// test skips without a game folder.
    #[test]
    fn go_to_anything_reaches_a_text_row_and_a_spell_line() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        };
        let mut editor = Editor::new();
        editor.show_game_data();
        // The read runs off the UI thread (EDAUD-46); the wait-for-it path applies the tables.
        editor.data.follow_load_blocking();
        if editor.data.dbedit.doc.is_none() {
            println!("skip: the game data does not load from {install}");
            return;
        }
        let (texts, lines) = editor.text_and_line_corpus();
        let Some((text, words)) = texts.first() else {
            println!("skip: the text table is empty");
            return;
        };
        editor.go_to(Target::Text(*text));
        assert_eq!(editor.tab, Tab::Data);
        assert_eq!(
            editor.pending_data_row, None,
            "text {text} ({words}) opened its row"
        );
        let Some((line, name)) = lines.first() else {
            println!("skip: the spell-line table is empty");
            return;
        };
        editor.go_to(Target::SpellLine(*line));
        assert_eq!(editor.tab, Tab::Spells);
        assert_eq!(
            editor.data.spells_mut().selected_line(),
            Some(*line),
            "spell line {line} ({name})"
        );
    }

    #[test]
    fn the_output_tab_keeps_the_editors_messages() {
        let mut editor = Editor::new();
        editor.failed("save: no folder");
        frame(&mut editor);
        assert!(
            editor
                .log
                .iter()
                .any(|line| line.error && line.text.contains("no folder")),
            "an error reaches the Output tab"
        );
        // The same notice is not written twice by a second frame.
        let written = editor.log.len();
        frame(&mut editor);
        assert_eq!(editor.log.len(), written);
        editor.notice = Some(Notice::Info("Project saved".to_string()));
        frame(&mut editor);
        assert_eq!(editor.log.len(), written + 1);
    }

    #[test]
    fn a_finished_check_fills_the_problems_service() {
        let mut editor = Editor::new();
        let mut report = crate::package::validate::Report::default();
        report.push(
            crate::package::validate::Severity::Error,
            "sfmod.json",
            "the mod folder has no sfmod.json (saving the project writes one)",
        );
        editor.set_check(report, std::path::Path::new("mods/demo"));
        assert_eq!(editor.problem_counts().errors, 1);
        assert_eq!(editor.dock.tab, crate::ui::dock::DockTab::Problems);
        assert_eq!(editor.notice.as_ref().map(Notice::is_error), Some(true));
        // The missing-manifest row carries the save that writes it.
        let row = editor
            .problems
            .row_of(crate::ui::problems::Source::Package, 0)
            .expect("the package row");
        assert_eq!(row.fix, Some(crate::ui::problems::Fix::SyncManifest));
        let output = frame(&mut editor);
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn the_status_lines_check_counts_follow_the_problems_list() {
        use crate::ui::problems::{Problem, Severity, Source};
        let mut editor = Editor::new();
        let mut report = crate::package::validate::Report::default();
        report.push(
            crate::package::validate::Severity::Warning,
            "script/p1/n0.lua",
            "is not UTF-8; it was not syntax-checked",
        );
        editor.set_check(report, std::path::Path::new("mods/demo"));
        let status = |editor: &Editor| editor.notice.as_ref().map(|n| n.text().to_string());
        assert_eq!(
            status(&editor).as_deref(),
            Some("check: 0 errors, 1 warning, 0 notes")
        );
        // A live source adds an error after the check ran: the line follows the list.
        editor.problems.set(
            Source::Faction,
            vec![Problem::new(
                Severity::Error,
                Source::Faction,
                "here",
                "what",
            )],
        );
        editor.follow_check_notice();
        assert_eq!(
            status(&editor).as_deref(),
            Some("check: 1 error, 1 warning, 0 notes")
        );
        assert_eq!(editor.notice.as_ref().map(Notice::is_error), Some(true));
        // Another message is left alone, also when the list changes again.
        editor.notice = Some(Notice::Info("Project saved".to_string()));
        editor.follow_check_notice();
        editor.problems.clear(Source::Faction);
        editor.follow_check_notice();
        assert_eq!(status(&editor).as_deref(), Some("Project saved"));
    }

    #[test]
    fn a_go_opens_the_editor_the_row_names() {
        let mut editor = Editor::new();
        // A table row: the Game data tab (no document is loaded in a test, so the row cannot be
        // shown, but the tab is the one the row names).
        editor.go_to_problem(&Jump::Row {
            chunk: crate::faction::model::RACES,
            key: 1,
        });
        assert_eq!(editor.tab, Tab::Factions);
        // A row of a table the catalogue does not list: All tables, the one view that has it.
        editor.go_to_problem(&Jump::Row {
            chunk: 2016,
            key: 1,
        });
        assert_eq!(editor.tab, Tab::Data);
        assert_eq!(editor.data_tab.family, data_tab::Family::AllTables);
        // A script line: the Scripts tab, which says why it could not open the file.
        editor.go_to_problem(&Jump::Line {
            path: std::path::PathBuf::from("missing/script.lua"),
            line: 3,
        });
        assert_eq!(editor.tab, Tab::Scripts);
        // A map file: the shell is asked to open it (it owns the file system).
        editor.go_to_problem(&Jump::MapFile(std::path::PathBuf::from(
            "mods/demo/maps/a.map",
        )));
        assert!(editor
            .take_actions()
            .contains(&Action::OpenMapPath(std::path::PathBuf::from(
                "mods/demo/maps/a.map"
            ))));
        // A cell with no map open says so instead of moving a camera that is not there.
        editor.go_to_problem(&Jump::Cell { x: 4, y: 5 });
        assert!(editor
            .notice
            .as_ref()
            .is_some_and(|notice| notice.text().contains("open the map")));
        // EDAUD-33: Effects and Assets rows have their own Go targets.
        editor.go_to_problem(&Jump::Effect { name: None });
        assert_eq!(editor.tab, Tab::Particles);
        editor.go_to_problem(&Jump::Asset {
            name: None,
            import: true,
        });
        assert_eq!(editor.tab, Tab::Assets);
        assert_eq!(editor.assets.page, crate::assets::Page::Import);
        editor.go_to_problem(&Jump::Asset {
            name: Some("texture/a.dds".to_string()),
            import: false,
        });
        assert_eq!(editor.assets.page, crate::assets::Page::Browse);
    }

    /// EDAUD-33: a broken effect and an import missing its licence reach the one Problems list
    /// with their source and Go target, and each counts on its rail item.
    #[test]
    fn effect_and_asset_problems_reach_the_one_list() {
        let dir = std::env::temp_dir().join(format!(
            "openforce-editor-effect-asset-problems-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp folder");
        let source = dir.join("unknown.bin");
        std::fs::write(&source, b"not an asset").expect("the temp file");

        let mut editor = Editor::new();
        editor.path = Some(dir.join("demo.sfedit"));
        // A broken effect: a name the writer refuses.
        editor.particles.new_named("Bad Name");
        // A queued file still missing its licence.
        editor.import.add_file(&source).expect("queued");
        editor.refresh_problems(std::time::Instant::now());

        let effects = editor.problems.rows_of(Source::Effect);
        assert_eq!(effects.len(), 1, "{effects:?}");
        assert_eq!(effects[0].severity, crate::ui::problems::Severity::Error);
        assert_eq!(effects[0].jump, Some(Jump::Effect { name: None }));
        let assets = editor.problems.rows_of(Source::Asset);
        assert!(
            assets
                .iter()
                .any(|row| row.severity == crate::ui::problems::Severity::Warning
                    && row.message.contains("licence")),
            "{assets:?}"
        );
        assert!(editor.problem_counts().errors >= 1);
        assert!(editor.problem_counts().warnings >= 1);
        let badges = chrome::RailBadge::of(&editor.problems);
        assert!(badges.iter().any(|badge| badge.section == Section::Effects));
        assert!(badges.iter().any(|badge| badge.section == Section::Assets));
        let effect_jump = effects[0].jump.clone().expect("the effect jump");
        let asset_jump = assets[0].jump.clone().expect("the asset jump");
        // Go opens the editor each row names.
        editor.go_to_problem(&effect_jump);
        assert_eq!(editor.tab, Tab::Particles);
        editor.go_to_problem(&asset_jump);
        assert_eq!(editor.tab, Tab::Assets);
        assert_eq!(editor.assets.page, crate::assets::Page::Import);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDAUD-29: the section-scoped commands reach the tab on show's own fields and actions, and
    /// say why on a tab without that action.
    #[test]
    fn the_section_commands_answer_on_the_tab_on_show() {
        let mut editor = Editor::new();
        // Settings: Find focuses the settings search.
        editor.select_tab(Tab::Settings);
        assert!(editor
            .command_why(commands::by_id("edit.find").expect("find"))
            .is_none());
        editor.run_command(commands::by_id("edit.find").expect("find"));
        assert!(editor.settings_state.focus_search);
        // A tab without a search field says why.
        editor.select_tab(Tab::ModSettings);
        let find = commands::by_id("edit.find").expect("find");
        assert!(editor.command_why(find).is_some());
        editor.run_command(find);
        assert!(editor
            .notice
            .as_ref()
            .is_some_and(|notice| notice.text().contains("no search field")));
        // The Map tab's placement handler owns Del and Ctrl+D: the registry does not take them.
        editor.select_tab(Tab::Map);
        assert!(!editor.keyboard_accepts(commands::by_id("edit.delete").expect("delete")));
        // Data: Rename needs a named row; Duplicate a selected one.
        editor.select_tab(Tab::Data);
        assert!(editor
            .command_why(commands::by_id("edit.rename").expect("rename"))
            .is_some());
        // Effects: Rename focuses the effect name once one is open.
        editor.select_tab(Tab::Particles);
        assert!(editor
            .command_why(commands::by_id("edit.rename").expect("rename"))
            .is_some());
        editor.particles.new_named("Named");
        assert!(editor
            .command_why(commands::by_id("edit.rename").expect("rename"))
            .is_none());
        editor.run_command(commands::by_id("edit.rename").expect("rename"));
        // Assets: Find turns to the browser on any page and focuses its search.
        editor.select_tab(Tab::Assets);
        editor.assets.open_page(crate::assets::Page::Import);
        editor.run_command(commands::by_id("edit.find").expect("find"));
        assert_eq!(editor.assets.page, crate::assets::Page::Browse);
    }

    #[test]
    fn a_fix_asks_the_shell_to_write_the_manifest() {
        let mut editor = Editor::new();
        editor.apply_fix(crate::ui::problems::Fix::SyncManifest);
        assert_eq!(
            editor.take_actions(),
            vec![Action::ApplyFix(crate::ui::problems::Fix::SyncManifest)]
        );
    }

    #[test]
    fn the_dock_can_be_pinned_open_for_a_capture() {
        let mut editor = Editor::new();
        editor.show_dock_height(Some(280.0));
        assert_eq!(editor.dock.height, Some(280.0));
        let output = frame(&mut editor);
        assert!(!output.shapes.is_empty());
        editor.show_dock_height(None);
        assert_eq!(editor.dock.height, None);
    }

    #[test]
    fn a_palette_step_opens_filters_and_picks_a_command() {
        // Ctrl+K: the command mode, a query that narrows to one row, and its pick.
        let mut editor = Editor::new();
        editor
            .palette_step(palette::Mode::Commands, "open")
            .expect("the palette opens");
        assert!(editor.palette.open);
        assert_eq!(editor.palette.mode, palette::Mode::Commands);
        editor
            .palette_step(palette::Mode::Commands, "type=Go to Scripts")
            .expect("the query is typed");
        let shown = palette::rows(
            editor.palette.mode,
            &editor.palette.query,
            &editor.corpus,
            &editor.shortcuts,
        );
        assert_eq!(
            shown.first().map(|row| row.label.as_str()),
            Some("Go to Scripts")
        );
        editor.palette_pick(0).expect("the first row is picked");
        assert_eq!(editor.tab, Tab::Scripts);
        assert!(!editor.palette.open, "a pick closes the palette");
        assert_eq!(editor.section(), Some(Section::Scripts));
    }

    #[test]
    fn the_palette_step_lists_its_own_vocabulary() {
        let mut editor = Editor::new();
        assert!(editor
            .palette_step(palette::Mode::Commands, "nonsense")
            .is_err());
        assert!(editor
            .palette_step(palette::Mode::Commands, "pick=x")
            .is_err());
        // A pick past the shown rows reports how many there are instead of panicking.
        editor
            .palette_step(palette::Mode::Commands, "type=no such command")
            .expect("the query is typed");
        let err = editor.palette_pick(99).expect_err("there is no 100th row");
        assert!(
            err.contains("row") && !err.contains("row(s)"),
            "the error names the count, pluralised: {err}"
        );
    }

    #[test]
    fn a_command_runs_what_its_button_runs_and_says_why_when_it_cannot() {
        let mut editor = Editor::new();
        let save = commands::by_id("project.save").expect("Save is registered");
        editor.run_command(save);
        assert!(editor.take_actions().contains(&Action::SaveProject));
        // Check mod needs a saved project: the command says so instead of doing nothing.
        let check = commands::by_id("project.check").expect("Check mod is registered");
        editor.run_command(check);
        assert!(
            editor
                .notice
                .as_ref()
                .is_some_and(|notice| notice.text().contains("Save the project first")),
            "the reason comes from the title bar's own sentence"
        );
        assert!(!editor.take_actions().contains(&Action::CheckMod));
        // Navigation is the rail's route, and F1 toggles the overlay it names.
        let shortcuts = commands::by_id("help.shortcuts").expect("the overlay is registered");
        editor.run_command(shortcuts);
        assert!(editor.overlay.open);
        editor.run_command(shortcuts);
        assert!(!editor.overlay.open);
        let maps = commands::by_id("go.maps").expect("Maps is registered");
        editor.run_command(maps);
        assert_eq!(editor.tab, Tab::Map);
    }

    #[test]
    fn go_to_opens_a_table_a_row_and_a_section() {
        let mut editor = Editor::new();
        editor.go_to(Target::Table(Kind::Units));
        assert_eq!(editor.tab, Tab::Data);
        assert_eq!(editor.data.selection(), (Kind::Units, None));
        // A section carries its pick into the rail and the centre.
        editor.go_to(Target::Section(Section::Effects));
        assert_eq!(editor.tab, Tab::Particles);
        assert_eq!(editor.section(), Some(Section::Effects));
        // A row pick opens the row when a database is loaded; without one it says why, in the
        // status line. Both are the same entry point, so the test accepts each machine's state.
        editor.go_to(Target::Row {
            kind: Kind::Units,
            key: 117,
        });
        let notice = editor
            .notice
            .as_ref()
            .map(|notice| notice.text().to_lowercase())
            .unwrap_or_default();
        if editor.data.dbedit.doc.is_some() {
            assert_eq!(editor.data.selection(), (Kind::Units, Some(117)));
            assert!(notice.contains("unit 117"), "{notice}");
        } else {
            assert!(
                notice.contains("go to"),
                "a row pick reports what happened: {notice}"
            );
        }
    }

    #[test]
    fn a_rebound_key_is_kept_and_a_cleared_one_stays_cleared() {
        let mut editor = Editor::new();
        editor
            .keys_step("rebind=project.save,F6")
            .expect("F6 is free");
        assert_eq!(
            editor.shortcuts.chord_text("project.save").as_deref(),
            Some("F6")
        );
        // Rebinding Play's F5 away leaves Play without a key rather than two bindings.
        editor
            .keys_step("rebind=project.check,F6")
            .expect("F6 becomes Check mod's");
        assert_eq!(editor.shortcuts.chord_text("project.save"), None);
        assert_eq!(
            editor.shortcuts.chord_text("project.check").as_deref(),
            Some("F6")
        );
        editor
            .keys_step("reset-all")
            .expect("the defaults come back");
        assert_eq!(
            editor.shortcuts.chord_text("project.save").as_deref(),
            Some("Ctrl+S")
        );
        assert_eq!(
            editor.shortcuts.chord_text("project.check").as_deref(),
            Some("F7"),
            "Check mod's default key is F7"
        );
        assert!(editor.keys_step("rebind=no.such.command,Ctrl+Q").is_err());
        assert!(
            editor.keys_step("rebind=project.save,S").is_err(),
            "a plain key would eat typing"
        );
        assert!(editor.keys_step("nonsense").is_err());
    }

    #[test]
    fn the_import_action_opens_the_assets_hub_on_its_import_page() {
        let mut editor = Editor::new();
        assert_eq!(editor.tab, Tab::Map);
        editor.open_import();
        assert_eq!(editor.tab, Tab::Assets);
        assert_eq!(editor.assets.page, crate::assets::Page::Import);
        assert_eq!(editor.section(), Some(Section::Assets));
        assert!(editor.take_actions().contains(&Action::ImportOpened));
        let output = frame(&mut editor);
        assert!(!output.shapes.is_empty(), "the import page draws");
    }

    /// The old `Import` flag (the shell sets it for `--section Import`) turns the next frame to
    /// the hub's Import page; the section is no longer a floating window.
    #[test]
    fn the_old_import_flag_reaches_the_import_page() {
        let mut editor = Editor::new();
        editor.import_open = true;
        let _ = frame(&mut editor);
        assert!(!editor.import_open, "the flag is spent");
        assert_eq!(editor.tab, Tab::Assets);
        assert_eq!(editor.assets.page, crate::assets::Page::Import);
    }

    /// A scripted `layout:open` still opens the layout tool, which moved to the Assets hub: the
    /// Project tab hands the run over instead of drawing a panel it no longer has.
    #[test]
    fn the_old_layout_step_opens_the_hub_on_its_layouts_page() {
        let mut editor = Editor::new();
        editor.uilayout.apply_step("open").expect("the step");
        editor.select_tab(Tab::ModSettings);
        let _ = frame(&mut editor);
        assert_eq!(editor.tab, Tab::Assets);
        assert_eq!(editor.assets.page, crate::assets::Page::Layouts);
        assert_eq!(editor.section(), Some(Section::Assets));
    }

    /// A second Undead example start while a build is already running is refused with a
    /// sentence, before any other check (GAMEDATA-UNDEAD item 4's review): the run does not
    /// queue a second build over the first.
    #[test]
    fn the_example_start_refuses_while_a_build_runs() {
        let mut editor = Editor::new();
        let dir = std::env::temp_dir().join(format!("undead184-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the build folder");
        editor.undead_job = Some(crate::background::Job::start(
            "Building the Undead example",
            {
                let built = dir.clone();
                move |_| Ok(built)
            },
        ));
        let why = editor
            .undead_example_start(&dir)
            .expect_err("a build is already running");
        assert!(why.contains("already being built"), "{why}");
        assert!(editor.undead_job.is_some(), "the running build is kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The ended build opens the project like any other open does: the follow-up acts
    /// `Action::OpenPath` on the project file the build wrote (the shell asks the save-first
    /// question over it, as every other open goes through).
    #[test]
    fn the_finished_build_opens_the_project_like_any_open() {
        let mut editor = Editor::new();
        let dir = std::env::temp_dir().join(format!("undead184-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the build folder");
        editor.undead_job = Some(crate::background::Job::start(
            "Building the Undead example",
            {
                let built = dir.clone();
                move |_| Ok(built)
            },
        ));
        for _ in 0..2000 {
            editor.follow_undead_example();
            if editor.undead_job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(editor.undead_job.is_none(), "the build job never ended");
        let actions = editor.take_actions();
        assert_eq!(
            actions.last(),
            Some(&Action::OpenPath(
                dir.join(crate::faction::undead_example::PROJECT_FILE)
            )),
            "the ended build opens the project it wrote: {actions:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
