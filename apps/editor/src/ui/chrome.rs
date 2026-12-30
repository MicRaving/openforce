// SPDX-License-Identifier: GPL-3.0-or-later
//! The window chrome around the editors: the title bar and the left icon rail.
//!
//! Owner's design (2026-11-25, `target/editorux12/mockups/shell.html`, "UX-02"): one title bar
//! with the product, the **project chip** (name, version, saved/unsaved dot and its menu), Undo,
//! Redo, **Save**, **Check mod** with its problem counts and **Play (F5)**; one left rail with the
//! owner's sections in their groups. The old tabs run unchanged inside this frame: a rail item
//! routes to the tab that carries its content ([`crate::sections::Section::route`]).
//!
//! A control that cannot do anything is drawn disabled and its hover text says why. The rail's
//! bottom item opens the Settings tab.
//!
//! The shell ([`crate::app`]) owns the panels this is drawn in; [`title_bar`] and [`rail`] are
//! content only.

use crate::sections::{Group, Section};
use crate::ui::icons::Icon;
use crate::ui::style::{self, EMBER_FORGE};
use crate::ui::widgets::{self, ButtonKind};

/// Whether one title-bar control can do anything this frame, and the sentence its hover shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quick {
    pub enabled: bool,
    pub why: String,
}

impl Quick {
    /// A control that works, with what it will do.
    pub fn on(why: impl Into<String>) -> Self {
        Self {
            enabled: true,
            why: why.into(),
        }
    }

    /// A control that cannot do anything, with the reason.
    pub fn off(why: impl Into<String>) -> Self {
        Self {
            enabled: false,
            why: why.into(),
        }
    }
}

/// The problem counts the `Check mod` button shows beside its word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProblemCounts {
    /// Whether any check has run (the Problems service is live from UX-04).
    pub checked: bool,
    pub errors: usize,
    pub warnings: usize,
}

impl ProblemCounts {
    /// The counts of the one Problems service ([`crate::ui::problems`]).
    pub fn new(checked: bool, errors: usize, warnings: usize) -> Self {
        Self {
            checked,
            errors,
            warnings,
        }
    }
}

/// Everything the title bar draws.
#[derive(Clone, Copy, Debug)]
pub struct TitleState<'a> {
    /// The project's display name.
    pub project: &'a str,
    /// The project's version.
    pub version: &'a str,
    /// The project file, when it has been saved once.
    pub file: Option<&'a std::path::Path>,
    /// Whether a project is open at all (the start page's own state says no).
    pub has_project: bool,
    /// Whether the project (or its map) has unsaved changes.
    pub dirty: bool,
    pub undo: &'a Quick,
    pub redo: &'a Quick,
    pub save: &'a Quick,
    pub check: &'a Quick,
    pub play: &'a Quick,
    /// The map Play would start, for the button's word.
    pub play_on: Option<&'a str>,
    pub problems: ProblemCounts,
    /// The key Save answers to now (its hint beside the button; a rebind changes it).
    pub save_key: &'a str,
    /// The key Play answers to now.
    pub play_key: &'a str,
    /// The key the shortcut overlay answers to now.
    pub keys_key: &'a str,
}

/// What the title bar asked for this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarAction {
    Undo,
    Redo,
    Save,
    /// Check the saved project and fill the Problems dock.
    CheckMod,
    Play,
    /// The Play split button's arrow: which map Play starts.
    PlayMenu,
    /// The command palette (the search field, Ctrl+K).
    Palette,
    /// The keyboard shortcut overlay (F1).
    Shortcuts,
    // The project chip's menu.
    NewProject,
    OpenProject,
    OpenMap,
    /// A blank map of a chosen size, ground, height and climate (EDAUD-47).
    NewMap,
    /// The start page: recent projects, templates and the game folder.
    StartPage,
    SaveAs,
    /// Open the Settings tab (Ctrl+,, the rail's last item, the start page's Change).
    Settings,
    /// Export the mod for the original SpellForce (`crate::original`).
    ExportOriginal,
    /// Close the open project and return to the start page.
    CloseProject,
    Quit,
}

impl BarAction {
    /// The menu entries, in the order the chip lists them (`None` is a separator).
    pub const MENU: [Option<BarAction>; 12] = [
        Some(BarAction::NewProject),
        Some(BarAction::OpenProject),
        Some(BarAction::OpenMap),
        Some(BarAction::NewMap),
        Some(BarAction::StartPage),
        None,
        Some(BarAction::SaveAs),
        Some(BarAction::ExportOriginal),
        None,
        Some(BarAction::Settings),
        // The sound and video window is gone (EDAUD-25): the Assets hub's Browse page holds the
        // sound library, and its inspector plays every file.
        Some(BarAction::CloseProject),
        Some(BarAction::Quit),
    ];

    /// A menu entry's words.
    pub fn label(self) -> &'static str {
        match self {
            BarAction::NewProject => "New project",
            BarAction::OpenProject => "Open project…",
            BarAction::OpenMap => "Open map…",
            BarAction::NewMap => "New map…",
            BarAction::StartPage => "Start page",
            BarAction::SaveAs => "Save as…",
            BarAction::Settings => "Settings…",
            BarAction::ExportOriginal => "Export for the original SpellForce…",
            BarAction::CloseProject => "Close the project",
            BarAction::Quit => "Close the editor",
            BarAction::Undo => "Undo",
            BarAction::Redo => "Redo",
            BarAction::Save => "Save",
            BarAction::CheckMod => "Check mod",
            BarAction::Play => "Play",
            BarAction::PlayMenu => "Play on another map…",
            BarAction::Shortcuts => "Keyboard shortcuts",
            BarAction::Palette => "Run a command…",
        }
    }

    /// A menu entry's hover text.
    pub fn hint(self) -> &'static str {
        match self {
            BarAction::NewProject => "Start a mod project with a name, a folder and a template",
            BarAction::OpenProject => "Open a mod project you saved earlier",
            BarAction::OpenMap => "Open a map from the game folder or a map file to edit it",
            BarAction::NewMap => {
                "Make a blank map: its size, ground, height and climate from the game's own options"
            }
            BarAction::StartPage => "Recent projects, templates and the game folder",
            BarAction::SaveAs => "Save the current work under a new name or folder",
            BarAction::Settings => {
                "Open the Settings tab: the game folder, interface scale, language, autosave and recent projects"
            }
            BarAction::ExportOriginal => {
                "Write the mod the way the original SpellForce 1.66 reads it"
            }
            BarAction::CloseProject => "Close the project and go back to the start page",
            BarAction::Quit => "Close the editor",
            _ => "",
        }
    }
}

/// Draw the title bar: product, project chip, Undo/Redo, Save, then Check mod and Play at the
/// right edge. `play_anchor` receives the arrow's rect every frame, so the Play menu drops down
/// from the button it belongs to (EDT-11).
pub fn title_bar(
    ui: &mut egui::Ui,
    state: &TitleState<'_>,
    play_anchor: &mut Option<egui::Rect>,
) -> Option<BarAction> {
    let mut action = None;
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = style::SPACE_2;
        product_chip(ui);
        ui.add_space(style::SPACE_1);
        if let Some(chosen) = project_chip(ui, state) {
            action = Some(chosen);
        }
        separator(ui);
        if widgets::icon_button(ui, Icon::Undo, &state.undo.why, state.undo.enabled).clicked()
            && state.undo.enabled
        {
            action = Some(BarAction::Undo);
        }
        if widgets::icon_button(ui, Icon::Redo, &state.redo.why, state.redo.enabled).clicked()
            && state.redo.enabled
        {
            action = Some(BarAction::Redo);
        }
        let save = widgets::button(
            ui,
            ButtonKind::Ghost,
            Some(Icon::Save),
            "Save",
            state.save.enabled,
            &state.save.why,
        );
        key_hint(ui, state.save_key);
        if save.clicked() && state.save.enabled {
            action = Some(BarAction::Save);
        }
        // The right edge, read left to right: Check mod and its counts, the shortcuts, then the
        // primary Play with its key. The layout runs right to left, so it is built in reverse.
        // This group takes its measured width first; the search field gets what is left between
        // Save and Check mod, so no part is ever drawn over another.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            key_hint(ui, state.play_key);
            let full_label = match state.play_on {
                Some(map) => format!("Play on {map}"),
                None => "Play".to_string(),
            };
            // A long map name is elided in its middle before it squeezes the search field out.
            let play_room = (ui.available_width() - RIGHT_REST - SEARCH_MIN).max(PLAY_TEXT_MIN);
            let play_label = fit_text(
                ui,
                &full_label,
                &egui::FontId::proportional(style::BUTTON),
                play_room,
            );
            let play_why = if play_label == full_label {
                state.play.why.clone()
            } else {
                format!("{full_label}\n{}", state.play.why)
            };
            let play = widgets::button(
                ui,
                ButtonKind::Primary,
                Some(Icon::Play),
                &play_label,
                state.play.enabled,
                &play_why,
            );
            if play.clicked() && state.play.enabled {
                action = Some(BarAction::Play);
            }
            // The split button's arrow: the maps Play can start (UX-07). Its rect is the popup's
            // anchor, so the menu drops down from the arrow and not from somewhere else.
            let arrow = widgets::button(
                ui,
                ButtonKind::Ghost,
                Some(Icon::ChevronDown),
                "",
                true,
                "Choose which map Play saves everything for and starts",
            );
            *play_anchor = Some(arrow.rect);
            if arrow.clicked() {
                action = Some(BarAction::PlayMenu);
            }
            separator(ui);
            if widgets::icon_button(
                ui,
                Icon::Info,
                &format!("Keyboard shortcuts ({})", state.keys_key),
                true,
            )
            .clicked()
            {
                action = Some(BarAction::Shortcuts);
            }
            // The right-to-left layout draws the first badge at the right end: add the warnings
            // before the errors so the pair reads "errors, warnings" from left to right, as the
            // Problems tab's own badges do.
            if state.problems.checked && state.problems.warnings > 0 {
                widgets::badge(
                    ui,
                    widgets::BadgeTone::Warn,
                    &state.problems.warnings.to_string(),
                );
            }
            if state.problems.checked && state.problems.errors > 0 {
                widgets::badge(
                    ui,
                    widgets::BadgeTone::Error,
                    &state.problems.errors.to_string(),
                );
            }
            if state.problems.checked && state.problems.errors == 0 && state.problems.warnings == 0
            {
                widgets::badge(ui, widgets::BadgeTone::Ok, "ok");
            }
            let check = widgets::button(
                ui,
                ButtonKind::Ghost,
                Some(Icon::Check),
                "Check mod",
                state.check.enabled,
                &state.check.why,
            );
            if check.clicked() && state.check.enabled {
                action = Some(BarAction::CheckMod);
            }
            // The gap that is left, filled from the left so the field stays beside Save.
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let width = ui.available_width().min(SEARCH_WIDTH);
                if width >= SEARCH_ICON && palette_field(ui, width) {
                    action = Some(BarAction::Palette);
                }
            });
        });
    });
    action
}

/// The search field's full width.
const SEARCH_WIDTH: f32 = 300.0;
/// The width the search field keeps while a long Play label is elided.
const SEARCH_MIN: f32 = 120.0;
/// The narrowest search field: its icon alone. With less room it is not drawn (Ctrl+K stays).
const SEARCH_ICON: f32 = 28.0;
/// What the right group needs after the Play key hint besides the Play label's words: the button's
/// icon and padding, the arrow, the divider, the shortcuts button, two count badges, Check mod and the gaps.
const RIGHT_REST: f32 = 320.0;
/// The Play label is never elided below this width.
const PLAY_TEXT_MIN: f32 = 90.0;
/// The widest project name the chip shows; its hover names the project file.
const PROJECT_NAME_MAX: f32 = 170.0;

/// `text`, or its middle-elided form when it is wider than `max` in `font`.
fn fit_text(ui: &egui::Ui, text: &str, font: &egui::FontId, max: f32) -> String {
    let width = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    if width(text) <= max {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut keep = chars.len().saturating_sub(1);
    loop {
        let tail = keep / 3;
        let mut short: String = chars.iter().take(keep - tail).collect();
        short.push('\u{2026}');
        short.extend(chars.iter().skip(chars.len() - tail));
        if keep <= 3 || width(&short) <= max {
            return short;
        }
        keep -= 1;
    }
}

/// The product chip: the "OF" mark and the editor's name.
fn product_chip(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(style::RADIUS),
        EMBER_FORGE.accent,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "OF",
        egui::FontId::proportional(style::SMALL),
        EMBER_FORGE.on_accent,
    );
    ui.label(
        egui::RichText::new("OpenForce Editor")
            .strong()
            .color(EMBER_FORGE.accent),
    );
}

/// The project chip: icon, name (the menu), version and the saved/unsaved dot.
fn project_chip(ui: &mut egui::Ui, state: &TitleState<'_>) -> Option<BarAction> {
    let mut action = None;
    egui::Frame::NONE
        .fill(EMBER_FORGE.bg2)
        .stroke(egui::Stroke::new(1.0, EMBER_FORGE.line))
        .corner_radius(egui::CornerRadius::same(style::RADIUS))
        .inner_margin(egui::Margin::symmetric(style::SPACE_2 as i8, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = style::SPACE_1;
                ui.label(Icon::Project.rich(style::ICON, EMBER_FORGE.dim));
                let name = if state.has_project {
                    state.project
                } else {
                    "No project open"
                };
                let name = fit_text(
                    ui,
                    name,
                    &egui::TextStyle::Button.resolve(ui.style()),
                    PROJECT_NAME_MAX,
                );
                let menu = ui.menu_button(egui::RichText::new(name).strong(), |ui| {
                    for entry in BarAction::MENU {
                        match entry {
                            Some(entry) => {
                                if ui
                                    .button(entry.label())
                                    .on_hover_text(entry.hint())
                                    .clicked()
                                {
                                    action = Some(entry);
                                    ui.close();
                                }
                            }
                            None => {
                                ui.separator();
                            }
                        }
                    }
                });
                let path = state
                    .file
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| {
                        if state.has_project {
                            "not saved yet".to_string()
                        } else {
                            "create or open one on the start page".to_string()
                        }
                    });
                menu.response.on_hover_text(if state.has_project {
                    format!("The project: {path}")
                } else {
                    "No project open: the start page creates or opens one".to_string()
                });
                if state.has_project && !state.version.is_empty() {
                    ui.label(
                        egui::RichText::new(format!("v{}", state.version))
                            .small()
                            .color(EMBER_FORGE.mute),
                    );
                }
                if state.has_project {
                    let (dot, _) =
                        ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    let (colour, word, why) = save_state(state);
                    ui.painter().circle_filled(dot.center(), 4.0, colour);
                    ui.label(egui::RichText::new(word).small().color(EMBER_FORGE.mute))
                        .on_hover_text(why);
                }
            });
        });
    action
}

/// The project chip's dot, word and hover: unsaved work, a new project with no file yet, or
/// everything written.
fn save_state(state: &TitleState<'_>) -> (egui::Color32, &'static str, &'static str) {
    if state.dirty {
        (
            EMBER_FORGE.warn,
            "unsaved",
            "This project has changes that are not written to the mod yet (Ctrl+S)",
        )
    } else if state.file.is_none() {
        (
            EMBER_FORGE.dim,
            "not saved yet",
            "A new project with no changes; Save chooses its file (Ctrl+S)",
        )
    } else {
        (
            EMBER_FORGE.ok,
            "saved",
            "Every change is written to the mod",
        )
    }
}

/// The palette field in the title bar: the mockup's search box, which opens the command palette
/// (Ctrl+K). It is a button, not a text field: the palette's own field takes the typing.
/// A narrow field cuts its sentence short, then drops it and the key hint.
fn palette_field(ui: &mut egui::Ui, width: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, style::CONTROL_SMALL),
        egui::Sense::click(),
    );
    let hovered = response.hovered();
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(style::RADIUS),
        if hovered {
            EMBER_FORGE.bg2
        } else {
            EMBER_FORGE.bg1
        },
    );
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(style::RADIUS),
        egui::Stroke::new(1.0, EMBER_FORGE.line_strong),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        egui::pos2(rect.left() + style::SPACE_2, rect.center().y),
        egui::Align2::LEFT_CENTER,
        Icon::Search.glyph(),
        egui::FontId::proportional(style::ICON_SMALL),
        EMBER_FORGE.mute,
    );
    let key = ui.painter().layout_no_wrap(
        "Ctrl+K".to_owned(),
        egui::FontId::monospace(style::SMALL),
        EMBER_FORGE.mute,
    );
    let words_left = rect.left() + style::SPACE_2 + 20.0;
    let mut words_right = rect.right() - style::SPACE_2;
    if words_right - key.size().x >= words_left {
        words_right -= key.size().x;
        ui.painter().galley(
            egui::pos2(words_right, rect.center().y - key.size().y * 0.5),
            key,
            EMBER_FORGE.mute,
        );
        words_right -= style::SPACE_2;
    }
    let room = words_right - words_left;
    if room >= 40.0 {
        let mut job = egui::text::LayoutJob::simple_singleline(
            "Search anything, or run a command…".to_owned(),
            egui::FontId::proportional(style::SMALL),
            EMBER_FORGE.mute,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let words = ui.painter().layout_job(job);
        ui.painter().galley(
            egui::pos2(words_left, rect.center().y - words.size().y * 0.5),
            words,
            EMBER_FORGE.mute,
        );
    }
    response
        .on_hover_text(
            "Run a command (Ctrl+K), or go to a map, table, row, script or faction (Ctrl+P)",
        )
        .clicked()
}

/// A one-pixel divider between groups of controls.
fn separator(ui: &mut egui::Ui) {
    ui.add_space(style::SPACE_1);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, 20.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::ZERO, EMBER_FORGE.line);
    ui.add_space(style::SPACE_1);
}

/// A keyboard shortcut hint beside a button.
fn key_hint(ui: &mut egui::Ui, text: &str) {
    let font = egui::FontId::monospace(style::SMALL);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, EMBER_FORGE.mute);
    let size = galley.size() + egui::vec2(2.0 * style::SPACE_1, 0.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(4), EMBER_FORGE.bg1);
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(4),
        egui::Stroke::new(1.0, EMBER_FORGE.line_strong),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(
        rect.center() - galley.size() * 0.5,
        galley,
        EMBER_FORGE.mute,
    );
    let _ = response;
}

/// Draw the left rail: the grouped sections, Settings pinned to the bottom.
///
/// `badges` is what the Problems service holds for each section ([`RailBadge`]).
///
/// Returns the item that was pressed this frame.
pub fn rail(ui: &mut egui::Ui, active: Option<Section>, badges: &[RailBadge]) -> Option<Section> {
    let mut chosen = None;
    let mut group: Option<Group> = None;
    egui::ScrollArea::vertical()
        .id_salt("rail-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let mut bottom: Vec<Section> = Vec::new();
            for section in Section::ALL {
                if section.group() == Group::Bottom {
                    bottom.push(section);
                    continue;
                }
                if group != Some(section.group()) {
                    group = Some(section.group());
                    if section.group() != Group::World {
                        ui.add_space(style::SPACE_2);
                    }
                    ui.label(
                        egui::RichText::new(section.group().title().to_uppercase())
                            .size(10.0)
                            .color(EMBER_FORGE.mute),
                    );
                    ui.add_space(2.0);
                }
                if rail_item(ui, section, active == Some(section), badges) {
                    chosen = Some(section);
                }
            }
            // Settings sits apart at the bottom, as in the mockup.
            ui.add_space(style::SPACE_6);
            for section in bottom {
                if rail_item(ui, section, active == Some(section), badges) {
                    chosen = Some(section);
                }
            }
        });
    chosen
}

/// A section's open findings: the count the rail shows on its item (the errors when it has any,
/// else the warnings).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RailBadge {
    pub section: Section,
    pub count: usize,
    pub error: bool,
}

impl RailBadge {
    /// The badges of a problem list: one per section with an error or a warning (a note alone
    /// asks for nothing).
    pub fn of(problems: &crate::ui::problems::Problems) -> Vec<RailBadge> {
        use crate::ui::problems::{Severity, Source};
        Source::ALL
            .into_iter()
            .filter_map(|source| {
                let rows = problems.rows_of(source);
                let count = |severity| rows.iter().filter(|r| r.severity == severity).count();
                let errors = count(Severity::Error);
                let warnings = count(Severity::Warning);
                (errors + warnings > 0).then_some(RailBadge {
                    section: match source {
                        Source::Map => Section::Maps,
                        Source::Package => Section::Project,
                        Source::Quest => Section::Campaign,
                        Source::Script => Section::Scripts,
                        Source::Faction => Section::Factions,
                        Source::Effect => Section::Effects,
                        Source::Asset => Section::Assets,
                        // "Works in the original?" findings concern the whole mod.
                        Source::Original => Section::Project,
                    },
                    count: if errors > 0 { errors } else { warnings },
                    error: errors > 0,
                })
            })
            .collect()
    }
}

/// One rail item: icon above its word, amber when it is the section on show.
fn rail_item(ui: &mut egui::Ui, section: Section, active: bool, badges: &[RailBadge]) -> bool {
    let height = 52.0;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    let enabled = section.enabled();
    let hovered = response.hovered() && enabled;
    if active {
        ui.painter().rect_filled(
            rect.shrink2(egui::vec2(4.0, 0.0)),
            egui::CornerRadius::same(style::RADIUS),
            EMBER_FORGE.accent_bg,
        );
        ui.painter().rect_filled(
            egui::Rect::from_min_size(
                rect.min + egui::vec2(0.0, 8.0),
                egui::vec2(3.0, rect.height() - 16.0),
            ),
            egui::CornerRadius::same(2),
            EMBER_FORGE.accent,
        );
    } else if hovered {
        ui.painter().rect_filled(
            rect.shrink2(egui::vec2(4.0, 0.0)),
            egui::CornerRadius::same(style::RADIUS),
            EMBER_FORGE.bg2,
        );
    }
    let ink = match (enabled, active) {
        (false, _) => EMBER_FORGE.mute,
        (true, true) => EMBER_FORGE.accent,
        (true, false) if hovered => EMBER_FORGE.text,
        _ => EMBER_FORGE.dim,
    };
    ui.painter().text(
        egui::pos2(rect.center().x, rect.top() + 18.0),
        egui::Align2::CENTER_CENTER,
        section.icon().glyph(),
        egui::FontId::proportional(20.0),
        ink,
    );
    ui.painter().text(
        egui::pos2(rect.center().x, rect.bottom() - 8.0),
        egui::Align2::CENTER_BOTTOM,
        section.title(),
        egui::FontId::proportional(style::SMALL),
        ink,
    );
    let mut summary = section.summary().to_string();
    if let Some(badge) = badges.iter().find(|b| b.section == section) {
        let (fill, colour) = widgets::badge_colors(
            if badge.error {
                widgets::BadgeTone::Error
            } else {
                widgets::BadgeTone::Warn
            },
            EMBER_FORGE,
        );
        let text = if badge.count > 99 {
            "99+".to_string()
        } else {
            badge.count.to_string()
        };
        let galley =
            ui.painter()
                .layout_no_wrap(text, egui::FontId::proportional(style::SMALL), colour);
        let size = egui::vec2((galley.size().x + 8.0).max(16.0), 16.0);
        let pill = egui::Rect::from_center_size(
            egui::pos2(rect.center().x + 18.0, rect.top() + 10.0),
            size,
        );
        ui.painter()
            .rect_filled(pill, egui::CornerRadius::same(8), fill);
        ui.painter()
            .galley(pill.center() - galley.size() * 0.5, galley, colour);
        summary = format!(
            "{summary}\n{} {}{} in the Problems dock",
            badge.count,
            if badge.error { "error" } else { "warning" },
            crate::ui::widgets::plural_suffix(badge.count)
        );
    }
    let response = response.on_hover_text(summary);
    response.clicked() && enabled
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::{Route, Tab};

    fn quick(on: bool) -> Quick {
        if on {
            Quick::on("it works")
        } else {
            Quick::off("nothing to do")
        }
    }

    fn state<'a>(on: &'a Quick, problems: ProblemCounts) -> TitleState<'a> {
        TitleState {
            project: "my-first-mod",
            version: "0.1.0",
            file: None,
            has_project: true,
            dirty: true,
            undo: on,
            redo: on,
            save: on,
            check: on,
            play: on,
            play_on: Some("000_Greyfell"),
            problems,
            save_key: "Ctrl+S",
            play_key: "F5",
            keys_key: "F1",
        }
    }

    fn frame<R>(
        ctx: &egui::Context,
        body: impl FnOnce(&mut egui::Ui) -> R,
    ) -> (egui::FullOutput, Option<R>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 900.0),
            )),
            ..egui::RawInput::default()
        };
        let mut body = Some(body);
        let mut answer = None;
        let mut output = ctx.run_pass(input, |ctx| {
            style::apply(ctx);
            ctx.root_ui(|ui| {
                if let Some(body) = body.take() {
                    answer = Some(body(ui));
                }
            });
        });
        output.textures_delta.clear();
        (output, answer)
    }

    #[test]
    fn the_title_bar_draws_and_asks_for_nothing_without_a_click() {
        let ctx = egui::Context::default();
        let on = quick(true);
        let mut anchor = None;
        let (output, answer) = frame(&ctx, |ui| {
            title_bar(ui, &state(&on, ProblemCounts::default()), &mut anchor)
        });
        assert!(!output.shapes.is_empty(), "the title bar draws");
        assert_eq!(answer, Some(None));
    }

    /// Every text of one title bar drawn in a window `width` wide, and every outlined box.
    fn laid_out(
        width: f32,
        shown: &TitleState<'_>,
    ) -> (Vec<(String, egui::Rect)>, Vec<egui::Rect>) {
        let ctx = egui::Context::default();
        let mut shapes = Vec::new();
        // The first frame installs the fonts; the second lays out with them.
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 44.0),
                )),
                ..egui::RawInput::default()
            };
            let mut anchor = None;
            let mut output = ctx.run_pass(input, |ctx| {
                style::apply(ctx);
                ctx.root_ui(|ui| {
                    egui::Frame::NONE
                        .inner_margin(egui::Margin::symmetric(style::SPACE_2 as i8, 4))
                        .show(ui, |ui| title_bar(ui, shown, &mut anchor));
                });
            });
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        let mut texts = Vec::new();
        let mut boxes = Vec::new();
        for clipped in &shapes {
            match &clipped.shape {
                egui::Shape::Text(text) if !text.galley.text().is_empty() => texts.push((
                    text.galley.text().to_owned(),
                    text.galley.rect.translate(text.pos.to_vec2()),
                )),
                egui::Shape::Rect(rect) if rect.stroke.color == EMBER_FORGE.line_strong => {
                    boxes.push(rect.rect);
                }
                _ => {}
            }
        }
        (texts, boxes)
    }

    #[test]
    fn no_part_of_the_title_bar_overlaps_at_1280_whatever_its_words() {
        let on = quick(true);
        for (project, play_on) in [
            ("Hub Overview", Some("hub-overview_sample")),
            ("Hub Overview", Some("the campaign")),
            ("Hub Overview", None),
            (
                "A project with a very long display name indeed",
                Some("an_even_longer_map_name_than_any_the_game_ships_with_sample"),
            ),
        ] {
            let mut shown = state(&on, ProblemCounts::new(true, 12, 34));
            shown.project = project;
            shown.play_on = play_on;
            let (texts, boxes) = laid_out(1280.0, &shown);
            for (index, (word, rect)) in texts.iter().enumerate() {
                assert!(
                    rect.left() >= 0.0 && rect.right() <= 1280.0,
                    "{word:?} leaves the window: {rect:?}"
                );
                for (other, next) in texts.iter().skip(index + 1) {
                    assert!(
                        !rect.shrink(0.5).intersects(*next),
                        "{word:?} {rect:?} overlaps {other:?} {next:?} ({project}, {play_on:?})"
                    );
                }
                // An outlined box (the search field, a key hint) holds a text or stays clear.
                for boxed in &boxes {
                    assert!(
                        !boxed.shrink(0.5).intersects(*rect)
                            || boxed.expand(1.0).contains_rect(*rect),
                        "{word:?} {rect:?} crosses the box {boxed:?} ({project}, {play_on:?})"
                    );
                }
            }
            assert!(
                boxes.iter().any(|b| b.width() >= SEARCH_MIN - 0.5),
                "the search field keeps {SEARCH_MIN} points ({project}, {play_on:?}): {boxes:?}"
            );
            if play_on == Some("hub-overview_sample") {
                assert!(
                    texts
                        .iter()
                        .any(|(w, _)| w.ends_with("Play on hub-overview_sample")),
                    "this label fits whole: {texts:?}"
                );
            }
        }
        // A wide window gives the search field its full width again.
        let (_, boxes) = laid_out(1600.0, &state(&on, ProblemCounts::default()));
        assert!(boxes.iter().any(|b| (b.width() - SEARCH_WIDTH).abs() < 1.0));
    }

    #[test]
    fn the_chip_tells_a_new_project_from_unsaved_work() {
        let on = quick(true);
        let mut shown = state(&on, ProblemCounts::default());
        assert_eq!(save_state(&shown).1, "unsaved");
        shown.dirty = false;
        assert_eq!(save_state(&shown).1, "not saved yet");
        shown.file = Some(std::path::Path::new("demo.sfedit"));
        assert_eq!(save_state(&shown).1, "saved");
    }

    #[test]
    fn every_glyph_of_the_title_bar_is_drawn_by_a_font() {
        let ctx = egui::Context::default();
        let on = quick(true);
        // The first frame installs the fonts; the second lays out with them.
        let _ = frame(&ctx, |_| {});
        let mut anchor = None;
        let (output, _) = frame(&ctx, |ui| {
            title_bar(ui, &state(&on, ProblemCounts::default()), &mut anchor)
        });
        let mut checked = 0;
        for clipped in &output.shapes {
            if let egui::Shape::Text(text) = &clipped.shape {
                for glyph in text.galley.text().chars().filter(|c| !c.is_whitespace()) {
                    assert!(
                        style::glyph_drawn(&ctx, glyph)
                            || (!glyph.is_ascii() && ('\u{e000}'..='\u{f8ff}').contains(&glyph)),
                        "U+{:04X} in {:?} draws the missing-glyph box",
                        u32::from(glyph),
                        text.galley.text()
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 40, "only {checked} glyphs checked");
    }

    #[test]
    fn a_disabled_control_always_says_why() {
        let off = quick(false);
        assert!(!off.enabled);
        assert_eq!(off.why, "nothing to do");
        // The whole bar still draws with every control disabled (a fresh project, no map).
        let ctx = egui::Context::default();
        let mut anchor = None;
        let (output, _) = frame(&ctx, |ui| {
            title_bar(ui, &state(&off, ProblemCounts::default()), &mut anchor)
        });
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn the_problem_counts_describe_every_state() {
        let none = ProblemCounts::default();
        assert!(!none.checked);
        let counts = ProblemCounts::new(true, 1, 2);
        assert!(counts.checked);
        assert_eq!((counts.errors, counts.warnings), (1, 2));
        let ok = ProblemCounts::new(true, 0, 0);
        assert!(ok.checked && ok.errors == 0 && ok.warnings == 0);
    }

    #[test]
    fn the_title_bars_badges_read_errors_then_warnings() {
        let ctx = egui::Context::default();
        let on = quick(true);
        let counts = ProblemCounts::new(true, 1, 2);
        let mut anchor = None;
        let (output, _) = frame(&ctx, |ui| title_bar(ui, &state(&on, counts), &mut anchor));
        let theme = style::EMBER_FORGE;
        let mut error_left = None;
        let mut warn_left = None;
        for clipped in &output.shapes {
            if let egui::Shape::Rect(rect) = &clipped.shape {
                if rect.fill == theme.error_bg {
                    error_left = Some(rect.rect.left());
                }
                if rect.fill == theme.warn_bg {
                    warn_left = Some(rect.rect.left());
                }
            }
        }
        let (Some(error), Some(warn)) = (error_left, warn_left) else {
            panic!("both counts draw a badge");
        };
        assert!(
            error < warn,
            "the errors badge is left of the warnings one ({error} < {warn})"
        );
    }

    #[test]
    fn the_chip_menu_lists_the_project_actions() {
        let entries: Vec<&str> = BarAction::MENU
            .iter()
            .flatten()
            .map(|action| action.label())
            .collect();
        assert_eq!(
            entries,
            [
                "New project",
                "Open project…",
                "Open map…",
                "New map…",
                "Start page",
                "Save as…",
                "Export for the original SpellForce…",
                "Settings…",
                "Close the project",
                "Close the editor"
            ]
        );
        for action in BarAction::MENU.into_iter().flatten() {
            assert!(action.hint().is_empty() || !action.label().is_empty());
        }
    }

    #[test]
    fn the_rail_draws_every_item_and_picks_nothing_without_a_click() {
        let ctx = egui::Context::default();
        let (output, answer) = frame(&ctx, |ui| rail(ui, Some(Section::Maps), &[]));
        assert!(!output.shapes.is_empty());
        assert_eq!(answer, Some(None));
    }

    #[test]
    fn the_rail_counts_each_sections_errors_or_else_warnings() {
        use crate::ui::problems::{Problem, Problems, Severity, Source};
        let row = |severity, source| Problem::new(severity, source, "here", "what");
        let mut problems = Problems::default();
        problems.set(
            Source::Map,
            vec![
                row(Severity::Warning, Source::Map),
                row(Severity::Error, Source::Map),
            ],
        );
        problems.set(
            Source::Faction,
            vec![row(Severity::Warning, Source::Faction)],
        );
        problems.set(Source::Script, vec![row(Severity::Info, Source::Script)]);
        problems.set(Source::Effect, vec![row(Severity::Error, Source::Effect)]);
        problems.set(Source::Asset, vec![row(Severity::Warning, Source::Asset)]);
        let badges = RailBadge::of(&problems);
        assert_eq!(
            badges,
            [
                RailBadge {
                    section: Section::Maps,
                    count: 1,
                    error: true
                },
                RailBadge {
                    section: Section::Factions,
                    count: 1,
                    error: false
                },
                RailBadge {
                    section: Section::Effects,
                    count: 1,
                    error: true
                },
                RailBadge {
                    section: Section::Assets,
                    count: 1,
                    error: false
                },
            ]
        );
        let ctx = egui::Context::default();
        let (output, _) = frame(&ctx, |ui| rail(ui, None, &badges));
        assert!(output.shapes.iter().any(|clipped| matches!(
            &clipped.shape,
            egui::Shape::Rect(rect) if rect.fill == EMBER_FORGE.error_bg
        )));
    }

    #[test]
    fn the_rail_marks_the_section_on_show() {
        // Every rail item is a section of the shell; the active one is the tab's own item.
        for tab in crate::sections::TABS {
            let section = Section::of_tab(tab).expect("every tab has a rail item");
            assert_eq!(section.route().and_then(Route::tab_of), Some(tab));
        }
        assert_eq!(Section::of_tab(Tab::Data), Some(Section::GameData));
    }
}
