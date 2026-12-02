// SPDX-License-Identifier: GPL-3.0-or-later
//! EDT-04's two "make it play" tools: the add libraries beside the Roster/Buildings tabs and
//! "Try on a skirmish map".
//!
//! # Add libraries (`add_units`, `add_buildings`)
//!
//! The game's own units and buildings, copied into this race: one row plus the rows it needs
//! (creature, costs, plan, model, footprint, engine role), committed as one named History step by
//! the wizard's own machinery (`EDITOR-FACTION-12`). A double click (or a click on the
//! selected row) adds it, so a scripted run and a keyboard-only modder reach the same command as
//! a drag.
//!
//! # Try on a skirmish map (`prepare`, `window`)
//!
//! The engine cannot play a race no map seats, so the editor writes one: a copy of a free-game
//! map whose **first start-marker group** (the human seat's options, `MAP-01-15`: `0x35` markers,
//! the free game's own section in a version-4 chunk) carries the faction's own name text as its
//! label. `shell/freegame.rs::seat_race` reads a mod race's seat from exactly that label
//! (RACE-NEW), so the lobby names the faction and the free game's player gets every mod faction's
//! plans (`World::give_faction_plans`, FACTION-01). The map is written into the project's
//! `map/lanfreegame/`, which the game lists as the mod's own map (RACE-NEW, FREEGAME-01-02).
//!
//! The launch is `openforce --freegame <stem>` (`Shell::start_try_free_game`): the free game
//! opens on the map with the ready-made hero and starts, with the project mounted as the mod
//! (`OPENFORCE_MODS_ROOT`, the same contract the editor's Play uses). Colour and crest are not
//! part of this: the engine has no per-race colour (`EDITOR-FACTION-8`).

use super::model::{Faction, BUILDINGS, UNITS};
use crate::dbedit::model::TableDoc;
use crate::faction::tech::TechState;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, badge, BadgeTone, ButtonKind};
use std::path::{Path, PathBuf};

/// The strip an add library takes under the roster or the tech graph: its caption lines and a
/// scrolling box of candidates.
pub const LIBRARY_HEIGHT: f32 = 118.0;
/// The candidates' scroll box inside that strip.
const LIBRARY_LIST: f32 = 62.0;

/// The try dialog's width.
const TRY_WIDTH: f32 = 560.0;

/// The folder a free-game map lives in, under an install or a mod.
pub const FREE_GAME_FOLDER: &str = "map/lanfreegame";

/// One free-game map the try dialog offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TryMap {
    pub stem: String,
    /// The title the game's list shows (`sf_ui::freegame::title_of_stem`).
    pub title: String,
    pub path: PathBuf,
    /// The mod whose folder the map is in (`None` = the install's own).
    pub module: Option<String>,
    /// How many start markers the human's group holds (0 = the map cannot seat a player).
    pub seats: usize,
}

/// What the try dialog asks the shell to do: write the map and (for Play) start the game on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TryRequest {
    pub race: u8,
    /// The text id the seat's label takes (the race row's `StringID`, `seat_race`'s rule).
    pub label: u16,
    pub source: PathBuf,
    /// The file to write (the project's own map header).
    pub target: PathBuf,
    /// The stem the game's free-game list shows (the target's file stem).
    pub stem: String,
    /// `false` for the scripted write-only step: the map is written, no game starts.
    pub launch: bool,
}

/// The try dialog and the two add libraries' state.
#[derive(Default)]
pub struct TryState {
    /// Whether the dialog is open and for which race.
    open: bool,
    race: u8,
    /// The race's name text id (the seat's label).
    label: u16,
    /// The project folder (where the try map is written) and the mod id its name starts with.
    project: Option<PathBuf>,
    module: Option<String>,
    /// The install the list was read from, for the empty-state line.
    install: String,
    /// The maps the dialog lists, loaded when it opens.
    maps: Vec<TryMap>,
    selected: Option<usize>,
    /// The list scrolls to the picked map on its next frame (it opened, or a step picked).
    reveal_pick: bool,
    /// Why the list is empty or a step refused.
    error: Option<String>,
    /// The last written map and what the status line said.
    pub prepared: Option<(PathBuf, String)>,
    /// A dialog request the shell carries out this frame.
    request: Option<TryRequest>,
    /// The add libraries' selections (a unit/building of the game not in this race).
    pub unit_pick: Option<u16>,
    pub building_pick: Option<u16>,
    /// The colour/crest mark shown on the dialog's header (the faction's look).
    pub look: super::look::Look,
    /// The row the last add wrote, for the status line and the probe.
    pub added: Option<u16>,
}

impl TryState {
    /// Open the dialog for a faction: its identity, its label and the install's/project's maps.
    pub fn open(
        &mut self,
        faction: &Faction,
        look: super::look::Look,
        install: &str,
        project: Option<&Path>,
        module: Option<&str>,
    ) {
        self.open = true;
        self.race = faction.race;
        self.label = faction.name_text;
        self.look = look;
        self.error = None;
        self.project = project.map(Path::to_path_buf);
        self.module = module.map(str::to_string).or_else(|| {
            project
                .and_then(|project| project.file_name())
                .map(|name| name.to_string_lossy().into_owned())
        });
        self.install = install.to_string();
        self.maps = list_maps(install, project);
        // The first map with a seat, so Play is one click.
        self.selected = self.maps.iter().position(|map| map.seats > 0);
        self.reveal_pick = true;
        if self.maps.is_empty() {
            self.error = Some(format!(
                "no free-game maps: {install}/{FREE_GAME_FOLDER} holds none"
            ));
        }
    }

    /// Whether the dialog is open (the shell draws it outside the panels).
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Close the dialog.
    pub fn close(&mut self) {
        self.open = false;
        self.request = None;
    }

    /// The request the dialog made this frame (the shell writes and launches it).
    pub fn take_request(&mut self) -> Option<TryRequest> {
        self.request.take()
    }

    /// The picked map's stem (the probe).
    pub fn picked_stem(&self) -> String {
        self.selected
            .and_then(|at| self.maps.get(at))
            .map_or_else(String::new, |map| map.stem.clone())
    }

    /// How many maps the dialog lists (the probe).
    pub fn map_count(&self) -> usize {
        self.maps.len()
    }

    /// A `faction:` step of the try tool: `trystem=STEM` picks a map, `trywrite`/`tryplay` make
    /// the request for the picked map (write only, or write and start the game). `tryopen` opens
    /// the dialog for the race on show (a capture step).
    pub fn apply_step(
        &mut self,
        text: &str,
        faction: &Faction,
        look: super::look::Look,
        install: &str,
        project: Option<&Path>,
        module: Option<&str>,
    ) -> Result<(), String> {
        let (verb, rest) = text.split_once('=').unwrap_or((text, ""));
        let value = rest.trim();
        match verb.trim().to_ascii_lowercase().as_str() {
            "tryopen" => {
                self.open(faction, look, install, project, module);
                Ok(())
            }
            "trystem" => {
                if !self.open {
                    self.open(faction, look, install, project, module);
                }
                let at = self
                    .maps
                    .iter()
                    .position(|map| map.stem.eq_ignore_ascii_case(value))
                    .ok_or_else(|| {
                        format!("faction:trystem: '{value}' is not in the free-game map list")
                    })?;
                self.selected = Some(at);
                self.reveal_pick = true;
                Ok(())
            }
            "trywrite" | "tryplay" => {
                if !self.open {
                    self.open(faction, look, install, project, module);
                }
                let request = self.build_request(verb.trim().eq_ignore_ascii_case("tryplay"))?;
                self.request = Some(request);
                Ok(())
            }
            other => Err(format!(
                "faction:{other} is not a try step (tryopen, trystem, trywrite, tryplay)"
            )),
        }
    }

    /// The request for the picked map.
    fn build_request(&mut self, launch: bool) -> Result<TryRequest, String> {
        let Some(at) = self.selected else {
            return Err(
                "no free-game map is picked (faction:trystem=STEM first, or pick one in the \
                 dialog)"
                    .to_string(),
            );
        };
        let map = self
            .maps
            .get(at)
            .ok_or_else(|| "the picked map is gone".to_string())?
            .clone();
        if map.seats == 0 {
            return Err(format!(
                "'{}' has no start marker in its human group; it cannot seat a faction",
                map.stem
            ));
        }
        let target = self.target_for(&map)?;
        Ok(TryRequest {
            race: self.race,
            label: self.label,
            source: map.path.clone(),
            stem: target
                .file_stem()
                .map_or_else(String::new, |s| s.to_string_lossy().into_owned()),
            target,
            launch,
        })
    }

    /// Where the try map is written: the project's own `map/lanfreegame/`, named
    /// `<mod>_<source stem>_try_r<race>` so two tries do not overwrite each other and the mod's
    /// list names it.
    fn target_for(&self, map: &TryMap) -> Result<PathBuf, String> {
        let folder = self
            .project
            .as_ref()
            .ok_or_else(|| {
                "the project has no folder yet: save it once, then try a map".to_string()
            })?
            .join(FREE_GAME_FOLDER);
        let prefix = self
            .module
            .clone()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| "mod".to_string());
        let stem = format!(
            "{}_{}_try_r{}",
            safe_component(&prefix),
            safe_component(&map.stem),
            self.race
        );
        Ok(folder.join(format!("{stem}.map")))
    }
}

/// A file-name-safe word: letters, digits, `-` and `_` stay, everything else is `_`.
fn safe_component(text: &str) -> String {
    let mut out: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        out.push_str("mod");
    }
    out
}

/// List the free-game maps an install and a project hold, the install's first, one per stem.
pub fn list_maps(install: &str, project: Option<&Path>) -> Vec<TryMap> {
    let mut out = Vec::new();
    read_maps(&Path::new(install).join(FREE_GAME_FOLDER), None, &mut out);
    if let Some(project) = project {
        let id = project
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        read_maps(&project.join(FREE_GAME_FOLDER), id, &mut out);
    }
    out
}

/// Read one folder's `*.map` files: the stem, the title and the human group's marker count.
fn read_maps(folder: &Path, module: Option<String>, out: &mut Vec<TryMap>) {
    let Ok(read) = std::fs::read_dir(folder) else {
        return;
    };
    let mut paths: Vec<PathBuf> = read
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("map"))
        })
        .collect();
    paths.sort_by_key(|path| path.to_string_lossy().to_lowercase());
    for path in paths {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let seats = sf_map::MapDocument::load(&path)
            .ok()
            .and_then(|doc| doc.views.lightmap)
            .and_then(|lightmap| lightmap.markers)
            .map(|markers| markers.groups.first().map_or(0, Vec::len))
            .unwrap_or(0);
        // A later map of the same stem replaces the earlier one (the game's own rule for a mod's
        // map over the install's, RACE-NEW).
        out.retain(|map: &TryMap| !map.stem.eq_ignore_ascii_case(&stem));
        out.push(TryMap {
            title: sf_ui::freegame::title_of_stem(&stem),
            stem,
            path,
            module: module.clone(),
            seats,
        });
    }
}

/// Write the try map: a copy of `request.source` whose human seat's marker group carries
/// `request.label`. Returns the bytes written (the caller's status line names the path).
pub fn write_try_map(request: &TryRequest) -> Result<usize, String> {
    let mut doc = sf_map::MapDocument::load(&request.source)
        .map_err(|e| format!("{}: {e}", request.source.display()))?;
    let markers: Vec<(u16, u16, u16)> = doc
        .views
        .lightmap
        .as_ref()
        .and_then(|lightmap| lightmap.markers.as_ref())
        .and_then(|markers| markers.groups.first())
        .map(|group| {
            group
                .iter()
                .map(|marker| (marker.x, marker.y, marker.label_id))
                .collect()
        })
        .unwrap_or_default();
    if markers.is_empty() {
        return Err(format!(
            "{} has no start marker in its human group",
            request.source.display()
        ));
    }
    let chunk = doc
        .chunks
        .iter_mut()
        .find(|chunk| chunk.base_id == 0x35)
        .ok_or_else(|| format!("{} has no start markers", request.source.display()))?;
    // The label sits right after the marker's two cell words (MAP-01-15's record; the same
    // rewrite the game's `races789` fixture does). Every marker of the human's group takes the
    // faction's label, so any start the player picks is the faction's.
    let mut patched = 0usize;
    for (x, y, label) in &markers {
        let mut needle = Vec::with_capacity(6);
        for word in [*x, *y, *label] {
            needle.extend_from_slice(&word.to_le_bytes());
        }
        let Some(at) = chunk.payload.windows(6).position(|bytes| bytes == needle) else {
            continue;
        };
        if let Some(slot) = chunk.payload.get_mut(at + 4..at + 6) {
            slot.copy_from_slice(&request.label.to_le_bytes());
            patched += 1;
        }
    }
    if patched == 0 {
        return Err(format!(
            "{}: none of the {} start markers was found in the map's overview data",
            request.source.display(),
            markers.len()
        ));
    }
    let bytes = doc.encode();
    if let Some(parent) = request.target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&request.target, &bytes)
        .map_err(|e| format!("{}: {e}", request.target.display()))?;
    Ok(bytes.len())
}

/// The try dialog, drawn outside the panels (a window inside a panel is clipped). Returns the
/// request when a button was pressed.
pub fn window(ctx: &egui::Context, state: &mut TryState, faction_name: &str) -> Option<TryRequest> {
    if !state.is_open() {
        return None;
    }
    let theme = style::theme(ctx);
    let mut close = false;
    let mut request = None;
    egui::Window::new("Try on a skirmish map")
        .collapsible(false)
        .resizable(false)
        .default_width(TRY_WIDTH)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (mark, _) =
                    ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    mark,
                    6.0,
                    egui::Color32::from_rgb(
                        state.look.colour[0],
                        state.look.colour[1],
                        state.look.colour[2],
                    ),
                );
                ui.painter().text(
                    mark.center(),
                    egui::Align2::CENTER_CENTER,
                    state.look.crest.icon().glyph(),
                    egui::FontId::proportional(18.0),
                    theme.on_accent,
                );
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{} on a free-game map", faction_name))
                            .strong()
                            .size(style::TITLE)
                            .color(theme.text),
                    );
                    ui.label(
                        egui::RichText::new(
                            "The editor writes a copy of the map with this faction in the human \
                             seat and starts the game on it, with the project mounted as the mod.",
                        )
                        .small()
                        .color(theme.mute),
                    );
                });
            });
            ui.add_space(style::SPACE_2);
            if let Some(error) = state.error.clone() {
                ui.colored_label(theme.error, error.as_str());
            }
            ui.label(
                egui::RichText::new(match state.selected.and_then(|at| state.maps.get(at)) {
                    Some(map) => {
                        format!("{} free-game maps · picked: {}", state.maps.len(), map.stem)
                    }
                    None => format!("{} free-game maps · none picked", state.maps.len()),
                })
                .small()
                .color(theme.dim),
            );
            let mut picked = state.selected;
            let reveal = std::mem::take(&mut state.reveal_pick);
            egui::ScrollArea::vertical()
                .id_salt("faction_try_maps")
                .max_height(240.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if state.maps.is_empty() {
                        ui.label(
                            egui::RichText::new(format!(
                                "No free-game maps in {}/{} or the project's own folder.",
                                state.install, FREE_GAME_FOLDER
                            ))
                            .small()
                            .color(theme.warn),
                        );
                    }
                    for (at, map) in state.maps.iter().enumerate() {
                        let label = format!(
                            "{}{} — {} start(s){}",
                            map.module
                                .as_ref()
                                .map_or_else(String::new, |id| format!("{id}: ")),
                            map.title,
                            map.seats,
                            if map.seats == 0 { " (no seat)" } else { "" }
                        );
                        let response = ui.add(
                            egui::Button::new(egui::RichText::new(label).color(
                                if map.seats == 0 {
                                    theme.mute
                                } else {
                                    theme.text
                                },
                            ))
                            .fill(if picked == Some(at) {
                                theme.accent_bg
                            } else {
                                theme.bg2
                            })
                            .stroke(egui::Stroke::new(
                                1.0,
                                if picked == Some(at) {
                                    theme.accent
                                } else {
                                    theme.line_strong
                                },
                            ))
                            .min_size(egui::vec2(ui.available_width(), 26.0)),
                        );
                        if reveal && picked == Some(at) {
                            response.scroll_to_me(Some(egui::Align::Center));
                        }
                        if response.clicked() && map.seats > 0 {
                            picked = Some(at);
                        }
                    }
                });
            state.selected = picked;
            ui.add_space(style::SPACE_2);
            let writable = state.project.is_some();
            if !writable {
                badge(
                    ui,
                    BadgeTone::Warn,
                    "save the project once: the try map is written into its folder",
                );
            }
            let ready = picked
                .and_then(|at| state.maps.get(at))
                .is_some_and(|map| map.seats > 0)
                && writable;
            ui.horizontal(|ui| {
                if widgets::button(
                    ui,
                    ButtonKind::Primary,
                    Some(Icon::Play),
                    "Write map and play",
                    ready,
                    if ready {
                        "write the copy into the project's map/lanfreegame and start the game"
                    } else {
                        "pick a map that has a seat and save the project first"
                    },
                )
                .clicked()
                {
                    match state.build_request(true) {
                        Ok(built) => request = Some(built),
                        Err(error) => state.error = Some(error),
                    }
                }
                if widgets::button(
                    ui,
                    ButtonKind::Ghost,
                    Some(Icon::Save),
                    "Write the map only",
                    ready,
                    "write the copy and leave the game alone (the map is then in the mod's list)",
                )
                .clicked()
                {
                    match state.build_request(false) {
                        Ok(built) => request = Some(built),
                        Err(error) => state.error = Some(error),
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        None,
                        "Close",
                        true,
                        "close the dialog",
                    )
                    .clicked()
                    {
                        close = true;
                    }
                });
            });
            if let Some((path, _)) = state.prepared.as_ref() {
                // The path has no spaces to break at: it ends in an ellipsis inside the dialog
                // (the hover text has it whole) instead of widening the window.
                ui.set_max_width(TRY_WIDTH);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "written: {FREE_GAME_FOLDER}/{}",
                            path.file_name()
                                .map_or_else(String::new, |name| name.to_string_lossy().into())
                        ))
                        .small()
                        .color(theme.ok),
                    )
                    .truncate(),
                )
                .on_hover_text(path.display().to_string());
            }
        });
    if close {
        state.close();
    }
    request
}

/// The Roster's unit library: the game's units that are not in this race. A double click (or a
/// click on the selected row) copies one in. Called after the roster every frame.
pub fn add_units(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    faction: &Faction,
    state: &mut TryState,
    notice: &mut Option<(bool, String)>,
) -> bool {
    let theme = style::theme(ui.ctx());
    let candidates = unit_candidates(doc, faction);
    let mut edited = false;
    ui.add_space(style::SPACE_1);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("Add a unit from the game")
                .small()
                .strong()
                .color(theme.mute),
        );
        badge(
            ui,
            BadgeTone::Neutral,
            &format!("{} not in this race", candidates.len()),
        );
        ui.label(
            egui::RichText::new("double-click a row to copy it into this race")
                .small()
                .color(theme.mute),
        );
    });
    let mut pick = state.unit_pick;
    library_list(ui, "faction_unit_library", |ui| {
        for (id, name) in candidates.iter().take(24) {
            let selected = pick == Some(*id);
            let response = ui
                .add(
                    egui::Button::new(egui::RichText::new(name).small().color(if selected {
                        theme.accent
                    } else {
                        theme.dim
                    }))
                    .fill(if selected { theme.accent_bg } else { theme.bg3 })
                    .stroke(egui::Stroke::new(1.0, theme.line_strong)),
                )
                .on_hover_text("copy this unit into this race (one History step)");
            let add = response.double_clicked() || (response.clicked() && selected);
            if add {
                match super::wizard::add_unit_from(doc, faction.race, *id, None) {
                    Ok(added) => {
                        let plan = if added.plan.is_some() {
                            "with a monument plan row"
                        } else {
                            "without a plan row (no template in the game)"
                        };
                        state.added = Some(added.unit);
                        *notice = Some((
                            false,
                            format!("{} (creature #{}, {plan})", added.step, added.creature),
                        ));
                        state.unit_pick = Some(added.unit);
                        edited = true;
                    }
                    Err(error) => *notice = Some((true, error)),
                }
            } else if response.clicked() {
                pick = Some(*id);
            }
        }
    });
    state.unit_pick = pick;
    edited
}

/// The Buildings tab's building library: the game's buildings that are not in this race. A double
/// click (or a click on the selected row) copies one in as a new root of the build tree; the
/// graph then selects it. Called after the graph every frame.
#[allow(clippy::too_many_arguments)]
pub fn add_buildings(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    faction: &Faction,
    tech: &mut TechState,
    state: &mut TryState,
    notice: &mut Option<(bool, String)>,
    artifacts: &mut Option<super::artifacts::ScriptArtifacts>,
    mod_dir: Option<&Path>,
) -> bool {
    let theme = style::theme(ui.ctx());
    let candidates = building_candidates(doc, faction);
    let mut edited = false;
    ui.add_space(style::SPACE_1);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("Add a building from the game")
                .small()
                .strong()
                .color(theme.mute),
        );
        badge(
            ui,
            BadgeTone::Neutral,
            &format!("{} not in this race", candidates.len()),
        );
        ui.label(
            egui::RichText::new("double-click adds")
                .small()
                .color(theme.mute),
        )
        .on_hover_text("the copy requires the building selected in the graph, if any");
    });
    let mut pick = state.building_pick;
    library_list(ui, "faction_building_library", |ui| {
        for (id, name) in candidates.iter().take(24) {
            let selected = pick == Some(*id);
            let response = ui
                .add(
                    egui::Button::new(egui::RichText::new(name).small().color(if selected {
                        theme.accent
                    } else {
                        theme.dim
                    }))
                    .fill(if selected { theme.accent_bg } else { theme.bg3 })
                    .stroke(egui::Stroke::new(1.0, theme.line_strong)),
                )
                .on_hover_text("copy this building into this race (one History step)");
            let add = response.double_clicked() || (response.clicked() && selected);
            if add {
                // A drop on a node of this race makes that node the prerequisite; a plain add is
                // a start root.
                let requires = tech.selected;
                match super::wizard::add_building_from(
                    doc,
                    faction.race,
                    *id,
                    requires.filter(|building| {
                        doc.value_of(BUILDINGS, i64::from(*building), "RaceID")
                            .and_then(|value| value.as_i64())
                            == Some(i64::from(faction.race))
                    }),
                    mod_dir,
                ) {
                    Ok(added) => {
                        tech.selected = Some(added.building);
                        tech.graph.fitted = None;
                        tech.graph.reveal = Some(added.building);
                        state.added = Some(added.building);
                        state.building_pick = Some(added.building);
                        let mut line = added.step.clone();
                        if let Some(warning) = added.warnings.first() {
                            line.push_str(&format!(" ({warning})"));
                        }
                        *notice = Some((false, line));
                        // The copied model and footprint are written on Save.
                        if let Some(previous) = artifacts.as_mut() {
                            previous.absorb(added.artifacts);
                        } else {
                            *artifacts = Some(added.artifacts);
                        }
                        edited = true;
                    }
                    Err(error) => *notice = Some((true, error)),
                }
            } else if response.clicked() {
                pick = Some(*id);
            }
        }
    });
    state.building_pick = pick;
    edited
}

/// A library's candidates: wrapped rows in a box that scrolls instead of running off the pane.
fn library_list(ui: &mut egui::Ui, id: &str, rows: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(LIBRARY_LIST)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_wrapped(rows);
        });
}

/// The units of the game a race does not have, by name.
pub fn unit_candidates(doc: &TableDoc, faction: &Faction) -> Vec<(u16, String)> {
    let own: std::collections::BTreeSet<u16> = faction.units.iter().map(|unit| unit.id).collect();
    doc.keys(UNITS)
        .into_iter()
        .filter(|key| !own.contains(&u16::try_from(*key).unwrap_or(0)))
        .filter_map(|key| {
            let id = u16::try_from(key).ok()?;
            let name = doc.display_name(UNITS, key);
            Some((
                id,
                if name.trim().is_empty() {
                    format!("#{id}")
                } else {
                    format!("{name} (#{id})")
                },
            ))
        })
        .collect()
}

/// The buildings of the game a race does not have, by name.
pub fn building_candidates(doc: &TableDoc, faction: &Faction) -> Vec<(u16, String)> {
    let own: std::collections::BTreeSet<u16> = faction
        .buildings
        .iter()
        .map(|building| building.id)
        .collect();
    doc.keys(BUILDINGS)
        .into_iter()
        .filter(|key| !own.contains(&u16::try_from(*key).unwrap_or(0)))
        .filter_map(|key| {
            let id = u16::try_from(key).ok()?;
            let name = doc.display_name(BUILDINGS, key);
            Some((
                id,
                if name.trim().is_empty() {
                    format!("#{id}")
                } else {
                    format!("{name} (#{id})")
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn free_maps() -> Option<PathBuf> {
        let install = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from)?;
        let folder = install.join(FREE_GAME_FOLDER);
        folder.is_dir().then_some(folder)
    }

    #[test]
    fn a_free_game_map_gets_the_factions_label_in_its_human_group() {
        let Some(folder) = free_maps() else {
            println!("skip: no install");
            return;
        };
        let Some(source) = std::fs::read_dir(&folder).ok().and_then(|read| {
            read.filter_map(Result::ok)
                .map(|entry| entry.path())
                .find(|path| {
                    path.extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("map"))
                })
        }) else {
            println!("skip: no map");
            return;
        };
        let dir = std::env::temp_dir().join(format!("faction_try_map_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let target = dir.join("test_try.map");
        let request = TryRequest {
            race: 7,
            label: 9007,
            source: source.clone(),
            target: target.clone(),
            stem: "test_try".to_string(),
            launch: false,
        };
        let written = write_try_map(&request).expect("the map is written");
        assert!(written > 0);
        let doc = sf_map::MapDocument::load(&target).unwrap();
        let markers = doc
            .views
            .lightmap
            .as_ref()
            .and_then(|l| l.markers.as_ref())
            .unwrap();
        let first = markers.groups.first().unwrap();
        assert!(!first.is_empty());
        assert!(
            first.iter().all(|marker| marker.label_id == 9007),
            "every human-group marker takes the label: {:?}",
            first.iter().map(|m| m.label_id).collect::<Vec<_>>()
        );
        // The rest of the map is unchanged: the same chunk count and bytes elsewhere.
        let before = sf_map::MapDocument::load(&source).unwrap();
        assert_eq!(before.chunks.len(), doc.chunks.len());
        for (old, new) in before.chunks.iter().zip(doc.chunks.iter()) {
            if old.base_id == 0x35 {
                continue;
            }
            assert_eq!(old.payload, new.payload, "chunk {}", old.base_id);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_target_stem_names_the_mod_and_the_race() {
        let mut state = TryState {
            open: true,
            race: 7,
            label: 9007,
            project: Some(PathBuf::from("C:/mods/demo")),
            module: Some("demo-mod".to_string()),
            maps: vec![TryMap {
                stem: "Coop_02_light".to_string(),
                title: "Coop 02 light".to_string(),
                path: PathBuf::from("C:/game/map/lanfreegame/Coop_02_light.map"),
                module: None,
                seats: 3,
            }],
            selected: Some(0),
            ..TryState::default()
        };
        let request = state.build_request(true).expect("a request");
        assert_eq!(request.stem, "demo-mod_Coop_02_light_try_r7");
        assert!(request.launch);
        assert_eq!(
            request.target,
            PathBuf::from("C:/mods/demo/map/lanfreegame/demo-mod_Coop_02_light_try_r7.map")
        );
        // A map with no seat is refused, not written with nothing to seat.
        state.maps[0].seats = 0;
        let error = state
            .build_request(false)
            .expect_err("a map without a seat is refused");
        assert!(error.contains("no start marker"), "{error}");
    }
}
