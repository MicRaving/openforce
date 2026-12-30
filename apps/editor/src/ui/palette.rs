// SPDX-License-Identifier: GPL-3.0-or-later
//! The command palette (Ctrl+K) and Go to anything (Ctrl+P), one window with two modes.
//!
//! Owner's design (2026-11-25, `target/editorux12/mockups/shell.html` and `REPORT.md` §5.1):
//! one **command palette** over the [`crate::ui::commands`] registry, and **Go to anything** for
//! maps, tables, rows, scripts and factions; each row carries the icon of what it opens, the
//! place it belongs to, and its key. The window is content over state it is handed: the shell
//! (`crate::app`) gathers the [`Corpus`] (what the open editors and the install offer this run)
//! and carries out the [`Answer`]; this module filters, ranks, draws and returns the answer.
//!
//! # What Go to anything searches
//!
//! | group | source | picking it |
//! |---|---|---|
//! | Go to | the rail's sections (`crate::sections::Section`) | opens the section |
//! | Tables | the catalogue's kinds (`crate::catalog::Kind`) | opens Game data on that kind |
//! | Unit, Building, Item, Object, Spell, Race | the named rows of the player-facing tables (`dbedit::simple::SEARCHED`) | opens the row in Game data (a race in Factions; a spell in Spells) |
//! | Factions | the race rows (chunk 2022) by their name | opens the faction |
//! | Quests | the campaign editor's quest books, by quest name | opens the quest on its map |
//! | Maps | every `.map` under the install and the mod folder | opens the map |
//! | Scripts | the script editor's list (mod first, then the install's read-only copies) | opens the script |
//! | Effects | the mod's `object/*.lua` effects, by name | opens the effect in the Effects editor |
//! | Cutscenes | the cutscene scripts under the install's Lua text | opens the script and its first scene |
//! | Assets | the Assets hub's catalogue, by file name | opens the hub on the asset |
//! | NPCs | the platform dialog scripts, `n<NPC>.lua` | opens the NPC's dialog tree |
//! | Texts | the text table (2016), by text id | shows the row in Game data |
//! | Spell lines | the spell-line table (2054), by name | selects the line in Spells |
//!
//! Ranking is: exact name, then prefix, then a word inside the name, then a word inside its
//! group, then the search words — the order a user expects from a "go to" field, and stable for
//! equal scores so the same query always lists the same rows.

use std::path::PathBuf;

use egui::Key;

use crate::catalog::Kind;
use crate::sections::Section;
use crate::ui::commands::{self, Command};
use crate::ui::icons::Icon;
use crate::ui::shortcuts::Bindings;
use crate::ui::style::{self, EMBER_FORGE};

/// How many rows the window shows at most.
pub const LIMIT: usize = 12;

/// The two things the window can be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The command registry (Ctrl+K).
    #[default]
    Commands,
    /// Maps, tables, rows, scripts and factions (Ctrl+P).
    GoTo,
}

impl Mode {
    /// The word in the window's header.
    pub fn title(self) -> &'static str {
        match self {
            Mode::Commands => "Commands",
            Mode::GoTo => "Everything",
        }
    }

    /// What the empty field says.
    pub fn hint(self) -> &'static str {
        match self {
            Mode::Commands => "Type a command…",
            Mode::GoTo => "Type a map, quest, table, row, script, effect, cutscene, asset, NPC, text or spell line…",
        }
    }
}

/// Where a pick takes the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A command of the registry, by its stable id.
    Command(&'static str),
    /// A rail section.
    Section(Section),
    /// A map file to open.
    Map(PathBuf),
    /// One catalogue kind's table in Game data.
    Table(Kind),
    /// One row of a catalogue table, by its key.
    Row { kind: Kind, key: i64 },
    /// A race, opened in the Factions view.
    Race(u8),
    /// A quest of one platform's book, opened in the Campaign editor (UX-18).
    Quest { platform: u32, id: u32 },
    /// A script file to open in the script editor.
    Script(PathBuf),
    /// One of the mod's effects, opened in the Effects editor.
    Effect(String),
    /// A cutscene script (`script/p<platform>/<name>`), opened in the Cutscenes editor.
    Cutscene { platform: u32, name: String },
    /// One asset of the Assets hub, by its catalogue name.
    Asset(String),
    /// An NPC's dialog tree, opened in the Campaign editor.
    Npc(u32),
    /// One row of the text table (2016), shown in Game data.
    Text(u16),
    /// One spell line (2054), selected in the Spells editor.
    SpellLine(u16),
}

impl Target {
    /// A stable word for the status line and a script step's report.
    pub fn word(&self) -> String {
        match self {
            Target::Command(id) => format!("command {id}"),
            Target::Section(section) => section.title().to_string(),
            Target::Map(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            Target::Table(kind) => kind.title().to_string(),
            Target::Row { kind, key } => format!("{} {key}", kind.singular()),
            Target::Race(race) => format!("faction {race}"),
            Target::Quest { platform, id } => format!("quest {id} of platform {platform}"),
            Target::Script(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            Target::Effect(name) => format!("effect {name}"),
            Target::Cutscene { platform, name } => {
                format!("cutscene {name} of platform {platform}")
            }
            Target::Asset(name) => format!("asset {name}"),
            Target::Npc(npc) => format!("NPC {npc}"),
            Target::Text(id) => format!("text {id}"),
            Target::SpellLine(id) => format!("spell line {id}"),
        }
    }
}

/// One row the window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub icon: Icon,
    pub label: String,
    /// The line under the label: the group the hit belongs to.
    pub group: String,
    /// The key that runs it, when it has one.
    pub chord: Option<String>,
    pub target: Target,
}

/// What Go to anything can reach this run, gathered by the shell when the data changes.
#[derive(Clone, Debug, Default)]
pub struct Corpus {
    /// Map label (the file stem) and path.
    pub maps: Vec<(String, PathBuf)>,
    /// Script label (its path under the scripts root) and path.
    pub scripts: Vec<(String, PathBuf)>,
    /// Race name and id (chunk 2022).
    pub factions: Vec<(String, u8)>,
    /// Quest name, its map's platform and its id: the campaign books the editor holds (UX-18).
    pub quests: Vec<(String, u32, u32)>,
    /// Catalogue kind, row key and display name.
    pub rows: Vec<(Kind, i64, String)>,
    /// The mod's effects, by name.
    pub effects: Vec<String>,
    /// Platform and script name of each cutscene script.
    pub cutscenes: Vec<(u32, String)>,
    /// The Assets hub's catalogue names.
    pub assets: Vec<String>,
    /// NPC id and its word.
    pub npcs: Vec<(u32, String)>,
    /// Text id and the first words of its text.
    pub texts: Vec<(u16, String)>,
    /// Spell line id and its name.
    pub spell_lines: Vec<(u16, String)>,
}

/// The palette's state.
#[derive(Clone, Debug, Default)]
pub struct Palette {
    pub open: bool,
    pub mode: Mode,
    pub query: String,
    /// The row the arrows are on.
    pub active: usize,
    /// Whether the field still needs the keyboard (set when the window opens).
    wants_focus: bool,
}

impl Palette {
    /// Open the window in a mode, with a fresh query.
    pub fn open(&mut self, mode: Mode) {
        self.open = true;
        self.mode = mode;
        self.query.clear();
        self.active = 0;
        self.wants_focus = true;
    }

    /// Close the window.
    pub fn close(&mut self) {
        self.open = false;
        self.wants_focus = false;
    }

    /// Move the highlighted row by `delta`, clamped to the rows shown.
    pub fn move_active(&mut self, delta: isize, shown: usize) {
        if shown == 0 {
            self.active = 0;
            return;
        }
        let last = shown - 1;
        let next = if delta < 0 {
            self.active.saturating_sub(delta.unsigned_abs())
        } else {
            self.active.saturating_add(delta.unsigned_abs())
        };
        self.active = next.min(last);
    }
}

/// What the window asks the shell to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Run a command of the registry.
    Run(&'static str),
    /// Go to something the corpus or the sections name.
    Go(Target),
    /// Close the window.
    Close,
}

impl Answer {
    /// The answer a row stands for.
    pub fn of(row: &Row) -> Answer {
        match &row.target {
            Target::Command(id) => Answer::Run(id),
            target => Answer::Go(target.clone()),
        }
    }
}

/// The rows a mode and a query show, best first.
pub fn rows(mode: Mode, query: &str, corpus: &Corpus, bindings: &Bindings) -> Vec<Row> {
    let mut scored: Vec<(u32, Row)> = Vec::new();
    match mode {
        Mode::Commands => {
            for command in &commands::COMMANDS {
                if let Some(score) = score(query, command.label, command.keywords) {
                    scored.push((score, command_row(command, bindings)));
                }
            }
        }
        Mode::GoTo => {
            for section in Section::ALL.into_iter().filter(|section| section.enabled()) {
                if let Some(score) = score(query, section.title(), section.summary()) {
                    scored.push((
                        score,
                        Row {
                            icon: section.icon(),
                            label: section.title().to_string(),
                            group: "Go to".to_string(),
                            chord: None,
                            target: Target::Section(section),
                        },
                    ));
                }
            }
            for kind in Kind::ALL {
                let group = format!("{} table", kind.title());
                if let Some(score) = score(query, kind.title(), "table rows catalogue data") {
                    scored.push((
                        score,
                        Row {
                            icon: kind_icon(kind),
                            label: group,
                            group: "Tables".to_string(),
                            chord: None,
                            target: Target::Table(kind),
                        },
                    ));
                }
            }
            for (kind, key, name) in &corpus.rows {
                let word = table_word(*kind);
                if let Some(score) = score(query, name, word) {
                    scored.push((
                        score,
                        Row {
                            icon: kind_icon(*kind),
                            label: name.clone(),
                            group: format!("{word} {}", short_key(*key)),
                            chord: None,
                            target: Target::Row {
                                kind: *kind,
                                key: *key,
                            },
                        },
                    ));
                }
            }
            for (name, race) in &corpus.factions {
                if let Some(score) = score(query, name, "faction race") {
                    scored.push((
                        score,
                        Row {
                            icon: Icon::Faction,
                            label: name.clone(),
                            group: format!("Faction {race}"),
                            chord: None,
                            target: Target::Race(*race),
                        },
                    ));
                }
            }
            for (name, platform, id) in &corpus.quests {
                if let Some(score) = score(query, name, "quest campaign") {
                    scored.push((
                        score,
                        Row {
                            icon: Icon::Campaign,
                            label: name.clone(),
                            group: format!("Quest {id} · map {platform}"),
                            chord: None,
                            target: Target::Quest {
                                platform: *platform,
                                id: *id,
                            },
                        },
                    ));
                }
            }
            for (label, path) in &corpus.maps {
                if let Some(score) = score(query, label, "map") {
                    scored.push((
                        score,
                        Row {
                            icon: Icon::Map,
                            label: label.clone(),
                            group: "Map".to_string(),
                            chord: None,
                            target: Target::Map(path.clone()),
                        },
                    ));
                }
            }
            for (label, path) in &corpus.scripts {
                if let Some(score) = score(query, label, "script lua") {
                    scored.push((
                        score,
                        Row {
                            icon: Icon::Scripts,
                            label: label.clone(),
                            group: "Script".to_string(),
                            chord: None,
                            target: Target::Script(path.clone()),
                        },
                    ));
                }
            }
            for name in &corpus.effects {
                if let Some(score) = score(query, name, "effect particles fx") {
                    scored.push((
                        score,
                        Row {
                            icon: Icon::Sparkles,
                            label: name.clone(),
                            group: "Effect".to_string(),
                            chord: None,
                            target: Target::Effect(name.clone()),
                        },
                    ));
                }
            }
            for (platform, name) in &corpus.cutscenes {
                if let Some(score) = score(query, name, "cutscene cinematic camera") {
                    scored.push((
                        score,
                        Row {
                            icon: Icon::Cutscene,
                            label: name.clone(),
                            group: format!("Cutscene · platform {platform}"),
                            chord: None,
                            target: Target::Cutscene {
                                platform: *platform,
                                name: name.clone(),
                            },
                        },
                    ));
                }
            }
            for name in &corpus.assets {
                if let Some(score) = score(query, name, "asset texture sound model picture") {
                    scored.push((
                        score,
                        Row {
                            icon: Icon::Image,
                            label: name.clone(),
                            group: "Asset".to_string(),
                            chord: None,
                            target: Target::Asset(name.clone()),
                        },
                    ));
                }
            }
            for (npc, label) in &corpus.npcs {
                if let Some(score) = score(query, label, "npc dialog campaign") {
                    scored.push((
                        score,
                        Row {
                            icon: Icon::Users,
                            label: label.clone(),
                            group: format!("NPC {npc}"),
                            chord: None,
                            target: Target::Npc(*npc),
                        },
                    ));
                }
            }
            for (id, text) in &corpus.texts {
                if let Some(score) = score(query, text, "text string language") {
                    scored.push((
                        score,
                        Row {
                            icon: Icon::Book,
                            label: text.clone(),
                            group: format!("Text {id}"),
                            chord: None,
                            target: Target::Text(*id),
                        },
                    ));
                }
            }
            for (id, name) in &corpus.spell_lines {
                if let Some(score) = score(query, name, "spell line magic") {
                    scored.push((
                        score,
                        Row {
                            icon: Icon::Spell,
                            label: name.clone(),
                            group: format!("Spell line {id}"),
                            chord: None,
                            target: Target::SpellLine(*id),
                        },
                    ));
                }
            }
        }
    }
    // Stable: the registry's order and the corpus's order break ties, so a query always lists
    // the same rows.
    scored.sort_by_key(|(score, _)| *score);
    scored.into_iter().take(LIMIT).map(|(_, row)| row).collect()
}

/// The command's row, with the chord it currently answers to.
fn command_row(command: &'static Command, bindings: &Bindings) -> Row {
    Row {
        icon: command.icon,
        label: command.label.to_string(),
        group: command.group.title().to_string(),
        chord: bindings.chord_text(command.id),
        target: Target::Command(command.id),
    }
}

/// The icon a catalogue table's rows carry.
pub fn kind_icon(kind: Kind) -> Icon {
    match kind {
        Kind::Buildings => Icon::Building,
        Kind::Units => Icon::Unit,
        Kind::Objects => Icon::Mountain,
        Kind::Items => Icon::Item,
        Kind::Spells => Icon::Spell,
    }
}

/// The word for a hit's table (`Unit`, `Building`, …): the Data tab's global search owns it.
fn table_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Buildings => "Building",
        Kind::Units => "Unit",
        Kind::Objects => "Object",
        Kind::Items => "Item",
        Kind::Spells => "Spell",
    }
}

/// A row key in the subtitle: the four-digit game ids read like the tables do.
fn short_key(key: i64) -> String {
    format!("#{key}")
}

/// How well a label matches a query, lower is better; `None` when it does not match at all.
///
/// Every word of the query must hit somewhere (the label or the extra words), which is what makes
/// "go greyfell" find `000_Greyfell` and "unit orc" find an orc unit row.
pub fn score(query: &str, label: &str, extra: &str) -> Option<u32> {
    let query = query.trim();
    if query.is_empty() {
        return Some(50);
    }
    let label_lower = label.to_lowercase();
    let extra_lower = extra.to_lowercase();
    let mut best = 100;
    for word in query.split_whitespace() {
        let word = word.to_lowercase();
        let hit = if label_lower == word {
            0
        } else if label_lower.starts_with(&word) {
            10
        } else if label_lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|part| !part.is_empty() && part.starts_with(&word))
        {
            20
        } else if label_lower.contains(&word) {
            30
        } else if extra_lower.contains(&word) {
            40
        } else {
            return None;
        };
        best = best.min(hit);
    }
    // A whole-phrase hit beats the same words apart, and a short label beats a long one.
    let phrase = if label_lower.contains(&query.to_lowercase()) {
        0
    } else {
        5
    };
    Some(best + phrase + u32::try_from(label.len().min(40)).unwrap_or(0) / 10)
}

/// Draw the palette window and return what the user picked.
///
/// The window owns the keyboard while it is up: the arrows move, Enter picks, Esc closes. The
/// shell must not run another bound chord in the same frame (`crate::app` skips them then).
pub fn window(
    ctx: &egui::Context,
    palette: &mut Palette,
    corpus: &Corpus,
    bindings: &Bindings,
) -> Option<Answer> {
    if !palette.open {
        return None;
    }
    let mut answer = None;
    let width = 660.0;
    let screen = ctx.content_rect();
    let pos = egui::pos2(
        screen.center().x - width / 2.0,
        (screen.top() + 88.0).max(screen.top()),
    );
    egui::Area::new(egui::Id::unique("command-palette"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(EMBER_FORGE.bg1)
                .stroke(egui::Stroke::new(1.0, EMBER_FORGE.line_strong))
                .corner_radius(egui::CornerRadius::same(style::RADIUS_LARGE))
                .inner_margin(egui::Margin::same(style::SPACE_3 as i8))
                .show(ui, |ui| {
                    ui.set_width(width - 2.0 * style::SPACE_3);
                    // The header: the search field, the mode's word and the close key.
                    ui.horizontal(|ui| {
                        ui.label(Icon::Search.rich(style::ICON, EMBER_FORGE.mute));
                        let field = ui.add(
                            crate::ui::widgets::line_edit(&mut palette.query)
                                .id(egui::Id::unique("palette-query"))
                                .desired_width(width - 240.0)
                                .hint_text(palette.mode.hint()),
                        );
                        if palette.wants_focus {
                            field.request_focus();
                            palette.wants_focus = false;
                        }
                        ui.label(
                            egui::RichText::new(palette.mode.title())
                                .small()
                                .color(EMBER_FORGE.mute),
                        );
                        ui.label(
                            egui::RichText::new("Esc")
                                .monospace()
                                .size(style::SMALL)
                                .color(EMBER_FORGE.mute),
                        );
                    });
                    ui.add_space(style::SPACE_1);
                    ui.separator();
                    // The rows, filtered by what the field says this frame.
                    let shown = rows(palette.mode, &palette.query, corpus, bindings);
                    if palette.active >= shown.len() {
                        palette.active = shown.len().saturating_sub(1);
                    }
                    let mut clicked = None;
                    egui::ScrollArea::vertical()
                        .id_salt("palette-rows")
                        // Twelve 44 pt rows: the whole list fits without scrolling.
                        .max_height(12.0 * style::ROW_THUMB)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if shown.is_empty() {
                                ui.add_space(style::SPACE_2);
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Nothing matches \"{}\"",
                                        palette.query.trim()
                                    ))
                                    .color(EMBER_FORGE.dim),
                                );
                                ui.label(
                                    egui::RichText::new(match palette.mode {
                                        Mode::Commands => {
                                            "Ctrl+P goes to a map, quest, table, row, script, \
                                             effect, cutscene, asset, NPC, text or spell line"
                                        }
                                        Mode::GoTo => {
                                            "Ctrl+K runs a command; open a project or map to widen the search"
                                        }
                                    })
                                    .small()
                                    .color(EMBER_FORGE.mute),
                                );
                            }
                            for (index, row) in shown.iter().enumerate() {
                                if palette_row(ui, row, index == palette.active) {
                                    clicked = Some(index);
                                }
                            }
                        });
                    ui.add_space(style::SPACE_1);
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Arrow keys to move · Enter to run · Esc to close")
                                .small()
                                .color(EMBER_FORGE.mute),
                        );
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                ui.label(
                                    egui::RichText::new(format!("{} item{}",  shown.len(),  crate::ui::widgets::plural_suffix(shown.len())))
                                        .small()
                                        .color(EMBER_FORGE.mute),
                                );
                            },
                        );
                    });
                    // The keys, consumed so the text field does not act on them.
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                        answer = Some(Answer::Close);
                    }
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
                        palette.move_active(1, shown.len());
                    }
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                        palette.move_active(-1, shown.len());
                    }
                    let entered =
                        ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
                    if answer.is_none() {
                        if let Some(index) = clicked {
                            answer = shown.get(index).map(Answer::of);
                        } else if entered {
                            answer = shown.get(palette.active).map(Answer::of);
                        }
                    }
                });
        });
    if answer.is_some() {
        palette.close();
    }
    answer
}

/// One 44 pt row: icon, word, where it comes from, and its key.
fn palette_row(ui: &mut egui::Ui, row: &Row, selected: bool) -> bool {
    let width = ui.available_width();
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, style::ROW_THUMB), egui::Sense::click());
    if selected {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(style::RADIUS_ROW),
            EMBER_FORGE.accent_bg,
        );
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height())),
            egui::CornerRadius::ZERO,
            EMBER_FORGE.accent,
        );
    } else if response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(style::RADIUS_ROW),
            EMBER_FORGE.bg2,
        );
    }
    let ink = if selected {
        EMBER_FORGE.accent
    } else {
        EMBER_FORGE.text
    };
    ui.painter().text(
        egui::pos2(rect.left() + style::SPACE_3, rect.center().y),
        egui::Align2::LEFT_CENTER,
        row.icon.glyph(),
        egui::FontId::proportional(style::ICON),
        if selected {
            EMBER_FORGE.accent
        } else {
            EMBER_FORGE.dim
        },
    );
    ui.painter().text(
        egui::pos2(rect.left() + 34.0, rect.center().y - 8.0),
        egui::Align2::LEFT_CENTER,
        &row.label,
        egui::FontId::proportional(style::BODY),
        ink,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 34.0, rect.center().y + 8.0),
        egui::Align2::LEFT_CENTER,
        &row.group,
        egui::FontId::proportional(style::SMALL),
        EMBER_FORGE.mute,
    );
    if let Some(chord) = &row.chord {
        ui.painter().text(
            egui::pos2(rect.right() - style::SPACE_3, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            chord,
            egui::FontId::monospace(style::SMALL),
            EMBER_FORGE.mute,
        );
    }
    response.clicked()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn corpus() -> Corpus {
        Corpus {
            maps: vec![(
                "000_Greyfell".to_string(),
                PathBuf::from("map/000_Greyfell.map"),
            )],
            scripts: vec![(
                "p63/n2865.lua".to_string(),
                PathBuf::from("script/p63/n2865.lua"),
            )],
            factions: vec![("Human".to_string(), 1), ("Orc".to_string(), 5)],
            quests: vec![("The Keeper's Gate".to_string(), 1, 910)],
            rows: vec![
                (Kind::Units, 117, "Orc Grunt".to_string()),
                (Kind::Buildings, 30, "Orc Hall".to_string()),
            ],
            effects: vec!["ModFireball".to_string()],
            cutscenes: vec![(1, "n0_CutsceneIntro.lua".to_string())],
            assets: vec!["texture/terrain/grass.dds".to_string()],
            npcs: vec![(3260, "NPC 3260 · The Keeper".to_string())],
            texts: vec![(4100, "Welcome to Greyfell".to_string())],
            spell_lines: vec![(18, "Fireball".to_string())],
        }
    }

    fn labels(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|row| row.label.as_str()).collect()
    }

    #[test]
    fn the_command_mode_lists_the_registry_with_its_keys() {
        let bindings = Bindings::new();
        let all = rows(Mode::Commands, "", &Corpus::default(), &bindings);
        assert_eq!(all.len(), LIMIT);
        assert_eq!(
            all.first().map(|row| row.label.as_str()),
            Some("New project…")
        );
        let save = rows(Mode::Commands, "save", &Corpus::default(), &bindings);
        assert_eq!(save.first().map(|row| row.label.as_str()), Some("Save"));
        assert_eq!(
            save.first().and_then(|row| row.chord.as_deref()),
            Some("Ctrl+S")
        );
        assert_eq!(
            save.first().map(|row| &row.target),
            Some(&Target::Command("project.save"))
        );
        // A command that has no default key shows none, and the search words find it.
        let export = rows(Mode::Commands, "original", &Corpus::default(), &bindings);
        assert_eq!(
            export.first().map(|row| row.label.as_str()),
            Some("Export for the original SpellForce…")
        );
        assert_eq!(export.first().and_then(|row| row.chord.as_deref()), None);
    }

    #[test]
    fn the_ranking_puts_the_best_hit_first() {
        let bindings = Bindings::new();
        // "Save" is an exact hit; "Save as…" a prefix one.
        let found = rows(Mode::Commands, "Save", &Corpus::default(), &bindings);
        assert_eq!(found.first().map(|row| row.label.as_str()), Some("Save"));
        // A phrase beats the same words far apart.
        let goto = rows(Mode::GoTo, "greyfell", &corpus(), &bindings);
        assert_eq!(labels(&goto).first().copied(), Some("000_Greyfell"));
        // Two words across label and group both have to hit.
        let unit = rows(Mode::GoTo, "orc grunt", &corpus(), &bindings);
        assert_eq!(labels(&unit).first().copied(), Some("Orc Grunt"));
        let none = rows(Mode::GoTo, "zzzz", &corpus(), &bindings);
        assert!(none.is_empty());
    }

    #[test]
    fn go_to_reaches_every_kind_of_thing() {
        let bindings = Bindings::new();
        // The empty query is the rail's menu: every enabled section, then the first tables while
        // the 12-row cap lasts (Settings became an eleventh section with UX-03). A typed word
        // reaches every kind, which is what this test protects.
        let found = rows(Mode::GoTo, "", &corpus(), &bindings);
        assert!(found
            .iter()
            .any(|row| row.target == Target::Section(Section::Maps)));
        assert!(found
            .iter()
            .any(|row| row.target == Target::Section(Section::Settings)));
        assert!(found
            .iter()
            .any(|row| matches!(row.target, Target::Table(_))));
        let units = rows(Mode::GoTo, "units", &corpus(), &bindings);
        assert!(units
            .iter()
            .any(|row| row.target == Target::Table(Kind::Units)));
        let row = rows(Mode::GoTo, "Orc Grunt", &corpus(), &bindings);
        assert_eq!(
            row.first().map(|row| row.target.clone()),
            Some(Target::Row {
                kind: Kind::Units,
                key: 117
            })
        );
        let race = rows(Mode::GoTo, "Orc", &corpus(), &bindings);
        assert!(race.iter().any(|row| row.target == Target::Race(5)));
        let quest = rows(Mode::GoTo, "keeper", &corpus(), &bindings);
        assert_eq!(
            quest.first().map(|row| row.target.clone()),
            Some(Target::Quest {
                platform: 1,
                id: 910
            })
        );
        let script = rows(Mode::GoTo, "n2865", &corpus(), &bindings);
        assert_eq!(
            script.first().map(|row| row.target.clone()),
            Some(Target::Script(PathBuf::from("script/p63/n2865.lua")))
        );
        let map = rows(Mode::GoTo, "000_greyfell", &corpus(), &bindings);
        assert_eq!(
            map.first().map(|row| row.target.clone()),
            Some(Target::Map(PathBuf::from("map/000_Greyfell.map")))
        );
        // Nothing named effects, cutscenes, assets, NPCs, texts or spell lines before
        // EDAUD-21: each is now its own row with its own target.
        let effect = rows(Mode::GoTo, "fireball", &corpus(), &bindings);
        assert!(effect
            .iter()
            .any(|row| row.target == Target::Effect("ModFireball".to_string())));
        let cutscene = rows(Mode::GoTo, "cutsceneintro", &corpus(), &bindings);
        assert_eq!(
            cutscene.first().map(|row| row.target.clone()),
            Some(Target::Cutscene {
                platform: 1,
                name: "n0_CutsceneIntro.lua".to_string()
            })
        );
        let asset = rows(Mode::GoTo, "grass.dds", &corpus(), &bindings);
        assert_eq!(
            asset.first().map(|row| row.target.clone()),
            Some(Target::Asset("texture/terrain/grass.dds".to_string()))
        );
        let npc = rows(Mode::GoTo, "3260", &corpus(), &bindings);
        assert_eq!(
            npc.first().map(|row| row.target.clone()),
            Some(Target::Npc(3260))
        );
        let text = rows(Mode::GoTo, "greyfell welcome", &corpus(), &bindings);
        assert_eq!(
            text.first().map(|row| row.target.clone()),
            Some(Target::Text(4100))
        );
        let line = rows(Mode::GoTo, "fireball line", &corpus(), &bindings);
        assert!(line.iter().any(|row| row.target == Target::SpellLine(18)));
    }

    #[test]
    fn a_row_answers_with_the_command_id_or_the_target() {
        let bindings = Bindings::new();
        let save = rows(Mode::Commands, "Save", &Corpus::default(), &bindings)
            .first()
            .map(Answer::of);
        assert_eq!(save, Some(Answer::Run("project.save")));
        let goto = rows(Mode::GoTo, "greyfell", &corpus(), &bindings)
            .first()
            .map(Answer::of);
        assert_eq!(
            goto,
            Some(Answer::Go(Target::Map(PathBuf::from(
                "map/000_Greyfell.map"
            ))))
        );
    }

    #[test]
    fn the_active_row_stays_inside_the_list() {
        let mut palette = Palette::default();
        palette.open(Mode::Commands);
        palette.move_active(3, 5);
        assert_eq!(palette.active, 3);
        palette.move_active(10, 5);
        assert_eq!(palette.active, 4);
        palette.move_active(-10, 5);
        assert_eq!(palette.active, 0);
        palette.move_active(1, 0);
        assert_eq!(palette.active, 0);
        // Opening again resets the query and the highlight.
        palette.query = "sav".to_string();
        palette.open(Mode::GoTo);
        assert_eq!((palette.query.as_str(), palette.active), ("", 0));
        assert_eq!(palette.mode, Mode::GoTo);
    }

    fn frame<R>(ctx: &egui::Context, body: impl FnOnce() -> R) -> R {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 900.0),
            )),
            ..egui::RawInput::default()
        };
        let mut body = Some(body);
        let mut answer = None;
        let mut output = ctx.run_pass(input, |_| {
            if let Some(body) = body.take() {
                answer = Some(body());
            }
        });
        output.textures_delta.clear();
        answer.expect("the body ran")
    }

    #[test]
    fn the_window_draws_and_picks_nothing_without_input() {
        let ctx = egui::Context::default();
        let mut palette = Palette::default();
        palette.open(Mode::Commands);
        let bindings = Bindings::new();
        let answer = frame(&ctx, || {
            window(&ctx, &mut palette, &Corpus::default(), &bindings)
        });
        assert_eq!(answer, None);
        assert!(palette.open, "a frame without a key leaves it open");
    }

    #[test]
    fn the_window_closes_on_escape() {
        let ctx = egui::Context::default();
        let mut palette = Palette::default();
        palette.open(Mode::GoTo);
        let bindings = Bindings::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 900.0),
            )),
            events: vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: Some(Key::Escape),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..egui::RawInput::default()
        };
        let mut answer = None;
        let mut output = ctx.run_pass(input, |_| {
            answer = window(&ctx, &mut palette, &Corpus::default(), &bindings);
        });
        output.textures_delta.clear();
        assert_eq!(answer, Some(Answer::Close));
        assert!(!palette.open);
    }
}
