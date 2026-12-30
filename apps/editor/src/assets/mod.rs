// SPDX-License-Identifier: GPL-3.0-or-later
//! The Assets hub (UX-20): one section for everything the mod puts into the game's folders —
//! browse the project's and the install's pictures, sounds, models and videos as tiles with an
//! inspector, import new files by dragging them into the section, and the two UI tools (the
//! game's interface skins and its layouts) live here instead of under Project.
//!
//! # The rules this module keeps
//!
//! * **One section, five pages.** [`Page::Browse`] lists the assets, [`Page::Import`] takes new
//!   ones, [`Page::Skins`] and [`Page::Layouts`] are the two UI tools (their panels are
//!   `crate::uiskin` and `crate::uilayout`, moved, not rewritten), and [`Page::Packs`] browses
//!   and edits one `.ofpak` at a time (`super::pack`).
//! * **A licence and an author before anything is written.** No file enters the mod without them
//!   ([`crate::import`]'s rule). The hub asks once for a batch ([`LicenceGate`]) and remembers the
//!   answer **per asset**: a file whose import record already carries a licence is not asked
//!   again when it is re-imported.
//! * **Drag and drop, or the file field.** Files dropped anywhere on the section are queued on the
//!   Import page; the old path field stays for a pasted path and for a scripted run.
//! * **The media player is the media module's.** Sound and movie previews go through
//!   [`crate::media::MediaState`] (its library, its decoders, its device), never a second player.
//! * **Bounded.** The walk stops at [`MAX_WALK`] files per source and the grid shows at most
//!   [`MAX_TILES`] tiles of the filtered list, so an install with ten thousand textures cannot
//!   freeze a frame.

pub mod art;
pub mod browse;
pub mod pack;
pub mod usages;
pub mod view;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::import::manifest::{self, ImportManifest, ImportRecord};
use crate::import::view::ImportState;
use crate::import::{target_stem, Provenance};
use crate::ui::icons::Icon;

/// The most files one source's walk keeps (a packed install lists its sounds through
/// `crate::media`, not this walk).
pub const MAX_WALK: usize = 4000;

/// The most tiles the grid draws of the filtered list.
pub const MAX_TILES: usize = 240;

/// The most picture thumbnails one frame decodes (the rest show their kind's glyph until the
/// next frame).
pub const THUMBS_PER_FRAME: usize = 6;

/// How many sound and movie decodes may run ahead of the frame: two, so one slow movie does not
/// hold every waveform behind it.
pub const MAX_ART_JOBS: usize = 2;

/// How many "where is this used" scans run at a time: two, so a picture's mesh walk does not make
/// a sound's answer wait.
pub const MAX_USAGE_JOBS: usize = 2;

/// What a heavy tile shows once its decode is in.
pub enum TileArt<'a> {
    /// A sound's waveform strip and its length.
    Waveform(&'a art::Waveform),
    /// A movie's first picture.
    Movie(&'a egui::TextureHandle),
    /// A raw `.bik`'s container facts (edkit26).
    Bik(&'a art::BikFacts),
}

/// The hub's five pages, in the order the left pane lists them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Page {
    /// The tiles and the inspector.
    #[default]
    Browse,
    /// The inline import panel and its drop target.
    Import,
    /// The game's interface art, by screen (`crate::uiskin`).
    Skins,
    /// The HUD's buttons and what they do (`crate::uilayout`).
    Layouts,
    /// One `.ofpak` browsed and edited (`super::pack`).
    Packs,
}

impl Page {
    /// Every page, top to bottom.
    pub const ALL: [Page; 5] = [
        Page::Browse,
        Page::Import,
        Page::Skins,
        Page::Layouts,
        Page::Packs,
    ];

    /// The page's word in the left pane and its header.
    pub fn title(self) -> &'static str {
        match self {
            Page::Browse => "All assets",
            Page::Import => "Import",
            Page::Skins => "Interface skins",
            Page::Layouts => "Interface layouts",
            Page::Packs => "Packs (.ofpak)",
        }
    }

    /// A stable id for script steps, logs and widget ids.
    pub fn id(self) -> &'static str {
        match self {
            Page::Browse => "browse",
            Page::Import => "import",
            Page::Skins => "skins",
            Page::Layouts => "layouts",
            Page::Packs => "packs",
        }
    }

    /// The reverse of [`Page::id`]; the old words name their page too.
    pub fn from_id(word: &str) -> Option<Page> {
        let word = word.trim().to_ascii_lowercase();
        Page::ALL
            .into_iter()
            .find(|page| page.id() == word)
            .or(match word.as_str() {
                "assets" | "all assets" | "all" => Some(Page::Browse),
                "imports" | "new" => Some(Page::Import),
                "skins" | "ui skins" | "ui" => Some(Page::Skins),
                "layouts" | "ui layouts" | "hud" => Some(Page::Layouts),
                "pack" | "packs" | "ofpak" => Some(Page::Packs),
                _ => None,
            })
    }

    /// The page's icon.
    pub fn icon(self) -> Icon {
        match self {
            Page::Browse => Icon::Grid,
            Page::Import => Icon::Plus,
            Page::Skins => Icon::Layers,
            Page::Layouts => Icon::Grid,
            Page::Packs => Icon::Folder,
        }
    }

    /// One line on what the page does.
    pub fn summary(self) -> &'static str {
        match self {
            Page::Browse => {
                "Every picture, sound, model and video of this mod and of the game, with the \
                 licence and author of the ones this mod imported."
            }
            Page::Import => {
                "Drop pictures, sounds and models anywhere in this section; the editor guesses \
                 the kind and asks for the licence and author once."
            }
            Page::Skins => {
                "The game's own interface art by screen; a replacement goes into this mod under \
                 the shipped file's name."
            }
            Page::Layouts => "Where the HUD's and the menus' buttons sit, and what each one does.",
            Page::Packs => {
                "One .ofpak at a time: its entries with sizes, compression and hashes, a text \
                 preview, extraction, and removals and replacements saved to a new pack."
            }
        }
    }
}

/// The file kinds the browser lists as tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Pictures,
    Sounds,
    Models,
    Videos,
}

impl Category {
    /// Every kind, in the left pane's order.
    pub const ALL: [Category; 4] = [
        Category::Pictures,
        Category::Sounds,
        Category::Models,
        Category::Videos,
    ];

    /// The kind's word.
    pub fn title(self) -> &'static str {
        match self {
            Category::Pictures => "Pictures",
            Category::Sounds => "Sounds & speech",
            Category::Models => "Models",
            Category::Videos => "Videos",
        }
    }

    /// A stable id for script steps and tests.
    pub fn id(self) -> &'static str {
        match self {
            Category::Pictures => "pictures",
            Category::Sounds => "sounds",
            Category::Models => "models",
            Category::Videos => "videos",
        }
    }

    /// The reverse of [`Category::id`].
    pub fn from_id(word: &str) -> Option<Category> {
        let word = word.trim().to_ascii_lowercase();
        Category::ALL.into_iter().find(|kind| kind.id() == word)
    }

    /// The tile's and the filter's icon.
    pub fn icon(self) -> Icon {
        match self {
            Category::Pictures => Icon::Image,
            Category::Sounds => Icon::Music,
            Category::Models => Icon::Layers,
            Category::Videos => Icon::Camera,
        }
    }
}

/// What the shared media player starts for an asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Playable {
    /// A sound's listed virtual name (`sound/step_titan_01.wav`).
    Sound(String),
    /// A movie's stem (`intro`).
    Movie(String),
}

/// One asset the browser lists.
#[derive(Clone, Debug)]
pub struct Asset {
    /// The path inside its root, `/` separated (`texture/ui_mainmenu_bg_sf1.dds`).
    pub name: String,
    /// The file on disk; a packed entry keeps the archive's path, and only the media player can
    /// read it (the browser shows no thumbnail).
    pub file: PathBuf,
    pub category: Category,
    /// Whether this mod holds it (otherwise the install's).
    pub from_mod: bool,
    /// The line under the name: the form, the size, the length.
    pub detail: String,
    pub bytes: u64,
    /// What the media player starts for it, when it plays.
    pub playable: Option<Playable>,
    /// The import record's provenance, when this mod imported the file.
    pub licence: String,
    pub author: String,
    pub date: String,
}

impl Asset {
    /// The file name alone.
    pub fn title(&self) -> &str {
        self.name.rsplit('/').next().unwrap_or(&self.name)
    }

    /// `This mod` or `Game files`.
    pub fn source(&self) -> &'static str {
        if self.from_mod {
            "This mod"
        } else {
            "Game files"
        }
    }

    /// The provenance line, when an import record names one.
    pub fn provenance_line(&self) -> Option<String> {
        if self.licence.trim().is_empty() {
            return None;
        }
        let mut line = self.licence.trim().to_string();
        if !self.author.trim().is_empty() {
            line.push_str(" · ");
            line.push_str(self.author.trim());
        }
        if !self.date.trim().is_empty() {
            line.push_str(" · ");
            line.push_str(self.date.trim());
        }
        Some(line)
    }
}

/// The batch licence/author form and the acceptance switch (one answer for a batch of files).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LicenceGate {
    pub licence: String,
    pub author: String,
    pub attribution: String,
    /// The modder's confirmation that they may use the files. Nothing is written without it.
    pub accepted: bool,
}

impl LicenceGate {
    /// The gate as a [`Provenance`], or why it is not one.
    pub fn provenance(&self) -> Result<Provenance, String> {
        let provenance = Provenance {
            licence: self.licence.trim().to_string(),
            author: self.author.trim().to_string(),
            attribution: self.attribution.trim().to_string(),
        };
        provenance.check().map_err(|e| e.to_string())?;
        if !self.accepted {
            return Err("confirm that you may use these files".to_string());
        }
        Ok(provenance)
    }

    /// Whether the form has both required fields (the acceptance aside).
    pub fn filled(&self) -> bool {
        !self.licence.trim().is_empty() && !self.author.trim().is_empty()
    }
}

/// The **batch licence** form: one licence, author and credit line for several chosen files of
/// this mod (EDT-10). It is not the import gate: the gate asks before a file enters the mod, this
/// form corrects what an imported file already records (`imports.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchLicence {
    pub licence: String,
    pub author: String,
    pub attribution: String,
}

impl BatchLicence {
    /// The form as a [`Provenance`], or why it is not one.
    pub fn provenance(&self) -> Result<Provenance, String> {
        let provenance = Provenance {
            licence: self.licence.trim().to_string(),
            author: self.author.trim().to_string(),
            attribution: self.attribution.trim().to_string(),
        };
        provenance.check().map_err(|e| e.to_string())?;
        Ok(provenance)
    }

    /// Whether both required fields are there.
    pub fn filled(&self) -> bool {
        !self.licence.trim().is_empty() && !self.author.trim().is_empty()
    }
}

/// The Assets hub's Problems-dock rows (EDAUD-33): a file this mod holds without a licence or
/// author in `imports.json` (the hub's own promise is that nothing enters without them). An
/// adapter only - the licence rule stays in [`crate::import`] and the catalogue.
pub fn problems(state: &AssetsState) -> Vec<crate::ui::problems::Problem> {
    use crate::ui::problems::{Jump, Problem, Severity, Source};
    state
        .assets()
        .iter()
        .filter(|asset| asset.from_mod && asset.licence.trim().is_empty())
        .map(|asset| {
            Problem::new(
                Severity::Warning,
                Source::Asset,
                asset.name.clone(),
                "this mod's file has no licence or author recorded in imports.json",
            )
            .going_to(Jump::Asset {
                name: Some(asset.name.clone()),
                import: false,
            })
        })
        .collect()
}

/// The Assets hub's state.
pub struct AssetsState {
    pub page: Page,
    /// The kind filter; `None` is every kind.
    pub category: Option<Category>,
    /// The source filter: the mod alone, or the mod and the game (`This mod` / `Game files`).
    pub mod_only: bool,
    pub search: String,
    /// A Find command asked to focus the search field (EDAUD-29).
    focus_search: bool,
    /// The batch licence answer.
    pub gate: LicenceGate,
    /// The licence and author an asset already has, by its import target stem: the answer is
    /// given once per asset, not once per import.
    accepted: BTreeMap<String, Provenance>,
    assets: Vec<Asset>,
    /// The folders [`AssetsState::assets`] was read from.
    seen: Option<(Option<PathBuf>, Option<PathBuf>)>,
    /// The chosen asset's file.
    selected: Option<PathBuf>,
    /// Every chosen asset's file key (the multi-selection; `selected` is the primary).
    chosen: std::collections::BTreeSet<String>,
    /// The tile a Shift-click extends the range from.
    anchor: Option<String>,
    /// The shortlist, by asset name (the project's `favourites`, EDITOR-ASSETS-8).
    favourites: std::collections::BTreeSet<String>,
    /// Show the shortlist only.
    pub favourites_only: bool,
    /// Whether the shortlist changed since the shell last wrote it into the project.
    favourites_dirty: bool,
    /// The batch licence form (several chosen files at once).
    pub batch: BatchLicence,
    /// Decoded sound and movie tiles, by file key (EDITOR-ASSETS-9).
    art: BTreeMap<String, art::Art>,
    /// The tiles that did not decode: a second request would read the same broken file again.
    art_failed: std::collections::BTreeSet<String>,
    /// The tiles a decode was asked for, by file key.
    art_queued: std::collections::BTreeSet<String>,
    /// How many decodes the thread is still working on.
    art_in_flight: usize,
    /// The decode thread, started by the first sound or movie tile.
    decoder: Option<art::Decoder>,
    /// The "where is this used" answers, by asset name (EDITOR-ASSETS-10).
    usages: BTreeMap<String, usages::UsageSet>,
    /// The assets a scan was asked for, by name.
    usage_queued: std::collections::BTreeSet<String>,
    /// The scans still running: the asset each is for and its answer channel, at most
    /// [`MAX_USAGE_JOBS`].
    usage_jobs: Vec<(String, std::sync::mpsc::Receiver<usages::Answer>)>,
    /// The database hits of the asset on show, with the document revision they were read at.
    db_hits: Option<(String, u64, Vec<usages::Usage>)>,
    /// A usage's jump, for the shell to open (the Assets hub cannot change the tab itself).
    pub jump: Option<usages::Jump>,
    /// The decoded tile pictures, by file path.
    thumbs: BTreeMap<String, egui::TextureHandle>,
    /// The pictures that did not decode: a second attempt would read the same broken file again.
    no_picture: std::collections::BTreeSet<String>,
    /// The movie tiles' first frames as textures, by file key.
    movie_textures: BTreeMap<String, egui::TextureHandle>,
    /// The queue items' previews, by file path (the Import page draws them).
    queue_thumbs: BTreeMap<String, egui::TextureHandle>,
    /// How many pictures this frame may still decode.
    thumb_budget: usize,
    /// A line for the modder under the section's header (what the last action did).
    pub note: Option<String>,
    /// The asset the inspector asks to remove: the next click confirms, or keeps it.
    pub removing: Option<String>,
    /// A scripted `assets:play` asked for the chosen asset to start in the shared player; the
    /// view consumes it with the player in hand.
    pub play_request: bool,
    /// A screen the Skins page should open (a browse tile or a scripted step asked for it).
    pub skin_screen: Option<String>,
    /// The same for the Layouts page.
    pub layout_screen: Option<String>,
    /// Every sound and movie this section started, in order (the log and a scenario's evidence).
    pub started: Vec<String>,
    /// The Packs page's own state: the opened pack, the choice and the staged changes.
    pub pack: pack::PackPanel,
    /// The import records before each licence write, with the mod folder they were read from:
    /// the undo restores them (EDAUD-06).
    licence_undo: Vec<(std::path::PathBuf, Vec<ImportRecord>)>,
    /// The import records an undo took back (EDAUD-06).
    licence_redo: Vec<(std::path::PathBuf, Vec<ImportRecord>)>,
    /// Bumped when [`Self::ensure_catalogue`] drops the licence stacks for a real mod-folder
    /// change: the shell forgets the History's Assets steps with the same bump, so no step
    /// outlives its stack.
    folder_serial: u64,
    /// The project History's hook: one step per licence write (EDAUD-06).
    steps: crate::ui::history::Hook,
}

impl Default for AssetsState {
    fn default() -> Self {
        AssetsState::new()
    }
}

impl AssetsState {
    /// An empty hub on its Browse page.
    pub fn new() -> AssetsState {
        AssetsState {
            page: Page::Browse,
            category: None,
            mod_only: false,
            search: String::new(),
            focus_search: false,
            gate: LicenceGate::default(),
            accepted: BTreeMap::new(),
            assets: Vec::new(),
            seen: None,
            selected: None,
            chosen: std::collections::BTreeSet::new(),
            anchor: None,
            favourites: std::collections::BTreeSet::new(),
            favourites_only: false,
            favourites_dirty: false,
            batch: BatchLicence::default(),
            art: BTreeMap::new(),
            art_failed: std::collections::BTreeSet::new(),
            art_queued: std::collections::BTreeSet::new(),
            art_in_flight: 0,
            decoder: None,
            usages: BTreeMap::new(),
            usage_queued: std::collections::BTreeSet::new(),
            usage_jobs: Vec::new(),
            db_hits: None,
            jump: None,
            thumbs: BTreeMap::new(),
            no_picture: std::collections::BTreeSet::new(),
            movie_textures: BTreeMap::new(),
            queue_thumbs: BTreeMap::new(),
            thumb_budget: THUMBS_PER_FRAME,
            note: None,
            removing: None,
            play_request: false,
            skin_screen: None,
            layout_screen: None,
            started: Vec::new(),
            pack: pack::PackPanel::new(),
            licence_undo: Vec::new(),
            licence_redo: Vec::new(),
            folder_serial: 0,
            steps: crate::ui::history::Hook::new(),
        }
    }

    /// Show a page, keeping the filters and the choice.
    pub fn open_page(&mut self, page: Page) {
        self.page = page;
    }

    /// Whether the catalogue has been read at least once (the Problems feed waits for it).
    pub fn has_catalogue(&self) -> bool {
        self.seen.is_some()
    }

    /// EDAUD-29: the Find command shows the browser and focuses its search field.
    pub fn request_find(&mut self) {
        self.page = Page::Browse;
        self.focus_search = true;
    }

    /// EDAUD-29: the Delete command on the selected import. The first press asks (sets the
    /// confirmation the inspector shows), the second removes it - the same two-step safety as
    /// the Remove… button, because deleting an import is not undoable.
    pub fn delete_selected(&mut self, import: &mut ImportState) -> Result<String, String> {
        let Some(asset) = self.selected().cloned() else {
            return Err("no asset is selected".to_string());
        };
        if !asset.from_mod
            || !import
                .finished
                .iter()
                .any(|record| record.target == asset.name)
        {
            return Err("only an import of this mod can be removed".to_string());
        }
        if self.removing.as_deref() == Some(asset.name.as_str()) {
            self.remove_asset(import, &asset)?;
            Ok(format!("removed {}", asset.name))
        } else {
            self.removing = Some(asset.name.clone());
            Ok(format!("press Delete again to remove {}", asset.name))
        }
    }

    /// Every asset read, in the browser's order.
    pub fn assets(&self) -> &[Asset] {
        &self.assets
    }

    /// How many assets of a kind the catalogue holds (the left pane's count).
    pub fn count(&self, category: Category) -> usize {
        self.assets
            .iter()
            .filter(|asset| asset.category == category)
            .count()
    }

    /// The assets the filters leave, in the browser's order, at most [`MAX_TILES`].
    pub fn visible(&self) -> Vec<&Asset> {
        self.assets
            .iter()
            .filter(|asset| self.category.is_none_or(|kind| asset.category == kind))
            .filter(|asset| !self.mod_only || asset.from_mod)
            .filter(|asset| self.keep(asset))
            .filter(|asset| Self::matches_search(self.search.as_str(), asset))
            .take(MAX_TILES)
            .collect()
    }

    /// How many assets the filters leave, before the [`MAX_TILES`] cap.
    pub fn visible_count(&self) -> usize {
        self.assets
            .iter()
            .filter(|asset| self.category.is_none_or(|kind| asset.category == kind))
            .filter(|asset| !self.mod_only || asset.from_mod)
            .filter(|asset| self.keep(asset))
            .filter(|asset| Self::matches_search(self.search.as_str(), asset))
            .count()
    }

    /// The one search rule (`widgets::search_matches`): every word in the name or the detail.
    fn matches_search(needle: &str, asset: &Asset) -> bool {
        let needle = needle.trim();
        needle.is_empty()
            || crate::ui::widgets::search_matches(
                needle,
                &format!("{} {}", asset.name, asset.detail),
            )
    }

    /// The chosen asset, when it is still in the list (the primary of a multi-selection).
    pub fn selected(&self) -> Option<&Asset> {
        let path = self.selected.as_ref()?;
        self.assets.iter().find(|asset| &asset.file == path)
    }

    /// The key a selection is kept by: the asset's file path.
    pub fn key(asset: &Asset) -> String {
        asset.file.to_string_lossy().into_owned()
    }

    /// Whether the tile is part of the multi-selection.
    pub fn is_chosen(&self, asset: &Asset) -> bool {
        self.chosen.contains(&Self::key(asset))
    }

    /// How many assets are chosen (1 after a plain click, 0 before any).
    pub fn chosen_count(&self) -> usize {
        self.chosen.len()
    }

    /// The chosen assets, in the browser's order.
    pub fn chosen_assets(&self) -> Vec<&Asset> {
        self.assets
            .iter()
            .filter(|asset| self.chosen.contains(&Self::key(asset)))
            .collect()
    }

    /// Choose an asset on its own (a plain click, a scripted step).
    pub fn select(&mut self, asset: &Asset) {
        self.click(asset, false, false);
    }

    /// A tile's click: **Ctrl** adds it to (or takes it out of) the selection, **Shift** extends
    /// from the last plain choice over the list on screen, a plain click chooses it alone
    /// (EDITOR-ASSETS-7).
    pub fn click(&mut self, asset: &Asset, add: bool, extend: bool) {
        let key = Self::key(asset);
        if add {
            if self.chosen.contains(&key) {
                self.chosen.remove(&key);
            } else {
                self.chosen.insert(key.clone());
                self.selected = Some(asset.file.clone());
            }
            self.anchor = Some(key);
        } else if extend {
            let order: Vec<Asset> = self.visible().into_iter().cloned().collect();
            let anchor = self.anchor.clone().unwrap_or_else(|| key.clone());
            let from = order.iter().position(|other| Self::key(other) == anchor);
            let to = order.iter().position(|other| Self::key(other) == key);
            match (from, to) {
                (Some(from), Some(to)) => {
                    let (low, high) = (from.min(to), from.max(to));
                    if let Some(range) = order.get(low..=high) {
                        self.chosen.clear();
                        for other in range {
                            self.chosen.insert(Self::key(other));
                        }
                        self.selected = Some(asset.file.clone());
                    }
                }
                _ => {
                    // The anchor is not on screen any more: the click chooses alone.
                    self.chosen.clear();
                    self.chosen.insert(key.clone());
                    self.selected = Some(asset.file.clone());
                    self.anchor = Some(key);
                }
            }
        } else {
            self.chosen.clear();
            self.chosen.insert(key.clone());
            self.selected = Some(asset.file.clone());
            self.anchor = Some(key);
        }
        if self.chosen.is_empty() {
            self.selected = None;
        } else if !self
            .selected
            .as_deref()
            .is_some_and(|path| self.chosen.iter().any(|key| Path::new(key) == path))
        {
            // The primary was Ctrl-clicked away: the last chosen asset takes over.
            let fallback = self.chosen_assets().last().map(|asset| asset.file.clone());
            if let Some(file) = fallback {
                self.selected = Some(file);
            }
        }
    }

    /// Choose the asset whose path inside its root is `name` (`texture/pic.dds`), for the
    /// project's saved session (UX-22).
    pub fn select_path(&mut self, name: &Path) -> bool {
        let wanted = name.to_string_lossy().replace('\\', "/");
        let found = self
            .assets
            .iter()
            .find(|asset| asset.name == wanted || asset.file == name)
            .map(|asset| asset.file.clone());
        match found {
            Some(file) => {
                self.selected = Some(file);
                true
            }
            None => false,
        }
    }

    /// Choose the asset at a position of the filtered list (a click, a scripted step).
    pub fn select_visible(&mut self, index: usize) -> bool {
        let Some(asset) = self.visible().get(index).map(|asset| (*asset).clone()) else {
            return false;
        };
        self.select(&asset);
        true
    }

    /// Add the visible asset at `index` to the selection, as a Ctrl-click does.
    pub fn add_visible(&mut self, index: usize) -> bool {
        let Some(asset) = self.visible().get(index).map(|asset| (*asset).clone()) else {
            return false;
        };
        self.click(&asset, true, false);
        true
    }

    /// Extend the selection to the visible asset at `index`, as a Shift-click does.
    pub fn extend_visible(&mut self, index: usize) -> bool {
        let Some(asset) = self.visible().get(index).map(|asset| (*asset).clone()) else {
            return false;
        };
        self.click(&asset, false, true);
        true
    }

    /// The shortlist's names, sorted (what the project file keeps).
    pub fn favourite_names(&self) -> Vec<String> {
        self.favourites.iter().cloned().collect()
    }

    /// How many assets are on the shortlist.
    pub fn favourite_count(&self) -> usize {
        self.favourites.len()
    }

    /// Whether the asset is on the shortlist.
    pub fn is_favourite(&self, asset: &Asset) -> bool {
        self.favourites.contains(&asset.name)
    }

    /// Star or un-star one asset. Returns the new state; the shell writes the change into the
    /// project on the next frame ([`AssetsState::favourites_dirty`]).
    pub fn toggle_favourite(&mut self, asset: &Asset) -> bool {
        let starred = if self.favourites.remove(&asset.name) {
            false
        } else {
            self.favourites.insert(asset.name.clone());
            true
        };
        self.favourites_dirty = true;
        starred
    }

    /// Replace the shortlist from the open project (no change is marked: the project is its
    /// source).
    pub fn set_favourites(&mut self, names: &[String]) {
        self.favourites = names.iter().cloned().collect();
        self.favourites_dirty = false;
    }

    /// Whether the shortlist changed since the shell last looked.
    pub fn favourites_dirty(&self) -> bool {
        self.favourites_dirty
    }

    /// The shell has written the change into the project.
    pub fn clear_favourites_dirty(&mut self) {
        self.favourites_dirty = false;
    }

    /// Set the licence, author and credit of every chosen asset that this mod imported, in one
    /// answer (EDITOR-ASSETS-11). The records go into `imports.json`; like every editor write it
    /// waits for the one Save. Returns what it did for the note.
    pub fn apply_batch_licence(&mut self, import: &mut ImportState) -> Result<String, String> {
        let provenance = self.batch.provenance()?;
        let chosen: Vec<Asset> = self.chosen_assets().into_iter().cloned().collect();
        if chosen.is_empty() {
            return Err("choose the assets whose licence to set first".to_string());
        }
        let Some(mod_dir) = import.mod_dir.clone() else {
            return Err("save the project first: the licences live in its mod folder".to_string());
        };
        let mut manifest = ImportManifest::load(&mod_dir).map_err(|e| e.to_string())?;
        let before_imports = manifest.imports.clone();
        let mut changed: Vec<String> = Vec::new();
        for asset in &chosen {
            let Some(record) = manifest
                .imports
                .iter_mut()
                .find(|record| record.target == asset.name)
            else {
                continue;
            };
            record.licence = provenance.licence.clone();
            record.author = provenance.author.clone();
            record.attribution = provenance.attribution.clone();
            changed.push(asset.name.clone());
            if let Some(live) = self.assets.iter_mut().find(|live| live.name == asset.name) {
                live.licence = provenance.licence.clone();
                live.author = provenance.author.clone();
            }
        }
        if changed.is_empty() {
            return Err(
                "none of the chosen files is this mod's own import: only an imported file \
                 records a licence"
                    .to_string(),
            );
        }
        manifest.save(&mod_dir).map_err(|e| e.to_string())?;
        // One licence write is one undo step (EDAUD-06): the records before it wait on the
        // stack, the redo branch is dropped, and the step is named for the project History.
        self.licence_undo.push((mod_dir.clone(), before_imports));
        if self.licence_undo.len() > 64 {
            self.licence_undo.remove(0);
        }
        self.licence_redo.clear();
        self.steps.note(
            crate::ui::history::Owner::Assets,
            format!(
                "licence set on {} file{}: {}",
                changed.len(),
                if changed.len() == 1 { "" } else { "s" },
                provenance.licence
            ),
        );
        for name in &changed {
            if let Ok(stem) = target_stem(&crate::import::file_name(Path::new(name))) {
                self.accepted.insert(stem, provenance.clone());
            }
        }
        let line = format!(
            "licence set on {} file{}: {} · {} (written by the one Save)",
            changed.len(),
            crate::ui::widgets::plural_suffix(changed.len()),
            provenance.licence,
            provenance.author
        );
        self.note = Some(line.clone());
        Ok(line)
    }

    /// Undo the last licence write (EDAUD-06): the manifest's records go back to what they
    /// were, and the catalogue re-reads them. `true` when a step was undone.
    pub fn undo_licence(&mut self) -> bool {
        let Some((dir, imports)) = self.licence_undo.pop() else {
            return false;
        };
        let current = ImportManifest::load(&dir)
            .map(|manifest| manifest.imports)
            .unwrap_or_default();
        if self.write_licence_records(&dir, imports).is_err() {
            return false;
        }
        self.licence_redo.push((dir, current));
        true
    }

    /// Bring the last undone licence write back (EDAUD-06); the mirror of [`Self::undo_licence`].
    pub fn redo_licence(&mut self) -> bool {
        let Some((dir, imports)) = self.licence_redo.pop() else {
            return false;
        };
        let current = ImportManifest::load(&dir)
            .map(|manifest| manifest.imports)
            .unwrap_or_default();
        if self.write_licence_records(&dir, imports).is_err() {
            return false;
        }
        self.licence_undo.push((dir, current));
        true
    }

    /// Write a restored record list into the manifest and drop what read it: the catalogue
    /// re-reads the records, and the licence gate asks again where an answer was undone.
    fn write_licence_records(
        &mut self,
        dir: &std::path::Path,
        imports: Vec<ImportRecord>,
    ) -> Result<(), ()> {
        let mut manifest = ImportManifest::load(dir).map_err(|_| ())?;
        manifest.imports = imports;
        manifest.save(dir).map_err(|_| ())?;
        self.seen = None;
        self.accepted.clear();
        Ok(())
    }

    /// Take the steps the licence writes committed since the shell last drained them (EDAUD-06).
    pub fn take_steps(&mut self) -> Vec<crate::ui::history::Step> {
        self.steps.take()
    }

    /// The mod-folder serial: it moves when the catalogue dropped the licence stacks for a real
    /// folder change, and the shell forgets the History's Assets steps with it (EDAUD-06).
    pub fn folder_serial(&self) -> u64 {
        self.folder_serial
    }

    /// The shortlist filter for a tile list: `visible` plus the favourites' own switch.
    fn keep(&self, asset: &Asset) -> bool {
        !self.favourites_only || self.favourites.contains(&asset.name)
    }

    /// A page's next tile count for the header line: `12 of 240`.
    pub fn shown_line(&self) -> String {
        let shown = self.visible().len();
        let all = self.visible_count();
        if all > shown {
            format!("{shown} of {all} — narrow the search to see the rest")
        } else {
            format!("{all} asset{}", crate::ui::widgets::plural_suffix(all))
        }
    }

    /// Read the catalogue again when the folders changed. `library` is the media module's own
    /// sound and movie list, so the browser and the player agree on every name.
    pub fn ensure_catalogue(
        &mut self,
        install: Option<&Path>,
        mod_dir: Option<&Path>,
        library: Option<&crate::media::library::Library>,
    ) {
        let key = (
            install.map(Path::to_path_buf),
            mod_dir.map(Path::to_path_buf),
        );
        if self.seen.as_ref() == Some(&key) {
            return;
        }
        // Another mod folder's licence records are not this one's undo steps (EDAUD-06): the
        // stacks drop only when the mod folder itself changed. A re-read of the same folder (a
        // licence write, an import, a removal) keeps them, so undo and redo survive it.
        if self
            .seen
            .as_ref()
            .is_some_and(|(_, folder)| folder != &key.1)
        {
            self.licence_undo.clear();
            self.licence_redo.clear();
            self.folder_serial = self.folder_serial.wrapping_add(1);
        }
        self.seen = Some(key);
        let records: Vec<ImportRecord> = mod_dir
            .and_then(|dir| ImportManifest::load(dir).ok())
            .map(|manifest| manifest.imports)
            .unwrap_or_default();
        let mut assets = browse::scan(install, mod_dir, library);
        browse::apply_records(&mut assets, &records);
        assets.sort_by(|a, b| {
            a.category
                .cmp(&b.category)
                .then_with(|| b.from_mod.cmp(&a.from_mod))
                .then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
        });
        self.assets = assets;
        self.thumbs.clear();
        self.no_picture.clear();
        self.movie_textures.clear();
        self.art.clear();
        self.art_failed.clear();
        self.art_queued.clear();
        self.usages.clear();
        self.usage_queued.clear();
        self.db_hits = None;
        // The accepted licences of the assets already imported: a re-import is not asked again.
        for record in &records {
            if record.licence.trim().is_empty() {
                continue;
            }
            if let Some(stem) = record
                .target
                .rsplit('/')
                .next()
                .and_then(|name| name.rsplit_once('.').map(|(stem, _)| stem.to_string()))
            {
                self.accepted.entry(stem).or_insert_with(|| Provenance {
                    licence: record.licence.clone(),
                    author: record.author.clone(),
                    attribution: record.attribution.clone(),
                });
            }
        }
        self.chosen
            .retain(|key| self.assets.iter().any(|asset| &Self::key(asset) == key));
        if self
            .selected
            .as_ref()
            .is_some_and(|path| !self.assets.iter().any(|asset| &asset.file == path))
        {
            self.selected = None;
        }
        if self.selected.is_none() {
            self.selected = self.chosen_assets().last().map(|asset| asset.file.clone());
        }
    }

    /// The tile's picture, when one was decoded (and the frame's budget allows one more).
    pub fn thumbnail(
        &mut self,
        ctx: &egui::Context,
        asset: &Asset,
    ) -> Option<&egui::TextureHandle> {
        let key = asset.file.to_string_lossy().into_owned();
        if self.no_picture.contains(&key) {
            return None;
        }
        if !self.thumbs.contains_key(&key) {
            if self.thumb_budget == 0 || asset.category != Category::Pictures {
                return None;
            }
            self.thumb_budget -= 1;
            if !self.load_picture(ctx, &key, &asset.file) {
                return None;
            }
        }
        self.thumbs.get(&key)
    }

    /// The chosen picture at the inspector's size: decoded on first use, no frame budget (there
    /// is one picture to draw).
    pub fn picture(&mut self, ctx: &egui::Context, asset: &Asset) -> Option<&egui::TextureHandle> {
        let key = asset.file.to_string_lossy().into_owned();
        if self.no_picture.contains(&key) {
            return None;
        }
        if !self.thumbs.contains_key(&key) && !self.load_picture(ctx, &key, &asset.file) {
            return None;
        }
        self.thumbs.get(&key)
    }

    /// Decode one picture into the cache; a file that does not decode is remembered as such.
    fn load_picture(&mut self, ctx: &egui::Context, key: &str, file: &Path) -> bool {
        let Some((width, height, rgba)) = decode_picture(file) else {
            self.no_picture.insert(key.to_string());
            return false;
        };
        let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba);
        let handle = ctx.load_texture(
            format!("asset-tile-{key}"),
            image,
            egui::TextureOptions::LINEAR,
        );
        self.thumbs.insert(key.to_string(), handle);
        true
    }

    /// A queued file's preview (a picture's thumbnail), decoded on first use.
    pub fn queue_texture(
        &mut self,
        ctx: &egui::Context,
        item: &crate::import::view::QueueItem,
    ) -> Option<&egui::TextureHandle> {
        let crate::import::view::Preview::Texture(thumb) = &item.preview else {
            return None;
        };
        let key = item.path.to_string_lossy().into_owned();
        if !self.queue_thumbs.contains_key(&key) {
            if thumb.width == 0 || thumb.height == 0 {
                return None;
            }
            let image =
                egui::ColorImage::from_rgba_unmultiplied([thumb.width, thumb.height], &thumb.rgba);
            let handle = ctx.load_texture(
                format!("asset-queue-{key}"),
                image,
                egui::TextureOptions::NEAREST,
            );
            self.queue_thumbs.insert(key.clone(), handle);
        }
        self.queue_thumbs.get(&key)
    }

    /// Forget the queue previews (the queue was imported or cleared).
    pub fn clear_queue_previews(&mut self) {
        self.queue_thumbs.clear();
    }

    /// Give this frame its thumbnail budget (the view calls it once per frame) and take in the
    /// decodes and scans the threads finished since the last one.
    pub fn begin_frame(&mut self) {
        self.thumb_budget = THUMBS_PER_FRAME;
        if let Some(decoder) = self.decoder.as_ref() {
            for done in decoder.poll() {
                self.art_queued.remove(&done.key);
                self.art_in_flight = self.art_in_flight.saturating_sub(1);
                match done.art {
                    Some(art) => {
                        self.art.insert(done.key, art);
                    }
                    None => {
                        self.art_failed.insert(done.key);
                    }
                }
            }
        }
        let mut answers = Vec::new();
        let mut finished: Vec<usize> = Vec::new();
        for (index, (_, job)) in self.usage_jobs.iter().enumerate() {
            let (mut got, ended) = usages::poll(job);
            answers.append(&mut got);
            if ended {
                finished.push(index);
            }
        }
        for answer in answers {
            self.usage_queued.remove(&answer.key);
            if let Some(set) = self.usages.get_mut(&answer.key) {
                let mut items = std::mem::take(&mut set.items);
                items.extend(answer.set.items);
                set.items = items;
                set.scanning = false;
                set.files = answer.set.files;
                set.bytes = answer.set.bytes;
                set.capped = answer.set.capped;
            }
        }
        for index in finished.into_iter().rev() {
            self.usage_jobs.remove(index);
        }
    }
    /// Queue the files at `paths` for import and turn to the Import page. Returns how many were
    /// queued; a file that cannot be read says why in [`AssetsState::note`].
    pub fn drop_files(&mut self, paths: &[PathBuf], import: &mut ImportState) -> usize {
        let mut added = 0usize;
        let mut problems: Vec<String> = Vec::new();
        for path in paths {
            match import.add_file(path) {
                Ok(()) => {
                    added += 1;
                    self.prefill_one(import, path);
                }
                Err(why) => problems.push(why),
            }
        }
        if added > 0 {
            self.page = Page::Import;
            self.note = Some(if problems.is_empty() {
                format!(
                    "{added} file{} queued: confirm the licence and import",
                    crate::ui::widgets::plural_suffix(added)
                )
            } else {
                format!(
                    "{added} file{} queued; {}",
                    crate::ui::widgets::plural_suffix(added),
                    problems.join("; ")
                )
            });
        } else if !problems.is_empty() {
            self.note = Some(problems.join("; "));
        }
        added
    }

    /// Read this frame's dropped files (egui's raw input) and queue them. A drop anywhere on the
    /// section counts; the Import page shows the zone the files land in.
    pub fn take_dropped(&mut self, ctx: &egui::Context, import: &mut ImportState) -> usize {
        let paths: Vec<PathBuf> = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        if paths.is_empty() {
            return 0;
        }
        self.drop_files(&paths, import)
    }

    /// Whether files are being dragged over the window (the section paints its drop target).
    pub fn hovering(ctx: &egui::Context) -> bool {
        ctx.input(|input| !input.raw.hovered_files.is_empty())
    }

    /// The heavy art of a sound or movie tile (its waveform, its first picture), asking the
    /// decode thread on first use. A tile that is not on screen is never decoded, and a file that
    /// does not decode is not asked again (EDITOR-ASSETS-9).
    pub fn tile_art(
        &mut self,
        ctx: &egui::Context,
        asset: &Asset,
        media: &crate::media::MediaState,
    ) -> Option<TileArt<'_>> {
        let key = Self::key(asset);
        if !self.art.contains_key(&key) {
            if self.art_failed.contains(&key)
                || self.art_queued.contains(&key)
                || self.art_in_flight >= MAX_ART_JOBS
            {
                return None;
            }
            let job = match &asset.playable {
                Some(Playable::Sound(name)) => {
                    let bytes = media.sound_bytes(name)?;
                    if bytes.len() > art::MAX_SOUND_BYTES {
                        self.art_failed.insert(key.clone());
                        return None;
                    }
                    art::Job::Sound {
                        key: key.clone(),
                        name: name.clone(),
                        bytes,
                    }
                }
                Some(Playable::Movie(stem)) => art::Job::Movie {
                    key: key.clone(),
                    origin: match art::movie_origin(&asset.file) {
                        Some(origin) => origin,
                        None => {
                            self.art_failed.insert(key.clone());
                            return None;
                        }
                    },
                    stem: stem.clone(),
                },
                // A movie only the original .bik names cannot be decoded (Bink is transcoded,
                // never decoded in-tree — docs/DECISIONS.md D7/D21a), but its container's own
                // header makes the tile's facts (edkit26).
                None if asset.category == Category::Videos => {
                    let bytes = art::movie_origin(&asset.file)
                        .and_then(|origin| {
                            let stem = asset.name.strip_prefix("videos/").unwrap_or(&asset.name);
                            origin.read(stem, "bik")
                        })
                        .or_else(|| {
                            // A loose videos/ folder: the asset's file is the .bik itself.
                            std::fs::read(&asset.file).ok()
                        });
                    match bytes {
                        Some(bytes) if bytes.starts_with(b"BIK") => art::Job::Bik {
                            key: key.clone(),
                            bytes,
                        },
                        _ => {
                            self.art_failed.insert(key.clone());
                            return None;
                        }
                    }
                }
                None => return None,
            };
            if self.decoder.is_none() {
                self.decoder = art::Decoder::spawn();
            }
            let sent = self
                .decoder
                .as_ref()
                .is_some_and(|decoder| decoder.send(job));
            if sent {
                self.art_queued.insert(key.clone());
                self.art_in_flight += 1;
            } else {
                // No thread on this platform: the glyph stays, the frame keeps drawing.
                self.art_failed.insert(key.clone());
            }
            return None;
        }
        match self.art.get(&key)? {
            art::Art::Waveform(waveform) => Some(TileArt::Waveform(waveform)),
            art::Art::Bik(facts) => Some(TileArt::Bik(facts)),
            art::Art::Movie(frame) => {
                if !self.movie_textures.contains_key(&key) {
                    if frame.width == 0
                        || frame.height == 0
                        || frame.rgba.len() < frame.width * frame.height * 4
                    {
                        return None;
                    }
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [frame.width, frame.height],
                        &frame.rgba,
                    );
                    let handle = ctx.load_texture(
                        format!("asset-movie-{key}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    self.movie_textures.insert(key.clone(), handle);
                }
                self.movie_textures.get(&key).map(TileArt::Movie)
            }
        }
    }

    /// A sound's decoded length in seconds, once its strip is decoded.
    pub fn sound_seconds(&self, asset: &Asset) -> Option<u32> {
        match self.art.get(&Self::key(asset))? {
            art::Art::Waveform(waveform) => Some(waveform.seconds),
            art::Art::Movie(_) | art::Art::Bik(_) => None,
        }
    }

    /// The "where is this used" answer for the primary chosen asset (EDITOR-ASSETS-10). The
    /// database's string fields are read here (a few thousand comparisons); the mounted files are
    /// scanned on the worker. Starts the scan the first time the asset is shown; the answer is
    /// kept until the catalogue is read again.
    pub fn ensure_usages(
        &mut self,
        doc: Option<&crate::dbedit::model::TableDoc>,
        install: Option<&Path>,
        mod_dir: Option<&Path>,
        source: Option<std::sync::Arc<crate::cinematic::audio::Source>>,
    ) {
        let Some(asset) = self.selected().cloned() else {
            return;
        };
        if !self.usages.contains_key(&asset.name) {
            let mut set = usages::UsageSet {
                scanning: true,
                ..usages::UsageSet::default()
            };
            if let Some(doc) = doc {
                set.items = self.database_hits(doc, &asset);
            }
            self.usages.insert(asset.name.clone(), set);
        } else if self
            .usages
            .get(&asset.name)
            .is_some_and(|set| !set.scanning)
        {
            return;
        }
        if self.usage_queued.contains(&asset.name) || self.usage_jobs.len() >= MAX_USAGE_JOBS {
            return;
        }
        // Only the asset on show needs its answer: a scan whose asset is no longer shown is
        // dropped (its thread finishes and exits; the set is asked for again when it is shown
        // again), so the choice's own scan never waits behind an abandoned mesh walk.
        if self.usage_jobs.iter().any(|(key, _)| key != &asset.name) {
            self.usage_jobs.retain(|(key, _)| key == &asset.name);
            let live: std::collections::BTreeSet<String> =
                self.usage_jobs.iter().map(|(key, _)| key.clone()).collect();
            self.usage_queued.retain(|key| live.contains(key));
            self.usages
                .retain(|key, set| live.contains(key) || !set.scanning);
        }
        self.usage_queued.insert(asset.name.clone());
        let request = usages::Request {
            key: asset.name.clone(),
            install: install.map(Path::to_path_buf),
            mod_dir: mod_dir.map(Path::to_path_buf),
            asset: asset.clone(),
            source,
        };
        match usages::scan_on_thread(request) {
            Some(job) => self.usage_jobs.push((asset.name.clone(), job)),
            None => {
                // No thread on this platform: scan here, bounded by the module's caps.
                self.usage_queued.remove(&asset.name);
                if let Some(set) = self.usages.get_mut(&asset.name) {
                    let db = std::mem::take(&mut set.items);
                    let mut scanned = usages::scan_files(install, mod_dir, &asset, None);
                    let mut items = db;
                    items.append(&mut scanned.items);
                    scanned.items = items;
                    scanned.scanning = false;
                    *set = scanned;
                }
            }
        }
    }

    /// The database hits of one asset, cached with the document revision they were read at.
    fn database_hits(
        &mut self,
        doc: &crate::dbedit::model::TableDoc,
        asset: &Asset,
    ) -> Vec<usages::Usage> {
        let revision = doc.serial();
        if let Some((name, at, hits)) = &self.db_hits {
            if name == &asset.name && *at == revision {
                return hits.clone();
            }
        }
        let hits = usages::scan_database(doc, asset);
        self.db_hits = Some((asset.name.clone(), revision, hits.clone()));
        hits
    }

    /// The answer for one asset, once [`AssetsState::ensure_usages`] ran.
    pub fn usages_of(&self, asset: &Asset) -> Option<&usages::UsageSet> {
        self.usages.get(&asset.name)
    }

    /// How many places the primary choice's answer lists (a probe and the inspector's heading).
    pub fn usage_count(&self) -> usize {
        self.selected()
            .and_then(|asset| self.usages.get(&asset.name))
            .map_or(0, usages::UsageSet::len)
    }

    /// Ask the shell to open a usage's place (it alone can change the tab).
    pub fn request_jump(&mut self, jump: usages::Jump) {
        self.jump = Some(jump);
    }

    /// The jump the shell must carry out, if any.
    pub fn take_jump(&mut self) -> Option<usages::Jump> {
        self.jump.take()
    }

    /// Search the browser for an asset by its name and choose it: the jump a material's hit makes.
    pub fn jump_to_asset(&mut self, name: &str) -> bool {
        self.page = Page::Browse;
        self.category = None;
        self.mod_only = false;
        self.search = name.to_string();
        self.select_visible(0)
    }

    /// Whether a decode or a scan is still running (the frame asks for another repaint).
    pub fn busy(&self) -> bool {
        self.art_in_flight > 0 || !self.usage_jobs.is_empty()
    }

    /// Fill a queued item's licence from what this hub already knows: the asset's own record, an
    /// earlier answer for the same asset, or the batch gate when it was accepted.
    fn prefill_one(&mut self, import: &mut ImportState, path: &Path) {
        let Some(stem) = target_stem(&crate::import::file_name(path)).ok() else {
            return;
        };
        let known = self
            .accepted
            .get(&stem)
            .cloned()
            .or_else(|| {
                import
                    .finished
                    .iter()
                    .find(|record| {
                        record
                            .target
                            .rsplit('/')
                            .next()
                            .and_then(|name| name.rsplit_once('.'))
                            .is_some_and(|(record_stem, _)| record_stem == stem)
                    })
                    .map(|record| Provenance {
                        licence: record.licence.clone(),
                        author: record.author.clone(),
                        attribution: record.attribution.clone(),
                    })
            })
            .or_else(|| {
                if self.gate.accepted && self.gate.filled() {
                    self.gate.provenance().ok()
                } else {
                    None
                }
            });
        let Some(known) = known else {
            return;
        };
        if let Some(item) = import.queue.iter_mut().rev().find(|item| item.path == path) {
            if item.provenance.licence.trim().is_empty() && item.provenance.author.trim().is_empty()
            {
                item.provenance = known;
            }
        }
    }

    /// Fill every queued item from the gate or from what the hub knows. Returns how many items
    /// still lack a licence or author.
    pub fn fill_queue(&mut self, import: &mut ImportState) -> usize {
        let batch = if self.gate.accepted {
            self.gate.provenance().ok()
        } else {
            None
        };
        let mut missing = 0usize;
        for item in &mut import.queue {
            if item.provenance.licence.trim().is_empty() || item.provenance.author.trim().is_empty()
            {
                let stem = target_stem(&item.name).ok();
                let known = stem
                    .as_ref()
                    .and_then(|stem| self.accepted.get(stem))
                    .cloned()
                    .or_else(|| batch.clone());
                if let Some(known) = known {
                    item.provenance = known;
                }
            }
            if item.provenance.licence.trim().is_empty() || item.provenance.author.trim().is_empty()
            {
                missing += 1;
            }
        }
        missing
    }

    /// Why the queue cannot be imported, or `Ok` when it can: a mod folder, a file, a licence and
    /// author for every file, and the gate's acceptance for anything not already known.
    pub fn import_blocked(&self, import: &mut ImportState) -> Result<(), String> {
        if import.mod_dir.is_none() {
            return Err("save the project first: imports go into its mod folder".to_string());
        }
        if import.queue.is_empty() {
            return Err("drop a file on this page, or type its path, to add one".to_string());
        }
        for item in &import.queue {
            if let Err(why) = item.ready() {
                return Err(format!("{}: {why}", item.name));
            }
        }
        Ok(())
    }

    /// Import the queue through the import manager, remembering each file's licence per asset.
    /// Returns what the import did, or why it did nothing.
    pub fn run_import(&mut self, import: &mut ImportState) -> Result<String, String> {
        let missing = self.fill_queue(import);
        if missing > 0 {
            let why = if self.gate.accepted {
                "every file needs a licence and an author".to_string()
            } else {
                "fill in the licence and author, then confirm you may use these files".to_string()
            };
            self.note = Some(why.clone());
            return Err(why);
        }
        self.import_blocked(import)?;
        let names: Vec<(String, Provenance)> = import
            .queue
            .iter()
            .map(|item| (item.name.clone(), item.provenance.clone()))
            .collect();
        import.run_import(&manifest::today());
        for (name, provenance) in names {
            if let Ok(stem) = target_stem(&name) {
                self.accepted.insert(stem, provenance);
            }
        }
        if import.queue.is_empty() {
            self.clear_queue_previews();
        }
        // A finished import is the mod's file now: read the catalogue again.
        self.seen = None;
        self.note = Some(import.message.clone());
        if import.message.contains("imported") {
            Ok(import.message.clone())
        } else {
            Err(import.message.clone())
        }
    }

    /// Remove one of the mod's imported files (its record and its sidecar go with it) and read
    /// the catalogue again.
    pub fn remove_asset(&mut self, import: &mut ImportState, asset: &Asset) -> Result<(), String> {
        if !asset.from_mod {
            return Err("only this mod's own files can be removed".to_string());
        }
        self.remove_target(import, &asset.name)
    }

    /// Remove the import with this target path (the Import page's list names the record).
    pub fn remove_target(&mut self, import: &mut ImportState, target: &str) -> Result<(), String> {
        import
            .remove_finished(target)
            .map(|_| ())
            .inspect_err(|why| {
                self.note = Some(why.clone());
            })?;
        self.seen = None;
        self.removing = None;
        self.note = Some(format!("removed {target}"));
        Ok(())
    }

    /// How many movie tiles have their first picture decoded (a scenario's proof that the tile
    /// drew a frame of the movie, not the camera glyph).
    pub fn movie_tiles(&self) -> usize {
        self.art
            .values()
            .filter(|art| matches!(art, art::Art::Movie(_)))
            .count()
    }

    /// One scripted step (`assets:STEP`): `page=WORD`, `kind=WORD|all`, `source=mod|all`,
    /// `search=TEXT`, `select=INDEX`, `gate=LICENCE,AUTHOR[,ATTRIBUTION]`, `accept`,
    /// `add=PATH[,PATH...]`, `import`, `play`, `skins=KEY`, `layouts=STEM`, `remove=TARGET`.
    pub fn apply_step(&mut self, step: &str, import: &mut ImportState) -> Result<(), String> {
        let (verb, value) = step
            .split_once('=')
            .map_or((step.trim(), ""), |(verb, value)| {
                (verb.trim(), value.trim())
            });
        match verb {
            "page" => {
                self.page = Page::from_id(value).ok_or_else(|| {
                    format!("no Assets page '{value}': browse, import, skins, layouts, packs")
                })?;
            }
            "kind" | "category" => {
                self.page = Page::Browse;
                self.category = if value.eq_ignore_ascii_case("all") || value.is_empty() {
                    None
                } else {
                    Some(
                        Category::from_id(value)
                            .ok_or_else(|| format!("no asset kind '{value}'"))?,
                    )
                };
            }
            "source" => {
                self.page = Page::Browse;
                self.mod_only = match value {
                    "mod" | "this mod" | "mine" => true,
                    "all" | "both" | "" => false,
                    other => return Err(format!("no asset source '{other}': mod or all")),
                };
            }
            "search" => {
                self.page = Page::Browse;
                self.search = value.to_string();
            }
            "select" => {
                let index: usize = value
                    .parse()
                    .map_err(|_| format!("assets select '{value}' is not a whole number"))?;
                self.page = Page::Browse;
                if !self.select_visible(index) {
                    return Err(format!("no asset at position {index}"));
                }
            }
            // The multi-selection's two other clicks (Ctrl and Shift over the list on screen).
            "choose" | "addselect" => {
                self.page = Page::Browse;
                let mut added = 0usize;
                for part in value
                    .split(',')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                {
                    let index: usize = part
                        .parse()
                        .map_err(|_| format!("assets choose '{part}' is not a whole number"))?;
                    if !self.add_visible(index) {
                        return Err(format!("no asset at position {index}"));
                    }
                    added += 1;
                }
                if added == 0 {
                    return Err("assets choose needs at least one position".to_string());
                }
            }
            "extend" => {
                self.page = Page::Browse;
                let index: usize = value
                    .parse()
                    .map_err(|_| format!("assets extend '{value}' is not a whole number"))?;
                if !self.extend_visible(index) {
                    return Err(format!("no asset at position {index}"));
                }
            }
            "favourite" | "favorite" => {
                if self.chosen_count() == 0 {
                    return Err("choose an asset before starring it".to_string());
                }
                let chosen: Vec<Asset> = self.chosen_assets().into_iter().cloned().collect();
                for asset in &chosen {
                    self.toggle_favourite(asset);
                }
            }
            "favonly" => {
                self.page = Page::Browse;
                self.favourites_only = matches!(
                    value.to_ascii_lowercase().as_str(),
                    "1" | "on" | "yes" | "true" | ""
                );
            }
            "licence" | "license" => {
                let parts: Vec<&str> = value.split(',').map(str::trim).collect();
                let (Some(licence), Some(author)) = (parts.first(), parts.get(1)) else {
                    return Err(format!("assets licence needs LICENCE,AUTHOR: '{step}'"));
                };
                self.batch.licence = (*licence).to_string();
                self.batch.author = (*author).to_string();
                self.batch.attribution = parts.get(2).copied().unwrap_or("").to_string();
            }
            "applylicence" | "applylicense" => {
                self.apply_batch_licence(import)?;
            }
            "usage" => {
                // The scan starts on the next frame with the document and the folders in hand
                // (`ensure_usages`): a step only drops the cached answer of the choice.
                if let Some(asset) = self.selected() {
                    let name = asset.name.clone();
                    self.usages.remove(&name);
                }
            }
            "jump" => {
                let index: usize = value
                    .parse()
                    .map_err(|_| format!("assets jump '{value}' is not a whole number"))?;
                let Some(asset) = self.selected().cloned() else {
                    return Err("choose an asset before jumping to one of its uses".to_string());
                };
                let Some(usage) = self
                    .usages_of(&asset)
                    .and_then(|set| set.items.get(index))
                    .cloned()
                else {
                    return Err(format!("no use at position {index} for {}", asset.name));
                };
                match usage.jump {
                    Some(jump) => self.jump = Some(jump),
                    None => return Err(format!("'{}' has no place to open", usage.label)),
                }
            }
            "gate" => {
                let parts: Vec<&str> = value.split(',').map(str::trim).collect();
                let (Some(licence), Some(author)) = (parts.first(), parts.get(1)) else {
                    return Err(format!("assets gate needs LICENCE,AUTHOR: '{step}'"));
                };
                self.gate.licence = (*licence).to_string();
                self.gate.author = (*author).to_string();
                self.gate.attribution = parts.get(2).copied().unwrap_or("").to_string();
            }
            "accept" => {
                self.gate.accepted = true;
                self.page = Page::Import;
            }
            "add" => {
                let paths: Vec<PathBuf> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(PathBuf::from)
                    .collect();
                if paths.is_empty() {
                    return Err("assets add needs a file path".to_string());
                }
                self.drop_files(&paths, import);
            }
            "import" => {
                self.run_import(import)?;
            }
            "play" => {
                self.page = Page::Browse;
                self.play_request = true;
            }
            "skins" => {
                self.page = Page::Skins;
                self.skin_screen = if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
            }
            "layouts" => {
                self.page = Page::Layouts;
                self.layout_screen = if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
            }
            "pack" => {
                self.page = Page::Packs;
                self.pack.open_pack(Path::new(value))?;
            }
            "packselect" => {
                self.page = Page::Packs;
                let index: usize = value
                    .parse()
                    .map_err(|_| format!("assets packselect '{value}' is not a whole number"))?;
                if !self.pack.select_visible(index) {
                    return Err(format!("no pack entry at position {index}"));
                }
            }
            "packremove" => {
                self.page = Page::Packs;
                self.pack.toggle_remove_selected()?;
            }
            "packreplace" => {
                self.page = Page::Packs;
                self.pack.stage_replace_selected(Path::new(value))?;
            }
            "packadd" => {
                self.page = Page::Packs;
                let (name, file) = value
                    .split_once(',')
                    .ok_or_else(|| format!("assets packadd needs NAME,FILE: '{step}'"))?;
                self.pack.stage_add(name.trim(), Path::new(file.trim()))?;
            }
            "packextract" => {
                self.page = Page::Packs;
                self.pack.extract_selected(Path::new(value))?;
            }
            "packsave" => {
                self.page = Page::Packs;
                self.pack.save_as(Path::new(value))?;
            }
            "remove" => {
                self.page = Page::Browse;
                let asset = self
                    .assets
                    .iter()
                    .find(|asset| asset.name == value)
                    .cloned()
                    .ok_or_else(|| format!("no asset named '{value}'"))?;
                self.remove_asset(import, &asset)?;
            }
            other => {
                return Err(format!(
                    "unknown assets step '{other}'; known: page=, kind=, source=, search=, \
                     select=, choose=, extend=, favourite, favonly=, licence=, applylicence, \
                     usage, jump=, gate=, accept, add=, import, skins=, layouts=, remove=, \
                     pack=, packselect=, packremove, packreplace=, packadd=, packextract=, \
                     packsave="
                ))
            }
        }
        Ok(())
    }
}

/// Decode one picture file to RGBA8 at a thumbnail's size: PNG, DDS and TGA through the import
/// manager's decoder, KTX2 (the mod's own converted pictures) through the image crate's reader.
fn decode_picture(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    // A picture an import staged for the one Save decodes from the bytes it will write (B6).
    let bytes = crate::staged::read(path)?;
    let name = crate::import::file_name(path);
    let (width, height, rgba) = if let Ok(decoded) = crate::import::texture::decode(&name, &bytes) {
        (
            decoded.width as usize,
            decoded.height as usize,
            decoded.rgba,
        )
    } else {
        let image = sf_image::ktx2::Ktx2Image::parse(&bytes).ok()?;
        let decoded = image.into_block_image().decode_mip0().ok()?;
        (
            decoded.width as usize,
            decoded.height as usize,
            decoded.pixels,
        )
    };
    let (out_w, out_h) = shrink_to_tile(width, height, &rgba);
    if out_w == 0 || out_h == 0 {
        return None;
    }
    Some((
        out_w,
        out_h,
        shrink_rgba(width, height, &rgba, out_w, out_h),
    ))
}

/// The tile picture's size: at most 96 on the longer side, keeping the aspect.
fn shrink_to_tile(width: usize, height: usize, rgba: &[u8]) -> (usize, usize) {
    if width == 0 || height == 0 || rgba.len() < width.saturating_mul(height).saturating_mul(4) {
        return (0, 0);
    }
    const SIDE: usize = 96;
    if width <= SIDE && height <= SIDE {
        return (width, height);
    }
    let scale = SIDE as f32 / width.max(height) as f32;
    (
        ((width as f32 * scale) as usize).max(1),
        ((height as f32 * scale) as usize).max(1),
    )
}

/// Sample a picture down to `out_w × out_h` (nearest texel: the tiles are small and the picture
/// is a thumbnail, not the artwork).
fn shrink_rgba(width: usize, height: usize, rgba: &[u8], out_w: usize, out_h: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(out_w.saturating_mul(out_h).saturating_mul(4));
    if width == 0 || height == 0 || out_w == 0 || out_h == 0 {
        return out;
    }
    for y in 0..out_h {
        let sy = (y * height / out_h).min(height - 1);
        for x in 0..out_w {
            let sx = (x * width / out_w).min(width - 1);
            let at = (sy * width + sx) * 4;
            match rgba.get(at..at + 4) {
                Some(texel) => out.extend_from_slice(texel),
                None => out.extend_from_slice(&[0, 0, 0, 0]),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::audio;
    use crate::import::texture;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of_assets_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_pages_and_kinds_are_named_once() {
        let mut ids: Vec<&str> = Page::ALL.iter().map(|page| page.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), Page::ALL.len());
        for page in Page::ALL {
            assert!(!page.title().is_empty());
            assert!(!page.summary().is_empty());
            assert_eq!(Page::from_id(page.id()), Some(page));
            assert!(Icon::ALL.contains(&page.icon()), "{}", page.title());
        }
        assert_eq!(Page::from_id("imports"), Some(Page::Import));
        assert_eq!(Page::from_id("ui"), Some(Page::Skins));
        assert_eq!(Page::from_id("ui layouts"), Some(Page::Layouts));
        assert_eq!(Page::from_id("nothing"), None);
        let mut kinds: Vec<&str> = Category::ALL.iter().map(|kind| kind.id()).collect();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(kinds.len(), Category::ALL.len());
        for kind in Category::ALL {
            assert_eq!(Category::from_id(kind.id()), Some(kind));
            assert!(!kind.title().is_empty());
        }
    }

    #[test]
    fn the_browser_lists_the_mods_files_and_filters_them() {
        let dir = scratch("browse");
        let mod_dir = dir.join("mod");
        std::fs::create_dir_all(mod_dir.join("texture")).unwrap();
        std::fs::create_dir_all(mod_dir.join("sound")).unwrap();
        std::fs::create_dir_all(mod_dir.join("mesh")).unwrap();
        std::fs::write(
            mod_dir.join("texture/ember_sword.ktx2"),
            texture::tests::synthetic_png(8, 8, false),
        )
        .unwrap();
        std::fs::write(
            mod_dir.join("sound/war_horn.wav"),
            audio::tests::synthetic_wav(2205),
        )
        .unwrap();
        std::fs::write(mod_dir.join("mesh/ashen_hall.msb"), b"mesh").unwrap();

        let mut state = AssetsState::new();
        state.ensure_catalogue(None, Some(&mod_dir), None);
        assert_eq!(state.count(Category::Pictures), 1, "{:?}", state.assets());
        assert_eq!(state.count(Category::Sounds), 1);
        assert_eq!(state.count(Category::Models), 1);
        assert_eq!(state.visible().len(), 3);
        assert!(state.selected().is_none());

        // The kind filter, the source filter and the search narrow the same list.
        state.category = Some(Category::Pictures);
        let shown = state.visible();
        assert_eq!(shown.len(), 1);
        assert!(shown
            .first()
            .is_some_and(|asset| asset.name.contains("ember_sword")));
        assert!(state.visible()[0].from_mod);
        state.category = None;
        state.mod_only = true;
        assert_eq!(state.visible().len(), 3);
        state.search = "horn".to_string();
        let shown = state.visible();
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert!(state.select_visible(0));
        assert_eq!(state.selected().map(Asset::title), Some("war_horn.wav"));
        assert!(!state.select_visible(9), "nothing there");
        state.search.clear();

        // A record's licence reaches the asset it names; a picture is tile-decodable.
        let records = vec![ImportRecord {
            source_name: "ember_sword.png".to_string(),
            source_hash: "0".to_string(),
            target: "texture/ember_sword.ktx2".to_string(),
            kind: "texture".to_string(),
            licence: "own work".to_string(),
            author: "me".to_string(),
            attribution: String::new(),
            date: "2026-11-09".to_string(),
            sidecar: None,
            textures: Vec::new(),
        }];
        let mut assets = browse::scan(None, Some(&mod_dir), None);
        browse::apply_records(&mut assets, &records);
        let picture = assets
            .iter()
            .find(|asset| asset.name.ends_with("ember_sword.ktx2"))
            .unwrap();
        assert_eq!(
            picture.provenance_line().as_deref(),
            Some("own work · me · 2026-11-09")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_licence_gate_holds_the_import_until_it_is_accepted() {
        let dir = scratch("gate");
        let mod_dir = dir.join("mod");
        let png = dir.join("sword_ember.png");
        std::fs::write(&png, texture::tests::synthetic_png(8, 8, false)).unwrap();
        let mut state = AssetsState::new();
        let mut import = ImportState::for_mod(mod_dir.clone());
        assert_eq!(state.drop_files(std::slice::from_ref(&png), &mut import), 1);

        // A drop turns to the Import page and queues the file; nothing is written yet.
        assert_eq!(state.page, Page::Import);
        assert_eq!(import.queue.len(), 1);
        assert!(!mod_dir.exists(), "nothing is written before the licence");

        // A licence alone is not enough: the acceptance switch is part of the gate.
        state.gate.licence = "CC0".to_string();
        state.gate.author = "Test Author".to_string();
        assert!(state.run_import(&mut import).is_err());
        assert!(!mod_dir.join("texture/sword_ember.ktx2").exists());
        assert!(import.queue[0].ready().is_err());

        // Accepted: the batch fills the queue item and the import places the file.
        state.gate.accepted = true;
        state.run_import(&mut import).expect("the import runs");
        assert!(mod_dir.join("texture/sword_ember.ktx2").is_file());
        let record = ImportManifest::load(&mod_dir).unwrap();
        let record = record.find("texture/sword_ember.ktx2").expect("the record");
        assert_eq!(record.licence, "CC0");
        assert_eq!(record.author, "Test Author");
        assert!(import.queue.is_empty(), "{}", import.message);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_asset_asked_once_keeps_its_licence_on_the_next_import() {
        let dir = scratch("once");
        let mod_dir = dir.join("mod");
        let first = dir.join("sword_ember.png");
        std::fs::write(&first, texture::tests::synthetic_png(8, 8, false)).unwrap();
        let mut state = AssetsState::new();
        let mut import = ImportState::for_mod(mod_dir.clone());
        state.gate = LicenceGate {
            licence: "CC-BY-4.0".to_string(),
            author: "Someone Else".to_string(),
            attribution: "Sword by Someone Else".to_string(),
            accepted: true,
        };
        state.drop_files(std::slice::from_ref(&first), &mut import);
        state
            .run_import(&mut import)
            .expect("the first import runs");

        // The same asset comes back with no fields filled in: its licence is already known.
        let again = dir.join("sword_ember.png");
        std::fs::write(&again, texture::tests::synthetic_png(8, 8, true)).unwrap();
        state.gate = LicenceGate::default();
        state.drop_files(std::slice::from_ref(&again), &mut import);
        assert_eq!(import.queue.len(), 1);
        assert_eq!(import.queue[0].provenance.licence, "CC-BY-4.0");
        assert_eq!(import.queue[0].provenance.author, "Someone Else");
        assert!(
            import.queue[0].ready().is_ok(),
            "{:?}",
            import.queue[0].ready()
        );
        state.run_import(&mut import).expect("the re-import runs");
        let manifest = ImportManifest::load(&mod_dir).unwrap();
        assert_eq!(manifest.imports.len(), 1, "one record per target");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dropped_file_is_queued_from_the_raw_input() {
        #[derive(Debug)]
        struct Dropped(PathBuf);
        impl egui::DroppedFile for Dropped {
            fn path(&self) -> &Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                std::fs::read(&self.0).map_err(|e| e.to_string())
            }
        }

        let dir = scratch("drop");
        let file = dir.join("dropped_bell.wav");
        std::fs::write(&file, audio::tests::synthetic_wav(2205)).unwrap();
        let mut state = AssetsState::new();
        let mut import = ImportState::for_mod(dir.join("mod"));
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            dropped_files: vec![std::sync::Arc::new(Dropped(file.clone()))],
            ..egui::RawInput::default()
        };
        let mut dropped = 0;
        let mut output = ctx.run_ui(input, |_ui| {
            dropped = state.take_dropped(&ctx, &mut import);
        });
        output.textures_delta.clear();
        assert_eq!(dropped, 1);
        assert_eq!(import.queue.len(), 1);
        assert_eq!(state.page, Page::Import);
        assert_eq!(
            import.queue.first().map(|item| item.detected),
            Some(Some(crate::import::Kind::Audio))
        );
        // No drop: nothing is added a second time.
        assert_eq!(state.take_dropped(&ctx, &mut import), 0);
        assert_eq!(import.queue.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_steps_drive_the_hub_and_refuse_nonsense() {
        let mut state = AssetsState::new();
        let mut import = ImportState::default();
        state.apply_step("page=skins", &mut import).unwrap();
        assert_eq!(state.page, Page::Skins);
        state.apply_step("kind=models", &mut import).unwrap();
        assert_eq!(state.page, Page::Browse);
        assert_eq!(state.category, Some(Category::Models));
        state.apply_step("source=mod", &mut import).unwrap();
        assert!(state.mod_only);
        state.apply_step("search=hall", &mut import).unwrap();
        assert_eq!(state.search, "hall");
        state
            .apply_step("gate=CC0,An Author,credit line", &mut import)
            .unwrap();
        assert_eq!(state.gate.attribution, "credit line");
        state.apply_step("accept", &mut import).unwrap();
        assert!(state.gate.accepted);
        state.apply_step("play", &mut import).unwrap();
        assert!(state.play_request);
        assert!(state.apply_step("page=nowhere", &mut import).is_err());
        assert!(state.apply_step("kind=rocks", &mut import).is_err());
        assert!(state.apply_step("select=x", &mut import).is_err());
        assert!(state.apply_step("gate=CC0", &mut import).is_err());
        assert!(state.apply_step("fly", &mut import).is_err());
    }

    #[test]
    fn a_picture_shrinks_to_a_tile() {
        // A 192x96 picture becomes 96x48; the RGBA length follows.
        let rgba = vec![7u8; 192 * 96 * 4];
        let (w, h) = shrink_to_tile(192, 96, &rgba);
        assert_eq!((w, h), (96, 48));
        let tile = shrink_rgba(192, 96, &rgba, w, h);
        assert_eq!(tile.len(), 96 * 48 * 4);
        assert!(tile.iter().all(|byte| *byte == 7));
        // A bad buffer is no tile at all, not a panic.
        assert_eq!(shrink_to_tile(0, 4, &rgba), (0, 0));
        assert_eq!(shrink_to_tile(4, 4, &[0, 0, 0]), (0, 0));
        assert!(shrink_rgba(0, 0, &[], 4, 4).is_empty());
    }

    /// The three clicks of the grid: plain, Ctrl and Shift (EDITOR-ASSETS-7).
    #[test]
    fn ctrl_and_shift_choose_several_tiles() {
        let dir = scratch("multi");
        let mod_dir = dir.join("mod");
        for name in ["texture/aaa.ktx2", "texture/bbb.ktx2", "texture/ccc.ktx2"] {
            std::fs::create_dir_all(mod_dir.join("texture")).unwrap();
            std::fs::write(
                mod_dir.join(name),
                texture::tests::synthetic_png(8, 8, false),
            )
            .unwrap();
        }
        let mut state = AssetsState::new();
        state.ensure_catalogue(None, Some(&mod_dir), None);
        let ordered: Vec<Asset> = state.visible().into_iter().cloned().collect();
        assert_eq!(ordered.len(), 3);

        // A plain click chooses one.
        state.click(&ordered[0], false, false);
        assert_eq!(state.chosen_count(), 1);
        assert!(state
            .selected()
            .is_some_and(|a| a.name.ends_with("aaa.ktx2")));

        // Ctrl adds a second and a third.
        state.click(&ordered[1], true, false);
        state.click(&ordered[2], true, false);
        assert_eq!(state.chosen_count(), 3);
        assert!(state
            .selected()
            .is_some_and(|a| a.name.ends_with("ccc.ktx2")));

        // Ctrl on a chosen tile takes it out; the primary moves off it.
        state.click(&ordered[2], true, false);
        assert_eq!(state.chosen_count(), 2);
        assert!(state
            .selected()
            .is_some_and(|a| a.name.ends_with("bbb.ktx2")));

        // A plain click resets the selection, then Shift takes the range from it.
        state.click(&ordered[0], false, false);
        state.click(&ordered[2], false, true);
        assert_eq!(state.chosen_count(), 3);
        assert_eq!(
            state.chosen_assets().first().map(|a| a.title().to_string()),
            Some("aaa.ktx2".to_string())
        );
        assert!(state.select_visible(0));
        assert_eq!(state.chosen_count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Favourites are the hub's shortlist; the change is reported for the project file.
    #[test]
    fn a_star_keeps_the_shortlist_and_asks_for_the_project() {
        let dir = scratch("star");
        let mod_dir = dir.join("mod");
        std::fs::create_dir_all(mod_dir.join("texture")).unwrap();
        std::fs::write(
            mod_dir.join("texture/star.ktx2"),
            texture::tests::synthetic_png(8, 8, false),
        )
        .unwrap();
        let mut state = AssetsState::new();
        state.ensure_catalogue(None, Some(&mod_dir), None);
        let asset = state.visible()[0].clone();
        assert!(!state.is_favourite(&asset));
        assert!(!state.favourites_dirty());

        assert!(state.toggle_favourite(&asset));
        assert!(state.is_favourite(&asset));
        assert_eq!(state.favourite_count(), 1);
        assert!(state.favourites_dirty());
        state.clear_favourites_dirty();

        // The shortlist filter keeps only the starred tile.
        state.favourites_only = true;
        assert_eq!(state.visible().len(), 1);
        assert!(!state.toggle_favourite(&asset));
        assert_eq!(state.visible().len(), 0);

        // The project's own list is the source: setting it marks nothing dirty.
        state.set_favourites(&["texture/star.ktx2".to_string()]);
        assert!(!state.favourites_dirty());
        assert_eq!(
            state.favourite_names(),
            vec!["texture/star.ktx2".to_string()]
        );
        assert!(state.is_favourite(&asset));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The batch licence writes every chosen imported file's record in one answer.
    #[test]
    fn a_batch_licence_covers_every_chosen_import() {
        let dir = scratch("batch");
        let mod_dir = dir.join("mod");
        let first = dir.join("sword_ember.png");
        let second = dir.join("shield_ember.png");
        std::fs::write(&first, texture::tests::synthetic_png(8, 8, false)).unwrap();
        std::fs::write(&second, texture::tests::synthetic_png(8, 8, true)).unwrap();
        let mut state = AssetsState::new();
        let mut import = ImportState::for_mod(mod_dir.clone());
        state.gate = LicenceGate {
            licence: "CC0".to_string(),
            author: "First Author".to_string(),
            attribution: String::new(),
            accepted: true,
        };
        state.drop_files(&[first, second], &mut import);
        state.run_import(&mut import).expect("the batch imports");
        state.ensure_catalogue(None, Some(&mod_dir), None);
        let shown: Vec<Asset> = state.visible().into_iter().cloned().collect();
        assert_eq!(
            shown.len(),
            2,
            "{:?}",
            shown.iter().map(|asset| &asset.name).collect::<Vec<_>>()
        );
        state.click(&shown[0], false, false);
        state.click(&shown[1], true, false);
        state.batch = BatchLicence {
            licence: "CC-BY-4.0".to_string(),
            author: "Someone Else".to_string(),
            attribution: "Art by Someone Else".to_string(),
        };
        let line = state
            .apply_batch_licence(&mut import)
            .expect("the batch licence is written");
        assert!(line.contains("2 files"), "{line}");
        let manifest = ImportManifest::load(&mod_dir).unwrap();
        for record in &manifest.imports {
            assert_eq!(record.licence, "CC-BY-4.0", "{}", record.target);
            assert_eq!(record.author, "Someone Else");
            assert_eq!(record.attribution, "Art by Someone Else");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The licence steps survive the shell's re-reads (EDAUD-06): the catalogue re-reads after a
    /// licence write or an import are the same mod folder, so both stacks stay armed, and only
    /// a real folder change drops them.
    #[test]
    fn licence_steps_survive_the_catalogue_rereads() {
        let dir = scratch("licence-undo");
        let mod_dir = dir.join("mod");
        let first = dir.join("sword_ember.png");
        let second = dir.join("shield_ember.png");
        std::fs::write(&first, texture::tests::synthetic_png(8, 8, false)).unwrap();
        std::fs::write(&second, texture::tests::synthetic_png(8, 8, true)).unwrap();
        let mut state = AssetsState::new();
        let mut import = ImportState::for_mod(mod_dir.clone());
        state.gate = LicenceGate {
            licence: "Gate Licence".to_string(),
            author: "First Author".to_string(),
            attribution: String::new(),
            accepted: true,
        };
        state.drop_files(&[first, second], &mut import);
        state.run_import(&mut import).expect("the batch imports");
        // The shell reads the catalogue every frame: between every step below, once more.
        let reread = |state: &mut AssetsState| state.ensure_catalogue(None, Some(&mod_dir), None);
        reread(&mut state);
        let shown: Vec<Asset> = state.visible().into_iter().cloned().collect();
        assert_eq!(shown.len(), 2);
        state.click(&shown[0], false, false);
        state.click(&shown[1], true, false);
        let write = |state: &mut AssetsState, licence: &str, import: &mut ImportState| {
            state.batch = BatchLicence {
                licence: licence.to_string(),
                author: "Someone Else".to_string(),
                attribution: String::new(),
            };
            state
                .apply_batch_licence(import)
                .unwrap_or_else(|why| panic!("the batch licence is written: {why}"));
            reread(state);
        };
        let licences = |dir: &Path| {
            ImportManifest::load(dir)
                .unwrap()
                .imports
                .iter()
                .map(|record| record.licence.clone())
                .collect::<Vec<_>>()
        };

        write(&mut state, "First Batch", &mut import);
        write(&mut state, "Second Batch", &mut import);
        assert_eq!(licences(&mod_dir), vec!["Second Batch"; 2]);
        assert_eq!(state.take_steps().len(), 2, "one step per write");

        // Two undos reach the import's own records; the re-reads kept every step.
        assert!(state.undo_licence(), "the first undo");
        reread(&mut state);
        assert_eq!(licences(&mod_dir), vec!["First Batch"; 2]);
        assert!(state.undo_licence(), "the second undo");
        reread(&mut state);
        assert_eq!(licences(&mod_dir), vec!["Gate Licence"; 2]);
        assert!(!state.undo_licence(), "the stack is empty");
        reread(&mut state);

        // Two redos walk back up, through the same re-reads.
        assert!(state.redo_licence(), "the first redo");
        reread(&mut state);
        assert_eq!(licences(&mod_dir), vec!["First Batch"; 2]);
        assert!(state.redo_licence(), "the second redo");
        reread(&mut state);
        assert_eq!(licences(&mod_dir), vec!["Second Batch"; 2]);
        assert!(!state.redo_licence(), "the stack is empty");

        // A real folder change drops both stacks: the other folder's records are not this one's
        // steps, and the serial tells the shell to forget the History's Assets steps.
        let serial = state.folder_serial();
        let other = dir.join("other-mod");
        std::fs::create_dir_all(&other).unwrap();
        state.ensure_catalogue(None, Some(&other), None);
        assert_eq!(state.folder_serial(), serial + 1, "the serial moved");
        assert!(!state.undo_licence(), "the steps are gone with the folder");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
