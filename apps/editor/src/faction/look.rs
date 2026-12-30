// SPDX-License-Identifier: GPL-3.0-or-later
//! A faction's look and its names (EDT-03, UX-13).
//!
//! Two different things live on one tab because a modder decides them together:
//!
//! * **Names** are game data: every name and description the faction references is a chunk-2016
//!   text row set, one row per language (`EDITOR-DATA-2`, `EDITOR-DATA-8`). The tab edits each
//!   language's words through the shared [`TableDoc`], so the one Save writes them and Undo takes
//!   one language back (`EDITOR-FACTION-9`).
//! * **Colour and crest** are the editor's own presentation of a race. The engine has no
//!   per-faction colour or crest column: the six shipped colours are the editor's tokens
//!   (`EDITOR-UX-1`), the HUD/minimap paint relations, not races, and no `racevalues` (2022) field
//!   holds one. They therefore live in the **project**, `<project>/layout/factions.json`, beside
//!   the tech graph's node positions, and the one Save writes that file
//!   (`EDITOR-FACTION-8`; ours, recorded as a deviation in `docs/PARITY.md`).
//!
//! Sources: `EDITOR-FACTION-1` (what a faction is made of: names through 2016/2059),
//! `EDITOR-FACTION-4` (`faction.names`, `faction.icons`), `EDITOR-DATA-2`/`-8` (text rows per
//! language), `EDITOR-UX-1` (race colour tokens).

use super::model::{Faction, BUILDINGS, DESCRIPTIONS, ITEM_UI, TEXT, UPGRADES};
use super::rules::{building_name_role, int_field, named_texts, NamedText};
use super::view::as_step;
use crate::dbedit::model::TableDoc;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, badge, BadgeTone, ButtonKind, PropertyState};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The project file colour and crest are kept in (`layout/` is project state, like the tech
/// graph's `racetree.json`).
pub const FILE: &str = "layout/factions.json";

/// The crests a faction may take: symbols of the editor's own icon sheet (`EDITOR-UX-3`), so no
/// new art has to ship and a mod race can pick a mark that reads at list size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Crest {
    #[default]
    Flag,
    Shield,
    Faction,
    Race,
    Crown,
    Monument,
    Rune,
    Sword,
    Building,
    Hammer,
}

impl Crest {
    /// Every crest, in the picker's order (the three faction marks first).
    pub const ALL: [Crest; 10] = [
        Crest::Flag,
        Crest::Shield,
        Crest::Faction,
        Crest::Race,
        Crest::Crown,
        Crest::Monument,
        Crest::Rune,
        Crest::Sword,
        Crest::Building,
        Crest::Hammer,
    ];

    /// The stored word.
    pub fn id(self) -> &'static str {
        match self {
            Crest::Flag => "flag",
            Crest::Shield => "shield",
            Crest::Faction => "banner",
            Crest::Race => "crest",
            Crest::Crown => "crown",
            Crest::Monument => "monument",
            Crest::Rune => "rune",
            Crest::Sword => "sword",
            Crest::Building => "building",
            Crest::Hammer => "hammer",
        }
    }

    /// The picker's hover text.
    pub fn label(self) -> &'static str {
        match self {
            Crest::Flag => "flag",
            Crest::Shield => "shield",
            Crest::Faction => "banner",
            Crest::Race => "race crest",
            Crest::Crown => "crown",
            Crest::Monument => "monument",
            Crest::Rune => "rune stone",
            Crest::Sword => "swords",
            Crest::Building => "buildings",
            Crest::Hammer => "hammer",
        }
    }

    /// The icon drawn for the crest.
    pub fn icon(self) -> Icon {
        match self {
            Crest::Flag => Icon::Flag,
            Crest::Shield => Icon::Shield,
            Crest::Faction => Icon::Faction,
            Crest::Race => Icon::RaceCrest,
            Crest::Crown => Icon::Crown,
            Crest::Monument => Icon::Monument,
            Crest::Rune => Icon::Rune,
            Crest::Sword => Icon::Sword,
            Crest::Building => Icon::Building,
            Crest::Hammer => Icon::Hammer,
        }
    }

    /// A stored word back to the crest; an unknown word is the default flag (a file a later
    /// version wrote keeps loading).
    pub fn from_id(id: &str) -> Crest {
        Crest::ALL
            .into_iter()
            .find(|crest| crest.id().eq_ignore_ascii_case(id.trim()))
            .unwrap_or_default()
    }
}

/// A faction's look: its colour and crest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub colour: [u8; 3],
    pub crest: Crest,
}

impl Default for Look {
    /// The theme's neutral and the banner: what a race without a stored look shows before the
    /// shipped-colour table is consulted (`default_look` does that for the six races).
    fn default() -> Self {
        let neutral = style::EMBER_FORGE.dim;
        Look {
            colour: [neutral.r(), neutral.g(), neutral.b()],
            crest: Crest::Flag,
        }
    }
}

/// The colours a modder picks from: the six shipped races' tokens (`EDITOR-UX-1`) and four
/// distinct mod colours the editor's own UI does not use, so two races never look alike by
/// accident. A hex field takes any other value.
pub const PALETTE: [(&str, [u8; 3]); 10] = [
    ("Human", [0x5b, 0x9b, 0xd5]),
    ("Dwarf", [0xc9, 0x8a, 0x4b]),
    ("Elf", [0x6f, 0xbf, 0x73]),
    ("Troll", [0x9a, 0x8f, 0x7a]),
    ("Orc", [0xc2, 0x5b, 0x4a]),
    ("Dark elf", [0xa0, 0x6b, 0xd0]),
    ("Pale violet", [0x9f, 0x8b, 0xe8]),
    ("Ash", [0x8d, 0x93, 0xa3]),
    ("Rust", [0xb2, 0x76, 0x3b]),
    ("Deep teal", [0x3d, 0x9c, 0x99]),
];

/// The six shipped races' colours, which a race without its own look shows.
pub fn shipped_colour(race: u8) -> Option<[u8; 3]> {
    let theme = style::EMBER_FORGE;
    let colour = match race {
        1 => theme.human,
        2 => theme.dwarf,
        3 => theme.elf,
        4 => theme.troll,
        5 => theme.orc,
        6 => theme.dark_elf,
        _ => return None,
    };
    Some([colour.r(), colour.g(), colour.b()])
}

/// The look a race shows when the project stores none: the shipped race's colour (or the theme's
/// neutral for a mod race) and the banner crest.
pub fn default_look(race: u8) -> Look {
    let neutral = style::EMBER_FORGE.dim;
    Look {
        colour: shipped_colour(race).unwrap_or([neutral.r(), neutral.g(), neutral.b()]),
        crest: Crest::Flag,
    }
}

/// A colour as the hex word the file and the field use (`#rrggbb`).
pub fn hex(colour: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", colour[0], colour[1], colour[2])
}

/// A `#rrggbb` word back to a colour; `#rgb` and a missing `#` are accepted, everything else is
/// `None` (the field keeps the old value).
pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let text = text.trim().trim_start_matches('#');
    let digits: Vec<u8> = text
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<Vec<u8>>>()?;
    match digits.as_slice() {
        [r, g, b] => Some([r * 17, g * 17, b * 17]),
        [r1, r2, g1, g2, b1, b2] => Some([r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2]),
        _ => None,
    }
}

/// The project's looks, per race.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Looks {
    races: BTreeMap<u8, Look>,
    dir: Option<PathBuf>,
    /// Whether the last write failed (shown once, cleared by a successful one).
    pub error: Option<String>,
}

impl Looks {
    /// Read the project's file; a missing file, folder or broken entry is no look, not an error.
    pub fn load(dir: Option<&Path>) -> Looks {
        let mut looks = Looks {
            dir: dir.map(Path::to_path_buf),
            ..Looks::default()
        };
        let Some(dir) = dir else {
            return looks;
        };
        let Some(bytes) = crate::staged::read(&dir.join(FILE)) else {
            return looks;
        };
        let Ok(Value::Object(races)) = serde_json::from_slice::<Value>(&bytes) else {
            return looks;
        };
        for (race, entry) in races {
            let Ok(race) = race.parse::<u8>() else {
                continue;
            };
            let Value::Object(fields) = entry else {
                continue;
            };
            let colour = fields
                .get("colour")
                .and_then(Value::as_str)
                .and_then(parse_hex);
            let crest = fields
                .get("crest")
                .and_then(Value::as_str)
                .map(Crest::from_id);
            if let Some(colour) = colour {
                looks.races.insert(
                    race,
                    Look {
                        colour,
                        crest: crest.unwrap_or_default(),
                    },
                );
            }
        }
        looks
    }

    /// Point the looks at another project folder (a project change reloads them).
    pub fn set_dir(&mut self, dir: Option<&Path>) {
        *self = Looks::load(dir);
    }

    /// The looked stored for a race, if the project has one.
    pub fn stored(&self, race: u8) -> Option<Look> {
        self.races.get(&race).copied()
    }

    /// The look a race shows: the project's, else the shipped/default one.
    pub fn look(&self, race: u8) -> Look {
        self.stored(race).unwrap_or_else(|| default_look(race))
    }

    /// Store a race's look (the file is staged; the one Save writes it). Returns whether it
    /// changed anything.
    pub fn set(&mut self, race: u8, look: Look) -> bool {
        if self.look(race) == look && self.stored(race).is_some() {
            return false;
        }
        self.races.insert(race, look);
        self.save();
        true
    }

    /// Forget a race's own look (it shows the shipped/default one again).
    pub fn reset(&mut self, race: u8) -> bool {
        if self.races.remove(&race).is_none() {
            return false;
        }
        self.save();
        true
    }

    /// Write the file (staged, best effort: a failure is shown, the look still applies).
    fn save(&mut self) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let mut races = serde_json::Map::new();
        for (race, look) in &self.races {
            races.insert(
                race.to_string(),
                json!({ "colour": hex(look.colour), "crest": look.crest.id() }),
            );
        }
        let bytes = serde_json::to_vec_pretty(&Value::Object(races));
        let result = bytes
            .map_err(|e| e.to_string())
            .and_then(|bytes| crate::staged::write(&dir.join(FILE), &bytes));
        self.error = result.err();
    }
}

/// The tab's own state: typed words that are not committed yet, per text id and language.
#[derive(Default)]
pub struct LookState {
    /// The typed words, `(text id, language)`; committed on Enter or focus loss (one step each).
    drafts: BTreeMap<(u16, u8), String>,
    /// A colour a scripted step asked for, taken by the tab's next frame.
    pending_colour: Option<[u8; 3]>,
    /// A crest a scripted step asked for, taken by the tab's next frame.
    pending_crest: Option<Crest>,
    /// A row to show in Game data (the shell switches tab).
    pub open_row: Option<(u16, i64)>,
    /// The colour field's text (a typed hex word).
    colour_text: Option<String>,
    /// The text card the tab's next frame scrolls to (a rename, a fill, `show=`).
    focus: Option<Focus>,
    /// The languages Fill missing wrote, per text id: the card marks them.
    filled: BTreeMap<u16, Vec<u8>>,
}

/// Which name card the tab brings into view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// One text row's card.
    Text(u16),
    /// The first card with a language missing.
    Missing,
}

impl LookState {
    /// Bring a name card into view on the tab's next frame.
    pub fn show_card(&mut self, focus: Focus) {
        self.focus = Some(focus);
    }

    /// Mark what a fill wrote and bring its first card into view.
    pub fn show_filled(&mut self, filled: &[(u16, Vec<u8>)]) {
        for (id, languages) in filled {
            self.filled.insert(*id, languages.clone());
        }
        if let Some((id, _)) = filled.first() {
            self.focus = Some(Focus::Text(*id));
        }
    }

    /// A `faction:` scripted step of this tab that needs no document: `look=COLOUR_HEX` and
    /// `crest=WORD`, taken by the tab's next frame. The names are the document's
    /// (`look::set_name`, the shell's step), and `fill` too.
    pub fn apply_step(&mut self, text: &str) -> Result<(), String> {
        let (verb, rest) = text.split_once('=').unwrap_or((text, ""));
        match verb.trim().to_ascii_lowercase().as_str() {
            "look" | "colour" | "color" => {
                let colour = parse_hex(rest).ok_or_else(|| {
                    format!("faction:look needs a hex colour (#rrggbb), not '{rest}'")
                })?;
                self.pending_colour = Some(colour);
                Ok(())
            }
            "crest" => {
                let id = rest.trim();
                if !Crest::ALL
                    .into_iter()
                    .any(|crest| crest.id().eq_ignore_ascii_case(id))
                {
                    return Err(format!(
                        "faction:crest needs one of {}, not '{id}'",
                        Crest::ALL.map(|crest| crest.id()).join(", ")
                    ));
                }
                self.pending_crest = Some(Crest::from_id(id));
                Ok(())
            }
            // Bring one name card into view: `show=missing` or `show=TEXTID`.
            "show" => {
                let value = rest.trim();
                let focus = if value.eq_ignore_ascii_case("missing") {
                    Focus::Missing
                } else {
                    Focus::Text(value.parse().map_err(|_| {
                        format!("faction:show takes missing or a text id, not '{value}'")
                    })?)
                };
                self.show_card(focus);
                Ok(())
            }
            other => Err(format!(
                "faction:{other} is not a Look & names step (look, crest, name, fill, show)"
            )),
        }
    }
}

/// Draw the Look & names tab. Returns whether it changed the document or the look.
pub fn show(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    faction: &Faction,
    looks: &mut Looks,
    state: &mut LookState,
    notice: &mut Option<(bool, String)>,
) -> bool {
    let mut edited = false;
    egui::ScrollArea::vertical()
        .id_salt("faction_look_names")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            edited |= identity(ui, faction, looks, state, notice);
            ui.add_space(style::SPACE_3);
            edited |= names(ui, doc, faction, state, notice);
            ui.add_space(style::SPACE_3);
            edited |= icons(ui, doc, faction, state);
        });
    edited
}

/// The colour and crest card, with the faction's own mark as a preview.
fn identity(
    ui: &mut egui::Ui,
    faction: &Faction,
    looks: &mut Looks,
    state: &mut LookState,
    notice: &mut Option<(bool, String)>,
) -> bool {
    let theme = style::theme(ui.ctx());
    let mut edited = false;
    let current = looks.look(faction.race);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("Colour and crest")
                .strong()
                .size(style::HEADING)
                .color(theme.text),
        );
        ui.label(
            egui::RichText::new("for this editor only, saved with your project")
                .small()
                .color(theme.mute),
        )
        .on_hover_text(
            "The mark the faction shows in this editor (list, header, wizard). The game has no \
             setting for a faction's colour or crest.",
        );
    });
    ui.add_space(style::SPACE_1);
    // The mark beside its two rows of choices, so the name rows start high enough to be seen.
    ui.horizontal(|ui| {
        // The mark: the crest glyph on the faction's colour.
        let (rect, response) = ui.allocate_exact_size(egui::vec2(56.0, 56.0), egui::Sense::hover());
        let colour =
            egui::Color32::from_rgb(current.colour[0], current.colour[1], current.colour[2]);
        ui.painter().rect_filled(rect, 8.0, colour);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            current.crest.icon().glyph(),
            egui::FontId::proportional(30.0),
            theme.on_accent,
        );
        response.on_hover_text(format!(
            "{} ({})",
            current.crest.label(),
            hex(current.colour)
        ));
        ui.add_space(style::SPACE_2);
        ui.vertical(|ui| {
            edited |= choices(ui, faction, looks, state, notice, current);
        });
    });
    if let Some(error) = looks.error.as_ref() {
        ui.colored_label(theme.error, error.as_str());
    }
    edited
}

/// The swatches with the colour field, and the crests with the reset.
fn choices(
    ui: &mut egui::Ui,
    faction: &Faction,
    looks: &mut Looks,
    state: &mut LookState,
    notice: &mut Option<(bool, String)>,
    current: Look,
) -> bool {
    let theme = style::theme(ui.ctx());
    let mut edited = false;
    ui.horizontal(|ui| {
        for (name, colour) in PALETTE {
            let selected = current.colour == colour;
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
            let fill = egui::Color32::from_rgb(colour[0], colour[1], colour[2]);
            ui.painter().rect_filled(rect, 5.0, fill);
            let stroke = if selected {
                egui::Stroke::new(2.0, theme.text)
            } else {
                egui::Stroke::new(1.0, theme.line_strong)
            };
            ui.painter()
                .rect_stroke(rect, 5.0, stroke, egui::StrokeKind::Inside);
            let response = response.on_hover_text(format!("{name} {}", hex(colour)));
            if response.clicked() && looks.set(faction.race, Look { colour, ..current }) {
                state.colour_text = None;
                edited = true;
            }
        }
        ui.add_space(style::SPACE_2);
        let mut text = state
            .colour_text
            .clone()
            .unwrap_or_else(|| hex(current.colour));
        let response = ui.add(
            widgets::line_edit(&mut text)
                .desired_width(90.0)
                .hint_text("#rrggbb"),
        );
        if response.changed() {
            state.colour_text = Some(text.clone());
        }
        if response.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            match parse_hex(&text) {
                Some(colour) => {
                    if looks.set(faction.race, Look { colour, ..current }) {
                        edited = true;
                    }
                    state.colour_text = None;
                }
                None => {
                    *notice = Some((
                        true,
                        format!("'{text}' is not a colour; use #rrggbb (for example #5b9bd5)"),
                    ));
                    state.colour_text = None;
                }
            }
        }
        if let Some(colour) = state.pending_colour.take() {
            if looks.set(faction.race, Look { colour, ..current }) {
                edited = true;
            }
            state.colour_text = None;
        }
    });
    ui.horizontal(|ui| {
        ui.label("Crest");
        for crest in Crest::ALL {
            let selected = current.crest == crest;
            let response = ui
                .add(
                    egui::Button::new(
                        egui::RichText::new(crest.icon().glyph())
                            .size(16.0)
                            .color(if selected { theme.on_accent } else { theme.dim }),
                    )
                    .fill(if selected { theme.accent } else { theme.bg3 })
                    .stroke(egui::Stroke::new(
                        1.0,
                        if selected {
                            theme.accent
                        } else {
                            theme.line_strong
                        },
                    ))
                    .min_size(egui::vec2(26.0, 26.0)),
                )
                .on_hover_text(crest.label());
            if response.clicked()
                && looks.set(
                    faction.race,
                    Look {
                        colour: current.colour,
                        crest,
                    },
                )
            {
                edited = true;
            }
        }
        if let Some(crest) = state.pending_crest.take() {
            if looks.set(
                faction.race,
                Look {
                    colour: current.colour,
                    crest,
                },
            ) {
                edited = true;
            }
        }
        let has_own = looks.stored(faction.race).is_some();
        if widgets::button(
            ui,
            ButtonKind::Ghost,
            Some(Icon::Undo),
            "Reset look",
            has_own,
            if has_own {
                "forget this race's own colour and crest; it shows the shipped/default one"
            } else {
                "this race shows the shipped/default look already"
            },
        )
        .clicked()
            && looks.reset(faction.race)
        {
            edited = true;
        }
    });
    edited
}

/// How many of a text row's uses its card heading names.
const HEADING_ROLES: usize = 2;

/// A name card's heading: what reads the row. A row that dozens of items share names the first
/// uses and counts the rest (all of them are in the tooltip).
fn role_heading(roles: &[String]) -> String {
    if roles.len() <= HEADING_ROLES {
        return roles.join(", ");
    }
    let first: Vec<&str> = roles
        .iter()
        .take(HEADING_ROLES)
        .map(String::as_str)
        .collect();
    format!(
        "{} and {} more",
        first.join(", "),
        roles.len() - HEADING_ROLES
    )
}

/// The names: one card per referenced text id, one field per language the database carries.
fn names(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    faction: &Faction,
    state: &mut LookState,
    notice: &mut Option<(bool, String)>,
) -> bool {
    let theme = style::theme(ui.ctx());
    let mut edited = false;
    let languages = doc.languages();
    ui.label(
        egui::RichText::new("Names and descriptions")
            .strong()
            .size(style::HEADING)
            .color(theme.text),
    );
    let missing_total: usize = named_texts(faction, doc)
        .iter()
        .map(|text| {
            let present: Vec<u8> = doc
                .text_languages(text.id)
                .into_iter()
                .map(|(language, _)| language)
                .collect();
            languages
                .iter()
                .filter(|language| !present.contains(language))
                .count()
        })
        .sum();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!(
                "{} · {} in the database",
                crate::ui::widgets::plural(
                    named_texts(faction, doc).len(),
                    "named row",
                    "named rows"
                ),
                crate::ui::widgets::plural(languages.len(), "language", "languages")
            ))
            .small()
            .color(theme.mute),
        );
        if missing_total > 0 {
            badge(
                ui,
                BadgeTone::Warn,
                &format!(
                    "{missing_total} missing translation{}",
                    crate::ui::widgets::plural_suffix(missing_total)
                ),
            );
        }
        let copies = super::rules::leftover_copy_texts(faction, doc);
        if !copies.is_empty() {
            badge(
                ui,
                BadgeTone::Warn,
                &format!(
                    "{} '(copy)' name{}",
                    copies.len(),
                    crate::ui::widgets::plural_suffix(copies.len())
                ),
            );
        }
        if missing_total == 0 && copies.is_empty() {
            badge(ui, BadgeTone::Ok, "every language, no copy suffix");
        }
    });
    ui.add_space(style::SPACE_1);
    // Descriptions by role (the faction-editor gaps): one card per building and per research
    // with its name, header and description texts together, instead of the same texts scattered
    // through the flat list by text id.
    let mut consumed: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
    ui.label(
        egui::RichText::new("Descriptions by building and research")
            .strong()
            .color(theme.text),
    );
    ui.add_space(style::SPACE_1);
    for building in &faction.buildings {
        let heading = building_name_role(building);
        let mut members: Vec<(u16, &'static str)> = Vec::new();
        if let Some(id) = int_field(doc, BUILDINGS, i64::from(building.id), "StringID") {
            members.push((id, "name"));
        }
        if let Some(id) = int_field(doc, BUILDINGS, i64::from(building.id), "UIExtTTId") {
            members.extend(description_pairs(doc, id));
        }
        consumed.extend(members.iter().map(|(id, _)| *id));
        let group = TextGroup {
            heading,
            members,
            languages: languages.as_slice(),
        };
        edited |= text_group_card(ui, doc, faction, state, &group, notice);
        ui.add_space(style::SPACE_2);
    }
    for upgrade in faction
        .buildings
        .iter()
        .flat_map(|building| building.upgrades.iter())
    {
        let mut members: Vec<(u16, &'static str)> = Vec::new();
        if let Some(id) = int_field(doc, UPGRADES, i64::from(*upgrade), "StringID") {
            members.push((id, "name"));
        }
        if let Some(id) = int_field(doc, UPGRADES, i64::from(*upgrade), "UIExtTTId") {
            members.extend(description_pairs(doc, id));
        }
        consumed.extend(members.iter().map(|(id, _)| *id));
        let group = TextGroup {
            heading: format!("Research #{upgrade}"),
            members,
            languages: languages.as_slice(),
        };
        edited |= text_group_card(ui, doc, faction, state, &group, notice);
        ui.add_space(style::SPACE_2);
    }
    // The faction's own name leads the rest: it is the one a modder came to change.
    let mut texts: Vec<NamedText> = named_texts(faction, doc)
        .into_iter()
        .filter(|text| !consumed.contains(&text.id))
        .collect();
    texts.sort_by_key(|text| text.id != faction.name_text);
    let focus = state.focus.take().and_then(|focus| match focus {
        Focus::Text(id) => Some(id),
        Focus::Missing => texts
            .iter()
            .find(|text| doc.text_languages(text.id).len() < languages.len())
            .map(|text| text.id),
    });
    for text in texts {
        let rows = doc.text_languages(text.id);
        let present: Vec<u8> = rows.iter().map(|(language, _)| *language).collect();
        let missing: Vec<u8> = languages
            .iter()
            .copied()
            .filter(|language| !present.contains(language))
            .collect();
        let heading = role_heading(&text.roles);
        let filled: Vec<u8> = state
            .filled
            .get(&text.id)
            .map(|filled| {
                filled
                    .iter()
                    .copied()
                    .filter(|language| present.contains(language))
                    .collect()
            })
            .unwrap_or_default();
        let card = egui::Frame::new()
            .fill(theme.bg2)
            .stroke(egui::Stroke::new(1.0, theme.line))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label(egui::RichText::new(&heading).strong().color(theme.text));
                    if text.roles.len() > HEADING_ROLES {
                        label.on_hover_text(text.roles.join(", "));
                    }
                    badge(ui, BadgeTone::Neutral, &format!("text {}", text.id));
                    if !missing.is_empty() {
                        badge(ui, BadgeTone::Warn, &format!("{} missing", missing.len()));
                    }
                    if !filled.is_empty() {
                        badge(ui, BadgeTone::Ok, &format!("{} just filled", filled.len()));
                    }
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        Some(Icon::Copy),
                        "Fill missing",
                        !missing.is_empty(),
                        if missing.is_empty() {
                            "this row has every language already"
                        } else {
                            "write the English words into every language the row lacks, in one \
                             step"
                        },
                    )
                    .clicked()
                    {
                        match fill_missing(doc, faction, text.id, &missing) {
                            Ok(filled) => {
                                state.filled.insert(text.id, filled);
                                edited = true;
                            }
                            Err(e) => *notice = Some((true, e)),
                        }
                    }
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        Some(Icon::Eye),
                        "Open row",
                        true,
                        "show the text row in Game data (all its columns)",
                    )
                    .clicked()
                    {
                        state.open_row = Some((TEXT, i64::from(text.id)));
                    }
                });
                for language in &languages {
                    let words = rows
                        .iter()
                        .find(|(l, _)| l == language)
                        .map_or_else(String::new, |(_, words)| words.clone());
                    let key = (text.id, *language);
                    let mut buffer = state
                        .drafts
                        .get(&key)
                        .cloned()
                        .unwrap_or_else(|| words.clone());
                    ui.horizontal(|ui| {
                        let name = crate::ui::language_name(usize::from(*language));
                        let (label, colour) = if filled.contains(language) {
                            (format!("{name} (filled)"), theme.ok)
                        } else if words.is_empty() {
                            (format!("{name} (missing)"), theme.warn)
                        } else {
                            (name.to_string(), theme.dim)
                        };
                        ui.add_sized(
                            egui::vec2(110.0, 24.0),
                            egui::Label::new(egui::RichText::new(label).small().color(colour)),
                        );
                        let response =
                            ui.add(widgets::line_edit(&mut buffer).desired_width(f32::INFINITY));
                        let changed = buffer != words;
                        if response.changed() {
                            state.drafts.insert(key, buffer.clone());
                        }
                        let commit = response.lost_focus()
                            || (changed
                                && response.has_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        if commit {
                            if !changed {
                                state.drafts.remove(&key);
                            } else {
                                let step = format!(
                                    "{}: {} (language {}) = {}",
                                    faction.name,
                                    crate::ui::language_name(usize::from(*language)),
                                    language,
                                    buffer
                                );
                                let result = as_step(doc, step, |doc| {
                                    doc.set_text_in(text.id, *language, &buffer)
                                });
                                match result {
                                    Ok(()) => {
                                        state.drafts.remove(&key);
                                        edited = true;
                                    }
                                    Err(e) => *notice = Some((true, e.to_string())),
                                }
                            }
                        }
                    });
                }
            });
        if focus == Some(text.id) {
            card.response.scroll_to_me(Some(egui::Align::Center));
        }
        ui.add_space(style::SPACE_2);
    }
    edited
}

/// Rename the faction's own name text in one language (a scripted step: the id is not known to
/// the script, the shell resolves it from the selected faction).
pub fn rename_faction(
    doc: &mut TableDoc,
    faction: &Faction,
    language: u8,
    words: &str,
) -> Result<String, String> {
    let spec = format!("{},{language},{words}", faction.name_text);
    set_name(doc, &faction.name, &spec)
}

/// A scripted step's `name=TEXTID,LANG|*,WORDS` (EDITOR-FACTION-9): set one language - or every
/// language the code pages can store (`*`) - of one text row as one History step. Returns the
/// step's words.
pub fn set_name(doc: &mut TableDoc, faction_name: &str, spec: &str) -> Result<String, String> {
    let mut parts = spec.splitn(3, ',');
    let id: u16 = parts
        .next()
        .unwrap_or_default()
        .trim()
        .parse()
        .map_err(|_| "faction:name needs TEXTID,LANG,WORDS".to_string())?;
    let language = parts.next().unwrap_or_default().trim();
    let words = parts.next().unwrap_or_default().to_string();
    if language == "*" {
        let step = format!("{faction_name}: every language = {words}");
        as_step(doc, step.clone(), |doc| doc.set_text_all(id, &words))
            .map_err(|e| e.to_string())?;
        return Ok(step);
    }
    let language: u8 = language
        .parse()
        .map_err(|_| "faction:name needs TEXTID,LANG,WORDS".to_string())?;
    let step = format!(
        "{faction_name}: {} (language {language}) = {words}",
        crate::ui::language_name(usize::from(language))
    );
    as_step(doc, step.clone(), |doc| {
        doc.set_text_in(id, language, &words)
    })
    .map_err(|e| e.to_string())?;
    Ok(step)
}

/// Rename one table row's name text (`StringID`) in every language in one History step: the
/// `faction:rename-building=`, `rename-unit=`, `rename-upgrade=`, `rename-item=` and
/// `rename-object=` scripted steps. Returns the step's words.
pub fn rename_row_text(
    doc: &mut TableDoc,
    chunk: u16,
    key: u16,
    words: &str,
) -> Result<String, String> {
    let text = doc
        .value_of(chunk, i64::from(key), "StringID")
        .and_then(|v| v.as_i64())
        .and_then(|v| u16::try_from(v).ok())
        .filter(|id| *id != 0)
        .ok_or_else(|| format!("table {chunk} row {key} has no name text"))?;
    let old = doc.display_name(chunk, i64::from(key));
    let old = old.trim();
    let step = if old.is_empty() {
        format!("{} #{key}: every language = {words}", table_word(chunk))
    } else {
        format!("{}: every language = {words}", old)
    };
    as_step(doc, step.clone(), |doc| doc.set_text_all(text, words)).map_err(|e| e.to_string())?;
    Ok(step)
}

fn table_word(chunk: u16) -> &'static str {
    match chunk {
        super::model::BUILDINGS => "building",
        super::model::UNITS => "unit",
        super::model::UPGRADES => "upgrade",
        super::model::ITEMS => "item",
        super::model::OBJECTS => "object",
        super::model::RACES => "race",
        _ => "row",
    }
}

/// Fill every missing language of every name the faction references from English, one History
/// step per row. Returns the text ids written, each with the languages it gained.
pub fn fill_all_missing(
    doc: &mut TableDoc,
    faction: &Faction,
) -> Result<Vec<(u16, Vec<u8>)>, String> {
    let languages = doc.languages();
    let mut written = Vec::new();
    for text in named_texts(faction, doc) {
        let present: Vec<u8> = doc
            .text_languages(text.id)
            .into_iter()
            .map(|(language, _)| language)
            .collect();
        let missing: Vec<u8> = languages
            .iter()
            .copied()
            .filter(|language| !present.contains(language))
            .collect();
        if missing.is_empty() {
            continue;
        }
        let filled = fill_missing(doc, faction, text.id, &missing)?;
        written.push((text.id, filled));
    }
    Ok(written)
}

/// Write the English words into every language the row lacks (one History step); returns the
/// languages written. A language whose code page lacks a letter of the words stays missing.
fn fill_missing(
    doc: &mut TableDoc,
    faction: &Faction,
    id: u16,
    missing: &[u8],
) -> Result<Vec<u8>, String> {
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    let rows = doc.text_languages(id);
    let english = rows
        .iter()
        .find(|(language, _)| *language == 1)
        .or_else(|| rows.first())
        .map(|(_, words)| words.clone())
        .unwrap_or_default();
    if english.is_empty() {
        return Err(format!(
            "text {id} has no words to fill the {} missing language{} from",
            missing.len(),
            crate::ui::widgets::plural_suffix(missing.len())
        ));
    }
    let missing: Vec<u8> = missing
        .iter()
        .copied()
        .filter(|language| sf_data::language::encode_text(&english, *language).is_some())
        .collect();
    if missing.is_empty() {
        return Err(format!(
            "'{english}' has letters the missing languages cannot store; type their names"
        ));
    }
    as_step(
        doc,
        format!(
            "{}: '{}' filled into language{} {}",
            faction.name,
            english,
            crate::ui::widgets::plural_suffix(missing.len()),
            missing
                .iter()
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        |doc| -> Result<(), crate::dbedit::model::EditError> {
            for language in &missing {
                doc.set_text_in(id, *language, &english)?;
            }
            Ok(())
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(missing)
}

/// The icon and portrait rows the two look checks own: what each plan draws and whether a unit's
/// portrait comes from equipment or a head. The row itself is edited in Game data.
fn icons(ui: &mut egui::Ui, doc: &TableDoc, faction: &Faction, state: &mut LookState) -> bool {
    let theme = style::theme(ui.ctx());
    ui.label(
        egui::RichText::new("Icons and portraits")
            .strong()
            .size(style::HEADING)
            .color(theme.text),
    );
    ui.label(
        egui::RichText::new(
            "A plan item has its own icon; a unit's portrait is drawn from its equipment \
             or its creature's head.",
        )
        .small()
        .color(theme.mute),
    );
    ui.add_space(style::SPACE_1);
    let mut edited = false;
    widgets::property_value(
        ui,
        "Plan icons",
        &format!(
            "{} / {} plan{} with a resolvable icon",
            faction
                .plans
                .iter()
                .filter(|plan| super::rules::plan_icon_resolvable(plan))
                .count(),
            faction.plans.len(),
            crate::ui::widgets::plural_suffix(faction.plans.len())
        ),
        &PropertyState::new("", None),
        None,
        "faction.icons: every plan needs a real 2012 picture (not empty or ui_oth_dummy)",
    );
    ui.horizontal_wrapped(|ui| {
        for plan in &faction.plans {
            let has_icon = super::rules::plan_icon_resolvable(plan);
            let label = format!(
                "plan #{} · {}",
                plan.item,
                plan.icon.clone().unwrap_or_else(|| "no icon".to_string())
            );
            if ui
                .add(
                    egui::Button::new(egui::RichText::new(label).small().color(if has_icon {
                        theme.dim
                    } else {
                        theme.warn
                    }))
                    .fill(theme.bg3)
                    .stroke(egui::Stroke::new(1.0, theme.line_strong)),
                )
                .on_hover_text("open the plan item's icon row in Game data")
                .clicked()
            {
                state.open_row = Some((ITEM_UI, i64::from(plan.item)));
                edited = true;
            }
        }
    });
    let no_portrait: Vec<_> = faction
        .roster_units()
        .into_iter()
        .filter(|unit| {
            unit.equipment_rows == 0
                && doc
                    .value_of(super::model::CREATURES, i64::from(unit.creature), "Head")
                    .and_then(|head| head.as_i64())
                    .is_none_or(|head| head == 0)
        })
        .collect();
    if no_portrait.is_empty() {
        badge(
            ui,
            BadgeTone::Ok,
            &format!(
                "{} portrait{} from equipment or a head",
                faction.roster_units().len(),
                crate::ui::widgets::plural_suffix(faction.roster_units().len())
            ),
        );
    } else {
        ui.horizontal_wrapped(|ui| {
            badge(
                ui,
                BadgeTone::Warn,
                &format!(
                    "{} unit{} without a portrait source",
                    no_portrait.len(),
                    crate::ui::widgets::plural_suffix(no_portrait.len())
                ),
            );
            for unit in &no_portrait {
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new(&unit.name).small().color(theme.warn),
                        )
                        .fill(theme.bg3)
                        .stroke(egui::Stroke::new(1.0, theme.line_strong)),
                    )
                    .on_hover_text("open the unit's row in Game data")
                    .clicked()
                {
                    state.open_row = Some((super::model::UNITS, i64::from(unit.id)));
                    edited = true;
                }
            }
        });
    }
    edited
}

/// A 2059 description row set's texts, with what each one is in the pair (`header`,
/// `description`; the faction-editor gaps).
fn description_pairs(doc: &TableDoc, description: u16) -> Vec<(u16, &'static str)> {
    let mut out = Vec::new();
    for row in doc.child_rows(DESCRIPTIONS, i64::from(description)) {
        for (name, what) in [
            ("HeaderStringId", "header"),
            ("TextStringId", "description"),
        ] {
            if let Some(id) = row
                .fields
                .iter()
                .find(|field| field.name == name)
                .and_then(|field| field.value.as_i64())
                .and_then(|id| u16::try_from(id).ok())
                .filter(|id| *id != 0)
            {
                out.push((id, what));
            }
        }
    }
    out
}

/// One building's or research's text card: the role heading, then every member text's language
/// rows under a small `what` label (the same edit commit the flat list's cards use).
struct TextGroup<'a> {
    heading: String,
    members: Vec<(u16, &'static str)>,
    languages: &'a [u8],
}

fn text_group_card(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    faction: &Faction,
    state: &mut LookState,
    group: &TextGroup<'_>,
    notice: &mut Option<(bool, String)>,
) -> bool {
    if group.members.is_empty() {
        return false;
    }
    let theme = style::theme(ui.ctx());
    let missing_total: usize = group
        .members
        .iter()
        .map(|(id, _)| {
            let present: Vec<u8> = doc
                .text_languages(*id)
                .into_iter()
                .map(|(language, _)| language)
                .collect();
            group
                .languages
                .iter()
                .filter(|language| !present.contains(language))
                .count()
        })
        .sum();
    let mut edited = false;
    egui::Frame::new()
        .fill(theme.bg2)
        .stroke(egui::Stroke::new(1.0, theme.line))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(&group.heading)
                        .strong()
                        .color(theme.text),
                );
                for (id, what) in &group.members {
                    badge(ui, BadgeTone::Neutral, &format!("{what} {}", id));
                }
                if missing_total > 0 {
                    badge(
                        ui,
                        BadgeTone::Warn,
                        &format!(
                            "{missing_total} missing translation{}",
                            crate::ui::widgets::plural_suffix(missing_total)
                        ),
                    );
                }
            });
            for (id, what) in &group.members {
                ui.label(
                    egui::RichText::new(what.to_string())
                        .small()
                        .strong()
                        .color(theme.dim),
                );
                edited |= language_rows(ui, doc, faction, state, *id, group.languages, notice);
            }
        });
    edited
}

/// One text's language rows and their edit commits (the flat list's card edit half, shared with
/// the role-group cards).
fn language_rows(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    faction: &Faction,
    state: &mut LookState,
    text_id: u16,
    languages: &[u8],
    notice: &mut Option<(bool, String)>,
) -> bool {
    let theme = style::theme(ui.ctx());
    let rows = doc.text_languages(text_id);
    let present: Vec<u8> = rows.iter().map(|(language, _)| *language).collect();
    let filled: Vec<u8> = state
        .filled
        .get(&text_id)
        .map(|filled| {
            filled
                .iter()
                .copied()
                .filter(|language| present.contains(language))
                .collect()
        })
        .unwrap_or_default();
    let mut edited = false;
    for language in languages {
        let words = rows
            .iter()
            .find(|(l, _)| l == language)
            .map_or_else(String::new, |(_, words)| words.clone());
        let key = (text_id, *language);
        let mut buffer = state
            .drafts
            .get(&key)
            .cloned()
            .unwrap_or_else(|| words.clone());
        ui.horizontal(|ui| {
            let name = crate::ui::language_name(usize::from(*language));
            let (label, colour) = if filled.contains(language) {
                (format!("{name} (filled)"), theme.ok)
            } else if words.is_empty() {
                (format!("{name} (missing)"), theme.warn)
            } else {
                (name.to_string(), theme.dim)
            };
            ui.add_sized(
                egui::vec2(110.0, 24.0),
                egui::Label::new(egui::RichText::new(label).small().color(colour)),
            );
            let response = ui.add(widgets::line_edit(&mut buffer).desired_width(f32::INFINITY));
            let changed = buffer != words;
            if response.changed() {
                state.drafts.insert(key, buffer.clone());
            }
            let commit = response.lost_focus()
                || (changed
                    && response.has_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if commit {
                if !changed {
                    state.drafts.remove(&key);
                } else {
                    let step = format!(
                        "{}: {} (language {}) = {}",
                        faction.name,
                        crate::ui::language_name(usize::from(*language)),
                        language,
                        buffer
                    );
                    let result = as_step(doc, step, |doc| {
                        doc.set_text_in(text_id, *language, &buffer)
                    });
                    match result {
                        Ok(()) => {
                            state.drafts.remove(&key);
                            edited = true;
                        }
                        Err(e) => *notice = Some((true, e.to_string())),
                    }
                }
            }
        });
    }
    edited
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn a_look_round_trips_through_the_project_file() {
        let dir = std::env::temp_dir().join(format!("faction_look_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut looks = Looks::load(Some(&dir));
        assert_eq!(looks.stored(7), None);
        assert_eq!(looks.look(1).colour, shipped_colour(1).unwrap());
        assert_eq!(looks.look(7).colour, default_look(7).colour);
        assert!(looks.set(
            7,
            Look {
                colour: [0x3d, 0x9c, 0x99],
                crest: Crest::Shield
            }
        ));
        // A second identical write is no change (no new staged file).
        assert!(!looks.set(
            7,
            Look {
                colour: [0x3d, 0x9c, 0x99],
                crest: Crest::Shield
            }
        ));
        let read = Looks::load(Some(&dir));
        assert_eq!(
            read.stored(7),
            Some(Look {
                colour: [0x3d, 0x9c, 0x99],
                crest: Crest::Shield
            })
        );
        // The file holds the words, not debug output.
        let text = String::from_utf8(crate::staged::read(&dir.join(FILE)).unwrap()).unwrap();
        assert!(text.contains("\"colour\": \"#3d9c99\""), "{text}");
        assert!(text.contains("\"crest\": \"shield\""), "{text}");
        let mut read = read;
        assert!(read.reset(7));
        assert_eq!(read.stored(7), None);
        assert_eq!(Looks::load(Some(&dir)).stored(7), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_or_unknown_look_file_falls_back_instead_of_failing() {
        let dir = std::env::temp_dir().join(format!("faction_look_bad_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("layout")).unwrap();
        std::fs::write(dir.join(FILE), b"{ not json").unwrap();
        assert_eq!(Looks::load(Some(&dir)).stored(7), None);
        // An unknown crest keeps the colour; an unreadable colour drops the entry.
        std::fs::write(
            dir.join(FILE),
            br##"{ "9": { "colour": "#112233", "crest": "nonsense" },
                   "10": { "colour": "blue", "crest": "flag" } }"##,
        )
        .unwrap();
        let looks = Looks::load(Some(&dir));
        assert_eq!(
            looks.stored(9),
            Some(Look {
                colour: [0x11, 0x22, 0x33],
                crest: Crest::Flag
            })
        );
        assert_eq!(looks.stored(10), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_language_edit_keeps_the_other_languages_and_fills_the_missing_ones() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            println!("skip: no install");
            return;
        };
        let Ok(mut doc) = TableDoc::load_install(&install) else {
            println!("skip: the install's database is not readable");
            return;
        };
        let language = doc.languages().first().copied().unwrap_or(1);
        // A text id with rows in the shipped table (the human race's name).
        let id = doc
            .keys(TEXT)
            .into_iter()
            .find(|id| {
                !doc.text_languages(u16::try_from(*id).unwrap_or(0))
                    .is_empty()
            })
            .and_then(|id| u16::try_from(id).ok())
            .unwrap();
        let before = doc.text_languages(id);
        let english = before
            .iter()
            .find(|(l, _)| *l == language)
            .map(|(_, words)| words.clone())
            .unwrap();
        assert_eq!(
            set_name(&mut doc, "Probe", &format!("{id},{language},Changed words")).unwrap(),
            format!(
                "Probe: {} (language {language}) = Changed words",
                crate::ui::language_name(usize::from(language))
            )
        );
        let after = doc.text_languages(id);
        assert!(after
            .iter()
            .any(|(l, words)| *l == language && words == "Changed words"));
        // Every language the row had before keeps its words.
        for (language, words) in before.iter().filter(|(l, _)| *l != language) {
            assert!(
                after.iter().any(|(l, kept)| l == language && kept == words),
                "language {language} kept its words"
            );
        }
        // Fill the missing languages from the row's first language.
        let missing: Vec<u8> = doc
            .languages()
            .into_iter()
            .filter(|language| !after.iter().any(|(l, _)| l == language))
            .collect();
        if !missing.is_empty() {
            fill_missing(
                &mut doc,
                &Faction {
                    name: "Probe".to_string(),
                    ..probe_faction()
                },
                id,
                &missing,
            )
            .unwrap();
            let filled: Vec<u8> = doc.text_languages(id).into_iter().map(|(l, _)| l).collect();
            for language in &missing {
                assert!(filled.contains(language), "language {language} was filled");
            }
        }
        let _ = english;
    }

    /// A faction model with only what `fill_missing` reads (its name).
    fn probe_faction() -> Faction {
        Faction {
            race: 0,
            faction: 0,
            name: "Probe".to_string(),
            name_text: 0,
            source_race: None,
            ai: None,
            ai_error: None,
            rune_race: 0,
            worker_body: None,
            headquarters: None,
            monument: None,
            buildings: Vec::new(),
            units: Vec::new(),
            worker_runes: Vec::new(),
            plans: Vec::new(),
            relations: Vec::new(),
            incoming_relations: Vec::new(),
            resources: Vec::new(),
            start: Default::default(),
        }
    }

    #[test]
    fn the_colour_words_parse_both_lengths_and_refuse_the_rest() {
        assert_eq!(parse_hex("#112233"), Some([0x11, 0x22, 0x33]));
        assert_eq!(parse_hex("a0b0c0"), Some([0xa0, 0xb0, 0xc0]));
        assert_eq!(parse_hex("#abc"), Some([0xaa, 0xbb, 0xcc]));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex(""), None);
        assert_eq!(parse_hex("#12345g"), None);
        assert_eq!(hex([0xd, 0x9c, 0x99]), "#0d9c99");
        for crest in Crest::ALL {
            assert_eq!(Crest::from_id(crest.id()), crest);
        }
        assert_eq!(Crest::from_id("no such crest"), Crest::Flag);
    }
}
