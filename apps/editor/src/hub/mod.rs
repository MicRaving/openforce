// SPDX-License-Identifier: GPL-3.0-or-later
//! The Project hub (UX-22): a project's home page, and the session it reopens to.
//!
//! The Project rail item used to be a form of five fields and the package panel. The hub gives
//! a modder the four things a project's home page answers:
//!
//! 1. **Overview** ([`census`]): the mod's name and version and what its folder holds, area by
//!    area - maps, units, spells, scripts, quests, assets - each count a click away from the
//!    editor that owns it.
//! 2. **Live check**: the one Problems list (map lint, the export validator, the quest and script
//!    checks, the faction rules), with each row's **Go** into its editor. Entering the hub runs
//!    the export validator once, so the page opens on the project's current state.
//! 3. **Play settings**: what the Play button starts (a map, the campaign, the free game), the
//!    map, the install and the language, stored in the project file
//!    ([`crate::project::PlaySettings`]).
//! 4. **Where the project was left**: the tab and the selected item, stored in the project file
//!    on Save and put back when the project reopens ([`crate::project::ProjectSession`]).
//!
//! The rules this module keeps: it draws from state the editors own (no second rule run, no
//! parallel Problems list) and its own state is only a cached census; every edit goes into the
//! project, which the one Save writes.

pub mod census;
pub mod seed;

use std::path::{Path, PathBuf};

use egui::RichText;

use crate::dbedit::details::KindTables;
use crate::project::{PlayTarget, Project};
use crate::sections::{Focus, Section, Tab};
use crate::ui::icons::Icon;
use crate::ui::problems::{Fix, Jump, Problems};
use crate::ui::style::{self, EMBER_FORGE};
use crate::ui::widgets::{self, BadgeTone, ButtonKind};

/// The most live-check rows the hub draws; the Problems dock lists every one.
pub const HUB_ROWS: usize = 12;

/// The hub's own state: the cached census of the project's folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HubState {
    /// The folder the census was read from, and the census.
    census: Option<(PathBuf, census::Census)>,
    /// Whether entering the hub has asked for the export validator once.
    checked_entry: bool,
}

impl HubState {
    /// Forget the cached census and the entry check: the project was saved or its folder changed.
    pub fn invalidate(&mut self) {
        self.census = None;
        self.checked_entry = false;
    }

    /// The Project tab was entered: the page runs the export validator once on this visit.
    pub fn enter(&mut self) {
        self.checked_entry = false;
    }

    /// The census the hub last drew, for a scripted probe.
    pub fn cached_census(&self) -> Option<&census::Census> {
        self.census.as_ref().map(|(_, census)| census)
    }

    /// The census of `dir`, read once and kept until [`HubState::invalidate`] or a folder change.
    fn census(&mut self, dir: Option<&Path>) -> census::Census {
        let key = dir.map(Path::to_path_buf);
        let stale = match (&self.census, &key) {
            (Some((seen, _)), Some(key)) => seen != key,
            (Some(_), None) => false,
            (None, _) => true,
        };
        if stale {
            let read = census::read(key.as_deref());
            self.census = Some((key.unwrap_or_default(), read));
        }
        match &self.census {
            Some((_, census)) => census.clone(),
            None => census::Census::default(),
        }
    }
}

/// What the hub page draws against.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    /// The project file, once saved.
    pub path: Option<&'a Path>,
    /// The project's folder (its mod).
    pub dir: Option<&'a Path>,
    /// The install the editor reads now.
    pub install: Option<&'a Path>,
    /// The language the editor reads texts in now.
    pub language: u8,
    /// The maps Play offers (the open map and the project's saved maps).
    pub choices: &'a [(String, PathBuf)],
    /// Whether edits wait for Save.
    pub dirty: bool,
    /// Whether the project file is on disk.
    pub saved: bool,
}

/// What the hub asked for this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Response {
    pub action: Option<Action>,
    /// The Play settings or the project's fields changed: the project is dirty.
    pub changed: bool,
    /// The install Play reads changed (the caller adopts it as the editor's folder when it reads).
    pub install_changed: bool,
    /// The language changed (the caller applies it to the one language setting).
    pub language_changed: bool,
    /// Entering the hub should run the export validator once (the caller runs Check mod).
    pub auto_check: bool,
    /// An edit is complete this frame: a click on an atomic control (target, map, language, the
    /// install's clear button) or the install field losing focus. The project History records
    /// the step then (EDAUD-06); typing alone waits for the field's commit.
    pub committed: bool,
}

/// What a click asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Open the editor that owns an area of the overview.
    Open(Tab),
    /// A Problems row's **Go**.
    Jump(Jump),
    /// A Problems row's **Fix**.
    Fix(Fix),
    /// Run the checks now.
    Check,
    /// Start the game as the Play settings say.
    Play,
}

/// Draw the hub. `problems` is the editor's one Problems list; `state` keeps the census.
pub fn show(
    ui: &mut egui::Ui,
    state: &mut HubState,
    project: &mut Project,
    problems: &Problems,
    view: &View<'_>,
) -> Response {
    let mut response = Response::default();
    let census = state.census(view.dir);
    // The page opens on the project's current state: the export validator runs once per entry,
    // when there is something saved to read and nothing waiting for Save.
    if !state.checked_entry {
        state.checked_entry = true;
        response.auto_check = view.saved && !view.dirty;
    }
    header(ui, project, view);
    ui.add_space(style::SPACE_3);
    overview(ui, &census, &mut response);
    ui.add_space(style::SPACE_3);
    live_check(ui, problems, view, &census, &mut response);
    ui.add_space(style::SPACE_3);
    play_settings(ui, project, view, &mut response);
    response
}

/// The page's first line: the mod's name, its id and version, and the file state.
fn header(ui: &mut egui::Ui, project: &Project, view: &View<'_>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Project").strong().size(style::TITLE));
        ui.add_space(style::SPACE_2);
        ui.label(
            RichText::new(project.display_name.as_str())
                .strong()
                .size(style::HEADING),
        );
        widgets::badge(ui, BadgeTone::Neutral, &format!("v{}", project.version));
        if view.dirty {
            widgets::badge(ui, BadgeTone::Warn, "unsaved edits");
        } else if view.saved {
            widgets::badge(ui, BadgeTone::Ok, "saved");
        } else {
            widgets::badge(ui, BadgeTone::Neutral, "not saved yet");
        }
    });
    ui.label(
        RichText::new(format!("{}  ·  {}", project.mod_id, folder_line(view)))
            .small()
            .color(EMBER_FORGE.mute),
    );
}

/// The folder line under the name, with the checkout left out of a folder under it so the line
/// reads the same in every worktree (`crate::ui::paths::display`).
fn folder_line(view: &View<'_>) -> String {
    match view.dir {
        Some(dir) => crate::ui::paths::display(dir),
        None => "no folder yet: the first Save asks for it".to_string(),
    }
}

/// The overview: what the mod contains, area by area, each row a click into its editor.
fn overview(ui: &mut egui::Ui, census: &census::Census, response: &mut Response) {
    card(ui, "What this mod contains", |ui| {
        ui.label(
            RichText::new(
                "Counted from the project's folder. A click opens the editor that owns the area.",
            )
            .small()
            .color(EMBER_FORGE.mute),
        );
        ui.add_space(style::SPACE_2);
        egui::Grid::new("hub-census")
            .num_columns(4)
            .spacing([style::SPACE_3, style::SPACE_1])
            .show(ui, |ui| {
                for area in census.areas() {
                    ui.label(area.icon.rich(style::ICON, EMBER_FORGE.dim));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(area.label).strong());
                        ui.label(RichText::new(area.count.to_string()).monospace().color(
                            if area.count == 0 {
                                EMBER_FORGE.mute
                            } else {
                                EMBER_FORGE.text
                            },
                        ));
                    });
                    ui.label(RichText::new(area.hint).small().color(EMBER_FORGE.mute));
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        Some(Icon::ChevronRight),
                        "Open",
                        true,
                        &format!("Open {} in the {} editor", area.label, area.tab.title()),
                    )
                    .clicked()
                    {
                        response.action = Some(Action::Open(area.tab));
                    }
                    ui.end_row();
                }
            });
        if !census.notes.is_empty() {
            ui.add_space(style::SPACE_2);
            ui.label(
                RichText::new(format!(
                    "{} file{} could not be counted:",
                    census.notes.len(),
                    crate::ui::widgets::plural_suffix(census.notes.len())
                ))
                .small()
                .color(EMBER_FORGE.warn),
            );
            for note in census.notes.iter().take(4) {
                ui.label(RichText::new(note).small().color(EMBER_FORGE.warn));
            }
        }
    });
}

/// The live check: the one Problems list, with a jump per row.
fn live_check(
    ui: &mut egui::Ui,
    problems: &Problems,
    view: &View<'_>,
    census: &census::Census,
    response: &mut Response,
) {
    card(ui, "Live check", |ui| {
        let counts = problems.counts();
        ui.horizontal(|ui| {
            if counts.errors > 0 {
                widgets::badge(
                    ui,
                    BadgeTone::Error,
                    &format!(
                        "{} error{}",
                        counts.errors,
                        crate::ui::widgets::plural_suffix(counts.errors)
                    ),
                );
            }
            if counts.warnings > 0 {
                widgets::badge(
                    ui,
                    BadgeTone::Warn,
                    &format!(
                        "{} warning{}",
                        counts.warnings,
                        crate::ui::widgets::plural_suffix(counts.warnings)
                    ),
                );
            }
            if counts.infos > 0 {
                widgets::badge(
                    ui,
                    BadgeTone::Neutral,
                    &format!(
                        "{} note{}",
                        counts.infos,
                        crate::ui::widgets::plural_suffix(counts.infos)
                    ),
                );
            }
            if counts.errors == 0 && counts.warnings == 0 && counts.infos == 0 {
                widgets::badge(
                    ui,
                    if problems.any_checked() {
                        BadgeTone::Ok
                    } else {
                        BadgeTone::Neutral
                    },
                    if problems.any_checked() {
                        "no problems"
                    } else {
                        "not checked yet"
                    },
                );
            }
            if widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::Check),
                "Check the mod now",
                view.dir.is_some(),
                if view.dir.is_some() {
                    "Check the project's files, scripts, maps and mod conflicts (Check mod)"
                } else {
                    "Save the project first: the checks read its files"
                },
            )
            .clicked()
            {
                response.action = Some(Action::Check);
            }
        });
        ui.label(
            RichText::new(if view.dirty {
                "These are the saved files' findings; save to check the edits as well."
            } else {
                "The map lint, the export check, the script and quest checks and the faction rules, live."
            })
            .small()
            .color(EMBER_FORGE.mute),
        );
        ui.add_space(style::SPACE_2);
        let rows = problems.rows();
        if rows.is_empty() {
            ui.label(
                RichText::new(if problems.any_checked() {
                    "No problems: every check that ran found nothing to fix."
                } else {
                    "Nothing has been checked yet. Press Check the mod now."
                })
                .color(if problems.any_checked() {
                    EMBER_FORGE.ok
                } else {
                    EMBER_FORGE.dim
                }),
            );
            if census.is_empty() && view.saved {
                ui.label(
                    RichText::new(
                        "The mod's folder holds no content yet: start with a map or a table row.",
                    )
                    .small()
                    .color(EMBER_FORGE.mute),
                );
            }
            return;
        }
        for problem in rows.iter().take(HUB_ROWS) {
            ui.horizontal(|ui| {
                widgets::badge(ui, problem.severity.tone(), problem.severity.label());
                ui.label(
                    RichText::new(format!("{}  ·  {}", problem.source.id(), problem.place))
                        .monospace()
                        .small()
                        .color(EMBER_FORGE.mute),
                );
                let message = ui.add(
                    egui::Label::new(RichText::new(problem.message.as_str()))
                        .truncate()
                        .sense(egui::Sense::hover()),
                );
                message.on_hover_text(problem.message.as_str());
                if let Some(jump) = &problem.jump {
                    let hint = jump.hint();
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        Some(Icon::ChevronRight),
                        "Go",
                        true,
                        &hint,
                    )
                    .clicked()
                    {
                        response.action = Some(Action::Jump(jump.clone()));
                    }
                }
                if let Some(fix) = &problem.fix {
                    let hint = fix.hint();
                    if widgets::button(ui, ButtonKind::Ghost, Some(Icon::Hammer), "Fix", true, hint)
                        .clicked()
                    {
                        response.action = Some(Action::Fix(fix.clone()));
                    }
                }
            });
        }
        if let Some(rest) = rows.len().checked_sub(HUB_ROWS).filter(|rest| *rest > 0) {
            ui.label(
                RichText::new(format!(
                    "{rest} more finding{} are in the Problems dock below.",
                    crate::ui::widgets::plural_suffix(rest)
                ))
                .small()
                .color(EMBER_FORGE.mute),
            );
        }
    });
}

/// The Play settings: a map, the campaign or the free game, the map, the install and the
/// language, all stored in the project file.
fn play_settings(
    ui: &mut egui::Ui,
    project: &mut Project,
    view: &View<'_>,
    response: &mut Response,
) {
    card(ui, "Play", |ui| {
        ui.label(
            RichText::new("What the Play button starts. Kept in the project file (Ctrl+S).")
                .small()
                .color(EMBER_FORGE.mute),
        );
        ui.add_space(style::SPACE_2);
        let mut target = project.play.target;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Start").strong());
            if widgets::segmented(ui, &mut target, &PlayTarget::ALL, |target| {
                target.label().to_string()
            })
            .is_some()
                && target != project.play.target
            {
                project.play.target = target;
                response.changed = true;
                response.committed = true;
            }
        });
        if project.play.target == PlayTarget::Map {
            let mut chosen: Option<PathBuf> = project.play.map_path(view.path);
            let before = chosen.clone();
            let selected_text = match &chosen {
                Some(path) => path
                    .strip_prefix(view.dir.unwrap_or(Path::new("")))
                    .map(|path| path.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| path.display().to_string()),
                None => "The map that is open".to_string(),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("Map").strong());
                egui::ComboBox::from_id_salt("hub-play-map")
                    .selected_text(selected_text)
                    .width(340.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(chosen.is_none(), "The map that is open")
                            .clicked()
                        {
                            chosen = None;
                        }
                        for (label, path) in view.choices {
                            let selected = chosen.as_ref() == Some(path);
                            let text = format!(
                                "{label}  ·  {}",
                                path.strip_prefix(view.dir.unwrap_or(Path::new("")))
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_else(|_| path.display().to_string())
                            );
                            if ui.selectable_label(selected, text).clicked() {
                                chosen = Some(path.clone());
                            }
                        }
                    });
            });
            if chosen != before {
                project.play.set_map(chosen.as_deref(), view.dir);
                response.changed = true;
                response.committed = true;
            }
        } else {
            ui.label(
                RichText::new(match project.play.target {
                    PlayTarget::Campaign => {
                        "Play starts the game at its campaign menu, with this mod mounted."
                    }
                    PlayTarget::FreeGame => {
                        "Play starts the game at its free game menu, with this mod mounted."
                    }
                    PlayTarget::Map => "",
                })
                .small()
                .color(EMBER_FORGE.mute),
            );
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Install").strong());
            let mut install = project.play.install.clone();
            if ui
                .add(
                    widgets::line_edit(&mut install)
                        .desired_width(360.0)
                        .hint_text("the editor's game folder"),
                )
                .on_hover_text(
                    "The SpellForce folder this project is played and read with; empty means the \
                     editor's own folder",
                )
                .changed()
            {
                project.play.install = install;
                response.changed = true;
                response.install_changed = true;
            }
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                Some(Icon::Folder),
                "Use the editor's",
                !project.play.install.is_empty(),
                "Forget the project's own folder and read the editor's game folder",
            )
            .clicked()
            {
                project.play.install.clear();
                response.changed = true;
                response.install_changed = true;
                response.committed = true;
            }
        });
        let install_text = match view.install {
            Some(path) if project.play.install.trim().is_empty() => {
                format!("The editor's: {}", path.display())
            }
            Some(_) => "The project's own folder above; it must hold GameData.cff.".to_string(),
            None => "No game folder is known yet (Settings).".to_string(),
        };
        ui.label(RichText::new(install_text).small().color(EMBER_FORGE.mute));
        ui.horizontal(|ui| {
            ui.label(RichText::new("Language").strong());
            let mut language = project.play.language.unwrap_or(view.language);
            egui::ComboBox::from_id_salt("hub-play-language")
                .selected_text(crate::ui::language_name(usize::from(language)))
                .show_ui(ui, |ui| {
                    for candidate in 0..=4u8 {
                        if ui
                            .selectable_label(
                                candidate == language,
                                crate::ui::language_name(usize::from(candidate)),
                            )
                            .clicked()
                        {
                            language = candidate;
                        }
                    }
                });
            if Some(language) != project.play.language {
                project.play.language = Some(language);
                response.changed = true;
                response.language_changed = true;
                response.committed = true;
            }
            ui.label(
                RichText::new("the language this project's texts are read and written in")
                    .small()
                    .color(EMBER_FORGE.mute),
            );
        });
        ui.add_space(style::SPACE_2);
        ui.horizontal(|ui| {
            if widgets::button(
                ui,
                ButtonKind::Primary,
                Some(Icon::Play),
                "Play now",
                view.dir.is_some(),
                if view.dir.is_some() {
                    "Save everything, then start the game as these settings say"
                } else {
                    "Save the project first"
                },
            )
            .clicked()
            {
                response.action = Some(Action::Play);
            }
            ui.label(
                RichText::new(format!("Play starts {}.", project.play.summary()))
                    .small()
                    .color(EMBER_FORGE.dim),
            );
        });
    });
}

/// A card: the mockup's card fill, its edge and a heading.
fn card<R>(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(EMBER_FORGE.bg2)
        .stroke(egui::Stroke::new(1.0, EMBER_FORGE.line))
        .corner_radius(egui::CornerRadius::same(style::RADIUS_LARGE))
        .inner_margin(egui::Margin::same(style::SPACE_3 as i8))
        .show(ui, |ui| {
            ui.label(RichText::new(title).strong().size(style::HEADING));
            ui.add_space(style::SPACE_1);
            body(ui)
        })
        .inner
}

impl crate::app::Editor {
    /// The selected item of the tab on show, as the project file keeps it
    /// (`row:2024:12`, `quest:1:1200`, `spell:2100`, `race:3`, `script:script/p1/Ai.lua`,
    /// `asset:texture/pic.dds`); empty when the tab has no selection.
    pub fn selection_key(&self) -> String {
        match self.tab {
            Tab::Data | Tab::Factions => {
                if self.tab == Tab::Factions {
                    if let Some(race) = self.faction.race {
                        return format!("race:{race}");
                    }
                }
                let (kind, id) = self.data.selection();
                id.map(|id| format!("row:{}:{id}", kind.chunk()))
                    .unwrap_or_default()
            }
            Tab::Spells => self
                .data
                .spells()
                .selected_line()
                .map(|id| format!("spell:{id}"))
                .unwrap_or_default(),
            Tab::Campaign => {
                let platform = self.campaign.quest_ui.book.platform;
                self.campaign
                    .quest_ui
                    .selected
                    .map(|id| format!("quest:{platform}:{id}"))
                    .unwrap_or_default()
            }
            Tab::Scripts => self
                .script
                .buffer
                .path()
                .map(|path| {
                    let rel = self
                        .project_dir()
                        .and_then(|dir| path.strip_prefix(dir).ok().map(Path::to_path_buf))
                        .unwrap_or_else(|| path.to_path_buf());
                    format!("script:{}", rel.to_string_lossy().replace('\\', "/"))
                })
                .unwrap_or_default(),
            Tab::Assets => self
                .assets
                .selected()
                .map(|asset| format!("asset:{}", asset.name))
                .unwrap_or_default(),
            _ => String::new(),
        }
    }

    /// Write the tab and the selected item into the project (no Save: the next Save writes it).
    pub fn record_project_session(&mut self) {
        let next = crate::project::ProjectSession {
            tab: self.tab.id().to_string(),
            selection: self.selection_key(),
        };
        if self.project.session != next {
            self.project.session = next;
            self.project_session_dirty = true;
        }
    }

    /// Put the project's stored tab and selected item back (called when the project opens).
    pub fn apply_project_session(&mut self) {
        let session = self.project.session.clone();
        if let Some(tab) = Tab::from_id(&session.tab) {
            self.tab = tab;
            self.section = Section::of_tab(tab);
            self.entered = None;
            self.start_open = false;
            self.pending_focus = Some(Focus::None);
        }
        self.selection_read = false;
        self.pending_selection = (!session.selection.is_empty()).then_some(session.selection);
    }

    /// Apply the pending selection once its tab's data is loaded (called from `prepare_tab`).
    pub fn apply_pending_selection(&mut self) {
        let Some(key) = self.pending_selection.clone() else {
            return;
        };
        // Game data loads its database on entry; the row is applied on the next frame.
        if self.tab == Tab::Data && self.data.dbedit.doc.is_none() && self.install_dir().is_some() {
            return;
        }
        if self.selection_waits(&key) {
            return;
        }
        self.pending_selection = None;
        self.selection_read = false;
        match self.restore_selection_key(&key) {
            Ok(()) => self.record_project_session(),
            Err(why) => {
                self.notice = Some(crate::app::Notice::Info(format!(
                    "The project's last item: {why}"
                )))
            }
        }
    }

    /// Whether the saved item's tab still reads its data off the UI thread (EDAUD-46). The first
    /// call shows the tab and starts the read; a user who leaves the tab meanwhile drops the
    /// restore, and a read that ends without data lets the restore say what is missing.
    fn selection_waits(&mut self, key: &str) -> bool {
        let tab = match key.split_once(':') {
            Some(("quest", _)) if !self.campaign.is_loaded() => Tab::Campaign,
            Some(("spell", _)) if self.data.dbedit.doc.is_none() => Tab::Spells,
            Some(("race", _)) if self.data.dbedit.doc.is_none() => Tab::Factions,
            _ => return false,
        };
        let Some(install) = self.install_dir() else {
            return false;
        };
        if self.selection_read {
            if self.tab != tab {
                self.pending_selection = None;
                self.selection_read = false;
                return true;
            }
        } else {
            self.selection_read = true;
            // Entering the tab must not come back here with the same item.
            let pending = self.pending_selection.take();
            self.select_tab(tab);
            self.prepare_tab();
            self.pending_selection = pending;
            if tab == Tab::Campaign && self.campaign.load_job().is_none() {
                self.campaign.load(&install);
            }
        }
        if tab == Tab::Campaign {
            self.campaign.load_job().is_some()
        } else {
            self.data.load_job().is_some()
        }
    }

    /// Open the place a session key names. The words are [`Editor::selection_key`]'s.
    pub fn restore_selection_key(&mut self, key: &str) -> Result<(), String> {
        let (owner, rest) = key
            .split_once(':')
            .ok_or_else(|| format!("'{key}' is not a saved selection"))?;
        match owner {
            "row" => {
                let (chunk, row) = rest
                    .split_once(':')
                    .ok_or_else(|| format!("'{key}' is not row:<chunk>:<key>"))?;
                let chunk: u16 = chunk
                    .parse()
                    .map_err(|_| format!("'{chunk}' is not a table"))?;
                let row: i64 = row.parse().map_err(|_| format!("'{row}' is not a row"))?;
                self.go_to_problem(&Jump::Row { chunk, key: row });
                Ok(())
            }
            "quest" => {
                let (platform, id) = rest
                    .split_once(':')
                    .ok_or_else(|| format!("'{key}' is not quest:<platform>:<id>"))?;
                let platform: u32 = platform
                    .parse()
                    .map_err(|_| format!("'{platform}' is not a campaign"))?;
                let id: u32 = id.parse().map_err(|_| format!("'{id}' is not a quest"))?;
                self.select_tab(Tab::Campaign);
                self.prepare_tab();
                // The campaign's books are read by now (`selection_waits`), or will not come.
                if !self.campaign.is_loaded() {
                    return Err("the campaign did not load".to_string());
                }
                if self.campaign.go_to_quest(platform, id) {
                    Ok(())
                } else {
                    Err(format!("quest {id} is not in campaign {platform}'s book"))
                }
            }
            "spell" => {
                let id: u16 = rest
                    .parse()
                    .map_err(|_| format!("'{rest}' is not a spell"))?;
                self.select_tab(Tab::Spells);
                self.prepare_tab();
                self.data.spells_mut().select_line(id)?;
                Ok(())
            }
            "race" => {
                let race: u8 = rest
                    .parse()
                    .map_err(|_| format!("'{rest}' is not a race"))?;
                self.select_tab(Tab::Factions);
                self.prepare_tab();
                let revision = self.data.dbedit.revision();
                if let Some(doc) = self.data.dbedit.doc.as_ref() {
                    self.faction.ensure_selection(doc, revision);
                }
                self.faction.select_race(race);
                Ok(())
            }
            "script" => {
                let path = match self.project_dir() {
                    Some(dir) => dir.join(rest),
                    None => PathBuf::from(rest),
                };
                self.select_tab(Tab::Scripts);
                self.prepare_tab();
                if self.script.open(&path) {
                    Ok(())
                } else {
                    Err(format!("{} is not there any more", path.display()))
                }
            }
            "asset" => {
                self.select_tab(Tab::Assets);
                self.prepare_tab();
                let install = self.install_dir();
                let dir = self.project_dir();
                self.media
                    .ensure_library(install.as_deref(), dir.as_deref());
                self.assets.ensure_catalogue(
                    install.as_deref(),
                    dir.as_deref(),
                    self.media.library(),
                );
                if self.assets.select_path(Path::new(rest)) {
                    Ok(())
                } else {
                    Err(format!("{rest} is not in the assets list any more"))
                }
            }
            other => Err(format!("'{other}' is not a saved selection kind")),
        }
    }

    /// The census for the status line and a scripted probe: the cached one, else a fresh read.
    pub fn hub_census_probe(&self) -> census::Census {
        match self.hub.cached_census() {
            Some(census) => census.clone(),
            None => census::read(self.project_dir().as_deref()),
        }
    }

    /// One `hub:` scripted step: `refresh`, `check`, `target=map|campaign|free-game`, `map=PATH`
    /// (or `map=open`), `install=PATH`, `language=N`.
    pub fn hub_step(&mut self, text: &str) -> Result<(), String> {
        let (verb, rest) = text.split_once('=').unwrap_or((text, ""));
        let value = rest.trim();
        self.select_tab(Tab::ModSettings);
        match verb.trim().to_ascii_lowercase().as_str() {
            "refresh" => {
                self.hub.invalidate();
                Ok(())
            }
            "check" => {
                self.act(crate::app::Action::CheckMod);
                Ok(())
            }
            "target" => {
                let target = PlayTarget::from_name(value)
                    .ok_or_else(|| format!("'{value}' is not map, campaign or free-game"))?;
                self.project.play.target = target;
                self.dirty = true;
                Ok(())
            }
            "map" => {
                let folder = self.project_dir();
                if value.is_empty() || value.eq_ignore_ascii_case("open") {
                    self.project.play.set_map(None, folder.as_deref());
                } else {
                    let typed = PathBuf::from(value);
                    let path = match &folder {
                        Some(dir) if !typed.is_absolute() => dir.join(typed),
                        _ => typed,
                    };
                    self.project.play.set_map(Some(&path), folder.as_deref());
                }
                self.dirty = true;
                Ok(())
            }
            "install" => {
                self.project.play.install = if value.is_empty() {
                    String::new()
                } else {
                    value.to_string()
                };
                self.dirty = true;
                Ok(())
            }
            "language" => {
                let language: u8 = value
                    .parse()
                    .map_err(|_| format!("'{value}' is not a language index"))?;
                if language > 4 {
                    return Err(format!("language {language} is not 0 to 4"));
                }
                self.project.play.language = Some(language);
                self.settings.language = language;
                self.apply_language();
                self.dirty = true;
                Ok(())
            }
            other => Err(format!(
                "no hub step '{other}' (refresh, check, target, map, install, language)"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Editor;

    #[test]
    fn the_census_is_read_once_and_invalidated() {
        let dir = std::env::temp_dir().join(format!("openforce-hub-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("maps")).expect("folder");
        let mut state = HubState::default();
        let census = state.census(Some(&dir));
        assert_eq!(census.maps, 0);
        assert!(state.cached_census().is_some());
        std::fs::write(dir.join("maps/a.map"), crate::hub::seed::sample_map(32, 0)).expect("map");
        assert_eq!(state.census(Some(&dir)).maps, 0, "the cache holds");
        state.invalidate();
        assert_eq!(state.census(Some(&dir)).maps, 1, "a fresh read finds it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_selection_key_names_the_tab_and_the_item() {
        fn editor_with(tab: Tab) -> Editor {
            let mut editor = Editor::new();
            editor.tab = tab;
            editor.start_open = false;
            editor
        }
        // The faction editor: the race on show.
        let mut editor = editor_with(Tab::Factions);
        editor.faction.select_race(3);
        assert_eq!(editor.selection_key(), "race:3");
        // The script editor: the open file, relative to the mod folder.
        let mut editor = editor_with(Tab::Scripts);
        editor.project = Project::new();
        editor.path = Some(
            std::env::temp_dir()
                .join("openforce-hub-session")
                .join("demo.sfedit"),
        );
        let dir = std::env::temp_dir().join("openforce-hub-session");
        let _ = std::fs::create_dir_all(dir.join("script/p1"));
        let file = dir.join("script/p1/Ai.lua");
        std::fs::write(&file, b"-- ai\n").expect("script");
        let _ = editor.script.open(&file);
        assert_eq!(editor.selection_key(), "script:script/p1/Ai.lua");
        let _ = std::fs::remove_dir_all(&dir);
        // A tab without a selection answers nothing.
        let editor = editor_with(Tab::Map);
        assert!(editor.selection_key().is_empty());
    }

    #[test]
    fn a_tab_change_writes_the_session_into_the_project_file() {
        let dir = std::env::temp_dir().join(format!(
            "openforce-hub-session-write-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("folder");
        let path = dir.join("demo.sfedit");
        Project::new().save(&path).expect("a project file");
        let mut editor = Editor::new();
        editor.start_open = false;
        editor.project = Project::load(&path).expect("read back");
        editor.path = Some(path.clone());
        editor.dirty = false;
        editor.select_tab(Tab::Data);
        assert!(
            editor.project_session_dirty,
            "the tab change is bookkeeping"
        );
        editor.persist_settings();
        let back = Project::load(&path).expect("read again");
        assert_eq!(back.session.tab, "data");
        assert!(!editor.dirty, "a tab switch is not a mod edit");
        assert!(!editor.project_session_dirty, "written once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_project_session_round_trips_through_the_key() {
        let mut editor = Editor::new();
        editor.start_open = false;
        editor.tab = Tab::Factions;
        editor.faction.select_race(3);
        editor.record_project_session();
        assert_eq!(editor.project.session.tab, "factions");
        assert_eq!(editor.project.session.selection, "race:3");
        // A fresh project has no session: applying it changes nothing.
        let mut fresh = Editor::new();
        fresh.start_open = false;
        fresh.apply_project_session();
        assert_eq!(fresh.tab, Tab::Map);
    }
}
