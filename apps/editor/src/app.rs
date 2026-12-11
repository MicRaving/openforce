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

use std::path::PathBuf;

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
    /// The title bar's Play: save the map and launch the game on it.
    Play,
    /// The faction editor's "Try on a skirmish map": write the free-game copy and (when asked)
    /// start the game on it (the shell owns the file write and the process, EDT-04).
    TryFaction(crate::faction::try_map::TryRequest),
    /// The title bar's Check mod: check the saved project and fill the Problems dock.
    CheckMod,
    /// Carry out a Problems row's Fix (the shell owns every file write).
    ApplyFix(crate::ui::problems::Fix),
    /// The import panel is open (the shell may pre-point it at the project folder).
    ImportOpened,
    /// Close the open project and show the start page (refused while it has unsaved edits).
    CloseProject,
    /// The game folder the Settings window chose.
    SetGameFolder(PathBuf),
    /// Write an autosave snapshot now (the timer or the Settings button).
    Autosave,
    /// Restore this snapshot (a folder inside the mod's `.autosave`).
    RestoreSnapshot(PathBuf),
    /// The answer to the save-first question (`Editor::guard`): what was asked is remembered.
    Guard(GuardAnswer),
}

/// What a guarded action does once the unsaved work is settled (UX-07's save-first question).
#[derive(Clone, Debug, PartialEq, Eq)]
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
}

impl Guarded {
    /// The question's own words: what is about to happen.
    pub fn words(&self) -> &'static str {
        match self {
            Guarded::NewProject => "starting a new project",
            Guarded::OpenProject | Guarded::OpenPath(_) => "opening another project",
            Guarded::CloseProject => "closing this project",
            Guarded::Quit => "closing the editor",
        }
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guard {
    pub then: Guarded,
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
    /// Whether the two bars are open.
    pub bars: Bars,
    /// The bottom dock's tab (Problems, History, Output).
    pub dock: DockState,
    /// The project-wide History (UX-06): named steps from the editors that keep a hook, and the
    /// cursor naming which of them are applied.
    pub history: History,
    /// The Project hub's cached content census (UX-22).
    pub hub: crate::hub::HubState,
    /// The selected item a project's saved session asked for, applied once the tab's data is
    /// loaded (`crate::hub::Editor::apply_pending_selection`).
    pub(crate) pending_selection: Option<String>,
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
    /// The effect a spell cue's **Show in Effects** asked for: the shell copies it into the
    /// Effects editor when that tab is entered (UX-16).
    pending_effect: Option<String>,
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
    /// The dialog's state while its project is being written (so a failed write can reopen it).
    pending_project: Option<NewProjectState>,
    /// The Settings window's open flag, its expanded state and the snapshots it lists.
    pub settings_open: bool,
    pub settings_state: settings::WindowState,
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
        if path.extension().is_none() {
            path.set_extension(match self.mode {
                Dialog::OpenMap => "map",
                Dialog::Open | Dialog::Save | Dialog::Load => crate::project::EXTENSION,
            });
        }
        Some(path)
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
        // The settings file's remembered folder, then the game's own install search. A test must
        // not depend on the machine's settings file, so it reads only the environment override.
        let game_folder = settings
            .game_folder
            .clone()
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
            bars: Bars::default(),
            dock: DockState::default(),
            history: History::new(),
            hub: crate::hub::HubState::default(),
            pending_selection: None,
            project_session_dirty: false,
            doc_serial: None,
            cinematic_serial: 0,
            campaign_serial: 0,
            script_serial: 0,
            spells_serial: None,
            pending_effect: None,
            problems: Problems::new(),
            problems_feed: ProblemFeed::default(),
            log: Vec::new(),
            log_seen: None,
            check_notice: None,
            section: Some(Section::Maps),
            pending_focus: None,
            pending_data_row: None,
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
            pending_project: None,
            settings_open: false,
            settings_state: settings::WindowState::default(),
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
        self.faction.ai = crate::faction::ai::AiDoc::default();
        self.play_target = None;
        self.pending_effect = None;
        self.pending_selection = None;
        self.project_session_dirty = false;
        self.hub.invalidate();
        // The shortlist is the project's (EDITOR-ASSETS-8): a new project starts with none.
        self.assets.set_favourites(&[]);
        crate::staged::set_root(None);
        self.notice = Some(Notice::Info("New project".to_string()));
    }

    /// Show the start page (the chip menu, the Settings window, a scripted `start`).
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
        let dirty = self.dirty_items();
        let mut answer = None;
        egui::Window::new("Save your work first?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(format!(
                    "The editor has unsaved work before {}:",
                    guard.then.words()
                ));
                ui.label(
                    egui::RichText::new(dirty.join(", "))
                        .strong()
                        .color(style::EMBER_FORGE.warn),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(
                        "Save writes it all into the project's folder. Discard throws it away: \
                         the staged files and the edits in memory.",
                    )
                    .small()
                    .weak(),
                );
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
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(GuardAnswer::Cancel);
                }
            });
        if let Some(answer) = answer {
            if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
                eprintln!("editor: save-first answer: {answer:?}");
            }
            self.act(Action::Guard(answer));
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
        // The open project's AI section is read from its own folder (EDITOR-FACTION-14).
        self.faction.ai = crate::faction::ai::AiDoc::default();
        self.play_target = None;
        self.pending_effect = None;
        self.pending_selection = None;
        self.project_session_dirty = false;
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
        let folder = PathBuf::from(typed);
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

    /// Pre-fill the map dialog (a scripted run opens a named map).
    pub fn ask_open_map_at(&mut self, path: impl Into<String>) {
        self.dialog = Some(FileDialog {
            mode: Dialog::OpenMap,
            path: path.into(),
            title: "Open map",
        });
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
        let mut open = true;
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
        egui::Window::new(dialog.title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                if !mod_maps.is_empty() {
                    ui.label(
                        egui::RichText::new(format!("Your mod's maps ({})", mod_maps.len()))
                            .strong(),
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
                });
                let path = self.dialog.as_mut().map(|d| &mut d.path);
                let response = match path {
                    Some(path) => ui.add(
                        crate::ui::widgets::line_edit(path)
                            .desired_width(460.0)
                            .hint_text("path/to/project.sfedit"),
                    ),
                    None => return,
                };
                let entered =
                    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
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
        if !open || cancel {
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
            "{}  ·  mod {} v{}  ·  {}  ·  {} content file(s)",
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
            self.project.content.len()
        )
    }

    /// Draw one frame and collect what the user asked for.
    pub fn ui(&mut self, ctx: &egui::Context) {
        style::apply(ctx);
        self.apply_ui_scale(ctx);
        self.prepare_tab();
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
        self.settings_window(ctx);
        self.palette_window(ctx);
        self.overlay_window(ctx);
        self.guard_window(ctx);
        // The registry's keys go last: an editor's own handler (the script editor's Ctrl+S, the
        // map's Escape, a text field's undo) has already consumed what it owns, so a bound chord
        // only runs where nothing closer wanted it — and a rebound key still reaches its command.
        self.keyboard(ctx);
    }

    /// The keyboard: the registry's chords (UX-05). The palette owns the keys while it is up, and
    /// the overlay owns them while it waits for a new one, so neither fights the field it draws.
    fn keyboard(&mut self, ctx: &egui::Context) {
        if self.palette.open || self.overlay.listening.is_some() {
            return;
        }
        if let Some(command) = self.shortcuts.take_command(ctx) {
            self.run_command(command);
        }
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
    }

    /// A spell cue's **Show in Effects**: copy the effect into the Effects editor and show it
    /// there. The request is taken once, whichever of the two spell views (the rail item or the
    /// Game data chip) set it.
    fn follow_spell_effect(&mut self) {
        let Some(name) = self.data.spells_mut().take_effect_request() else {
            return;
        };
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

    /// The Settings window: the game and mod folder, interface scale, language, autosave and its
    /// snapshots, startup and the recent list.
    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            // The rail marks Settings only while its window is up; the tab's own item comes back.
            if self.section == Some(Section::Settings) {
                self.section = Section::of_tab(self.tab);
            }
            return;
        }
        let install = self.install_dir();
        let install_reads = install
            .as_deref()
            .is_some_and(crate::ui::first_run::is_game_folder);
        let project_dir = self.project_dir();
        let project_file = self.path.clone();
        let snapshots = std::mem::take(&mut self.snapshots);
        let note = self.snapshot_note.clone();
        let view = settings::WindowView {
            install: install.as_deref(),
            project_dir: project_dir.as_deref(),
            project_file: project_file.as_deref(),
            snapshots: &snapshots,
            note: note.as_deref(),
            install_reads,
            bindings: &self.shortcuts,
        };
        let mut open = self.settings_open;
        let mut state = std::mem::take(&mut self.settings_state);
        let response = settings::window(
            ctx,
            &mut open,
            &mut self.settings,
            self.settings_file.as_deref(),
            &mut state,
            &view,
        );
        self.snapshots = snapshots;
        self.settings_state = state;
        self.settings_open = open;
        if response.changed {
            self.settings_dirty = true;
            self.apply_language();
        }
        if let Some(action) = response.action {
            match action {
                settings::Action::ChooseGameFolder => {
                    let current = install
                        .as_deref()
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
        if !self.settings_open {
            // The rail marks Settings only while its window is up; the tab's own item comes back.
            if self.section == Some(Section::Settings) {
                self.section = Section::of_tab(self.tab);
            }
        }
    }

    /// The open script's syntax rows: the Scripts tab's own idle check is the feeder. An untitled,
    /// empty buffer is not a script yet, so it reports nothing (and counts as unchecked).
    fn refresh_script_problems(&mut self) {
        if self.script.buffer.path().is_none() && self.script.buffer.text().is_empty() {
            self.problems.clear(Source::Script);
            return;
        }
        let rows = crate::script::check::problems(
            &self.script.buffer.file_name(),
            self.script.buffer.path(),
            &self.script.problems,
        );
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
        }
    }

    /// Carry out a Problems row's **Fix**: the app names it, the shell does it (it owns the file
    /// writes and re-runs the check afterwards).
    pub fn apply_fix(&mut self, fix: crate::ui::problems::Fix) {
        self.act(Action::ApplyFix(fix));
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
                // A spell cue's Show in Effects waited for the library to load: copy it in now.
                if let Some(name) = self.pending_effect.take() {
                    if self.particles.has_unsaved() {
                        // The copy replaces the document; an unsaved effect would be lost.
                        self.notice = Some(Notice::Error(
                            "Save the effect in the Effects editor before showing another one"
                                .to_string(),
                        ));
                    } else {
                        if let Some(install) = &install {
                            // The copy needs the shipped library; entering the tab does not load
                            // it, the editor's first draw would.
                            self.particles.load(install);
                        }
                        self.particles.copy_effect(&name);
                    }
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
            Route::SettingsWindow => self.open_settings(),
            Route::Play => self.act(Action::Play),
        }
    }

    /// Open the Settings window (the rail's last item, the start page's Change).
    pub fn open_settings(&mut self) {
        self.settings_open = true;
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
            self.data.load(&install);
            self.apply_language();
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
            self.tab = tab;
            self.section = Section::of_tab(tab);
            self.start_open = false;
            self.record_session();
            // The project file keeps the tab and the item it was left on (UX-22).
            self.record_project_session();
            self.act(Action::Select(tab));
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
            BarAction::SaveAs => self.act(Action::SaveProjectAs),
            BarAction::StartPage => self.show_start_page(),
            BarAction::Settings => self.open_settings(),
            BarAction::CloseProject => self.act(Action::CloseProject),
            BarAction::MediaLibrary => self.media.open = true,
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
            Do::Save => self.request_save(),
            Do::SaveAs => self.act(Action::SaveProjectAs),
            Do::Play => self.act(Action::Play),
            Do::CheckMod => self.act(Action::CheckMod),
            Do::MediaLibrary => self.media.open = true,
            Do::ExportOriginal => self.original.open = true,
            Do::Quit => self.act(Action::Quit),
            Do::Undo => {
                self.undo();
            }
            Do::Redo => {
                self.redo();
            }
            Do::Dock(tab) => self.show_dock_tab(tab),
            Do::Section(section) => self.open_section(section),
            // The faction editor's commands (UX-11): the same code the rail and its buttons run.
            Do::FactionNew => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                self.faction.open_new_dialog(self.faction.race);
            }
            Do::FactionDuplicate => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let revision = self.data.dbedit.revision();
                if let Some(doc) = self.data.dbedit.doc.as_ref() {
                    self.faction.ensure_selection(doc, revision);
                }
                self.faction.open_duplicate_dialog();
            }
            Do::FactionValidate => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let revision = self.data.dbedit.revision();
                match self.data.dbedit.doc.as_ref() {
                    Some(doc) => {
                        self.faction.ensure_selection(doc, revision);
                        self.faction.validate(doc, revision);
                    }
                    None => {
                        self.notice =
                            Some(Notice::Info("Factions: no game data is loaded".to_string()))
                    }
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
            _ => None,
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
        self.corpus = palette::Corpus {
            maps,
            scripts,
            factions,
            quests,
            rows,
        };
        self.corpus_from = Some(key);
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
            return Err(format!("only {} row(s) are shown", shown.len()));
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
                    format!("{changed} key(s) saved to {}", path.display())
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
        if response.problems.check {
            self.act(Action::CheckMod);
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
            "check: {} error(s), {} warning(s), {} note(s)",
            counts.errors, counts.warnings, counts.infos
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
            Tab::ModSettings => Quick::off("There is nothing to undo in the settings"),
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
            Tab::ModSettings => self.off("there is nothing to undo in the settings"),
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
            Tab::ModSettings => self.off("there is nothing to redo in the settings"),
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
                                                "{} placed row(s)",
                                                self.placed.len()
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
                    action = start::page(ui, &view);
                });
            match action {
                Some(start::Action::NewProject) => self.open_new_project(Template::Blank),
                Some(start::Action::NewProjectWith(template)) => self.open_new_project(template),
                Some(start::Action::OpenProject) => self.act(Action::OpenProject),
                Some(start::Action::OpenMap) => self.act(Action::OpenMap),
                Some(start::Action::OpenRecent(path)) => self.act(Action::OpenPath(path)),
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
                    crate::spells::show(ui, self.data.spells_mut());
                }
                Tab::Particles => {
                    // e-particles' editor: the tree, the tracks and the live 3-D preview.
                    let _ = crate::particles::show(ui, &mut self.particles);
                }
                Tab::Campaign => {
                    // The saved-game book is a fold behind the toolbar's button (UX-18), or shown
                    // when a `savegame:PATH` step opened one.
                    if self.campaign.savegame_open || self.savequest.save().is_some() {
                        crate::savegame::show(ui, &mut self.savequest);
                        ui.separator();
                    }
                    crate::campaign::show(ui, &mut self.campaign);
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
                }
                Tab::Assets => self.draw_assets_tab(ui),
                Tab::ModSettings => self.project_hub(ui),
            });
        });
        // A picker in the tab just drawn may have chosen another language: the one setting takes
        // it, so the status line and the next tab entry read the same index (B8).
        self.sync_language();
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
                self.faction
                    .set_tab(crate::faction::view::Tab::LookAndNames);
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
                self.faction
                    .set_tab(crate::faction::view::Tab::LookAndNames);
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
                            "filled {written} missing translation(s) in {} text row(s) from \
                             English",
                            filled.len()
                        );
                        self.faction.look.show_filled(&filled);
                        self.faction.notice = Some((false, line.clone()));
                        self.notice = Some(Notice::Info(line));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            // The Look & names tab's colour and crest (its own state takes them next frame).
            "look" | "colour" | "crest" => {
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                self.faction
                    .set_tab(crate::faction::view::Tab::LookAndNames);
                self.faction.look.apply_step(text)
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
                self.faction
                    .set_tab(crate::faction::view::Tab::LookAndNames);
                let revision = self.data.dbedit.revision();
                let Some(faction) = self.selected_faction(revision) else {
                    return Err("faction:rename: no faction is loaded".to_string());
                };
                let (language, words) = value
                    .split_once(',')
                    .ok_or_else(|| "faction:rename needs LANG,WORDS".to_string())?;
                let language: u8 = language
                    .trim()
                    .parse()
                    .map_err(|_| "faction:rename needs a language number first".to_string())?;
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                let result =
                    crate::faction::look::rename_faction(&mut doc, &faction, language, words);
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
                let explicit = if id.trim().is_empty() {
                    None
                } else {
                    Some(
                        id.trim()
                            .parse::<u16>()
                            .map_err(|_| format!("faction:add: '{id}' is not an id"))?,
                    )
                };
                let source = match (kind.as_str(), explicit) {
                    ("unit", Some(id)) | ("building", Some(id)) => id,
                    ("unit", None) => self.pick_foreign_unit(faction.race)?,
                    ("building", None) => self.pick_foreign_building(faction.race)?,
                    (other, _) => {
                        return Err(format!("faction:add takes unit or building, not '{other}'"))
                    }
                };
                let mod_dir = self.project_dir();
                let Some(mut doc) = self.data.dbedit.take_doc() else {
                    return Err("no database is loaded".to_string());
                };
                match kind.as_str() {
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
        let mut dirty = false;
        egui::Grid::new("project-form")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("Mod name (id)").on_hover_text("The short name the game knows this mod by: letters, digits and dashes, no spaces");
                dirty |= ui.add(crate::ui::widgets::line_edit(&mut self.project.mod_id)).changed();
                ui.end_row();
                ui.label("Display name").on_hover_text("The name players see when they pick the mod");
                dirty |= ui
                    .add(crate::ui::widgets::line_edit(&mut self.project.display_name))
                    .changed();
                ui.end_row();
                ui.label("Version").on_hover_text("Your mod's version, for example 0.1.0");
                dirty |= ui.add(crate::ui::widgets::line_edit(&mut self.project.version)).changed();
                ui.end_row();
            });
        ui.add_space(8.0);
        ui.label(egui::RichText::new("Needs these mods (one id per line)").strong());
        let mut deps = self.project.dependencies.join("\n");
        if ui
            .add(egui::TextEdit::multiline(&mut deps).desired_rows(3))
            .changed()
        {
            self.project.dependencies = deps
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            dirty = true;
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
        let text = "Created D:/very/long/folder/x.map (3 staged file(s) written)";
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
        // Entering the tab takes it; without an install the copy reports its own reason.
        editor.prepare_tab();
        assert_eq!(editor.pending_effect, None);
        // With an install the copy really lands in the Effects editor.
        let mut editor = Editor::new();
        if editor.install_dir().is_some() {
            editor.select_tab(Tab::Particles);
            editor.data.spells_mut().request_named_effect("FireBurst");
            editor.follow_spell_effect();
            editor.prepare_tab();
            assert_eq!(editor.pending_effect, None);
            let name = editor.particles.document().map(|doc| doc.name.clone());
            assert!(
                name.as_deref()
                    .is_some_and(|name| name.contains("FireBurst")),
                "the effect is copied into the Effects editor: {name:?}"
            );
        }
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
            match route {
                Route::SettingsWindow => assert!(editor.settings_open, "Settings opens its window"),
                Route::ImportWindow => {
                    assert!(editor.import_open, "Assets opens the import window")
                }
                _ => {}
            }
        }
    }

    #[test]
    fn the_settings_item_marks_until_its_window_closes() {
        let mut editor = Editor::new();
        editor.open_section(Section::Settings);
        assert!(editor.settings_open);
        assert_eq!(editor.section(), Some(Section::Settings));
        editor.settings_open = false;
        frame(&mut editor);
        // The window's own close puts the tab's item back on the rail.
        assert_eq!(editor.section(), Section::of_tab(editor.tab));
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
        // B8: the Settings window, the raw tables, the campaign and the cutscene pickers are one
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

        // A change in the Settings window reaches both views without a tab entry.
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
        // Duplicate does the same with the shown race prefilled.
        let mut editor = Editor::new();
        editor.run_command(crate::ui::commands::by_id("faction.duplicate").unwrap());
        assert_eq!(editor.tab, Tab::Factions);
        assert!(editor.faction.dialog_open());
        // Validate runs the same checklist the header button does and reports its counts.
        let mut editor = Editor::new();
        editor.run_command(crate::ui::commands::by_id("faction.validate").unwrap());
        assert_eq!(editor.tab, Tab::Factions);
        if editor.data.dbedit.doc.is_some() {
            assert!(
                editor.faction.notice.is_some(),
                "Validate reports its counts"
            );
        }
    }

    #[test]
    fn go_to_anything_reaches_a_campaign_quest() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: no game folder (SPELLFORCE_INSTALL)");
            return;
        };
        let mut editor = Editor::new();
        editor.campaign.load(std::path::Path::new(&install));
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
            Some("check: 0 error(s), 1 warning(s), 0 note(s)")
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
            Some("check: 1 error(s), 1 warning(s), 0 note(s)")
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
        assert!(err.contains("row(s)"), "the error names the count: {err}");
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
        assert_eq!(editor.shortcuts.chord_text("project.check"), None);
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
}
