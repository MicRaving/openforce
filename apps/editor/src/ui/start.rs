// SPDX-License-Identifier: GPL-3.0-or-later
//! The start page and the New-project dialog (UX-03).
//!
//! The start page is what the editor shows when no project is open: the projects opened last,
//! the templates a project can start from, and the one game folder every section reads. A click
//! either opens a project ([`Action::OpenRecent`]), asks for the New-project dialog
//! ([`Action::NewProject`] or a template), or opens the Settings tab. Nothing here touches the
//! file system beyond an `is_file` test per recent row (to mark a project that moved); the shell
//! loads the project and writes the store.
//!
//! The New-project dialog asks for the two things a project needs - a name and the folder that is
//! the mod - in one step, and writes the project and its `sfmod.json` on Create
//! ([`NewProjectState::check`] builds the [`Project`]; the shell writes it). A template only picks
//! which editor opens afterwards (a faction, a map, a spell, a quest): it never invents content.

use std::path::{Path, PathBuf};

use crate::project::Project;
use crate::sections::{Focus, Route, Tab};
use crate::ui::icons::Icon;
use crate::ui::settings::{when_label, RecentProject};
use crate::ui::style::{self, EMBER_FORGE};
use crate::ui::widgets::{self, BadgeTone, ButtonKind};

/// What the start page offers as a project template. The template picks the editor that opens
/// with the new project; it adds no content of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Template {
    /// An empty mod, opened on the Map section.
    #[default]
    Blank,
    /// A new faction that copies a shipped race (the Factions view's wizard).
    Faction,
    /// Units, items and buildings re-balanced (Game data).
    Rebalance,
    /// A campaign map of one's own (Maps).
    CampaignMap,
    /// A spell with a new effect (Spells).
    Spell,
    /// A quest with a dialog (Campaign).
    Quest,
}

impl Template {
    /// Every template, in the order the dialog and the start page list them.
    pub const ALL: [Template; 6] = [
        Template::Blank,
        Template::Faction,
        Template::Rebalance,
        Template::CampaignMap,
        Template::Spell,
        Template::Quest,
    ];

    /// The template's heading.
    pub fn title(self) -> &'static str {
        match self {
            Template::Blank => "Blank mod",
            Template::Faction => "New faction (copy a race)",
            Template::Rebalance => "Re-balance units and items",
            Template::CampaignMap => "Custom campaign map",
            Template::Spell => "Spell with a new effect",
            Template::Quest => "Quest with dialog",
        }
    }

    /// What the template opens, in one line.
    pub fn hint(self) -> &'static str {
        match self {
            Template::Blank => "An empty project, opened on the Maps section",
            Template::Faction => "Opens Factions, where a shipped race is copied to fresh ids",
            Template::Rebalance => {
                "Opens Game data, the one catalogue of units, items and buildings"
            }
            Template::CampaignMap => {
                "Opens Maps, where a campaign map is edited or a new one placed"
            }
            Template::Spell => "Opens Spells, where a spell line gets its levels and its effect",
            Template::Quest => "Opens Campaign, where quests, dialogs and texts are written",
        }
    }

    /// The template's icon.
    pub fn icon(self) -> Icon {
        match self {
            Template::Blank => Icon::Project,
            Template::Faction => Icon::Faction,
            Template::Rebalance => Icon::Database,
            Template::CampaignMap => Icon::Map,
            Template::Spell => Icon::Spell,
            Template::Quest => Icon::Campaign,
        }
    }

    /// The section the new project opens on.
    pub fn route(self) -> Route {
        match self {
            Template::Blank | Template::CampaignMap => Route::tab(Tab::Map),
            Template::Faction => Route::tab(Tab::Factions),
            Template::Rebalance => Route::tab(Tab::Data),
            Template::Spell => Route::on(Tab::Data, Focus::Spells),
            Template::Quest => Route::tab(Tab::Campaign),
        }
    }

    /// A template from a script word or its title (`blank`, `faction`, `rebalance`, `map`,
    /// `spell`, `quest`, or the heading the dialog shows).
    pub fn from_name(name: &str) -> Option<Template> {
        match name.trim().to_ascii_lowercase().as_str() {
            "blank" | "empty" | "blank mod" => Some(Template::Blank),
            "faction" | "new faction (copy a race)" => Some(Template::Faction),
            "rebalance" | "units" | "re-balance units and items" => Some(Template::Rebalance),
            "map" | "campaign map" | "custom campaign map" => Some(Template::CampaignMap),
            "spell" | "spell with a new effect" => Some(Template::Spell),
            "quest" | "quest with dialog" => Some(Template::Quest),
            _ => None,
        }
    }
}

/// What the start page asked for this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    NewProject,
    /// New project with this template picked.
    NewProjectWith(Template),
    OpenProject,
    OpenMap,
    OpenRecent(PathBuf),
    /// "Open the Undead example": build the example mod from the install into a folder the
    /// editor asks for, and open it (GAMEDATA-UNDEAD item 3).
    OpenUndeadExample,
    /// The game folder's Change button: the Settings tab's game folder row.
    Settings,
}

/// What the start page draws against.
#[derive(Clone, Copy, Debug)]
pub struct PageView<'a> {
    pub recent: &'a [RecentProject],
    pub install: Option<&'a Path>,
    pub install_reads: bool,
    /// Whether a project is open behind the page (the chip menu's Start page).
    pub has_project: bool,
    pub now: u64,
}

/// Draw the start page into `ui`. Returns what was clicked; `undead_at` takes the "Open the
/// Undead example" button's centre the last frame drew (the `probe start.undead-button` a
/// scripted click at the button takes its position from).
pub fn page(
    ui: &mut egui::Ui,
    view: &PageView<'_>,
    undead_at: &mut Option<egui::Pos2>,
) -> Option<Action> {
    let mut action = None;
    egui::ScrollArea::vertical()
        .id_salt("start-page")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(style::SPACE_6);
            ui.horizontal(|ui| {
                ui.add_space(style::SPACE_6);
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new(if view.recent.is_empty() {
                            "Welcome to the OpenForce editor"
                        } else {
                            "Welcome back"
                        })
                        .size(22.0)
                        .strong(),
                    );
                    ui.label(
                        egui::RichText::new(
                            "Pick up where you left off, or start something new.",
                        )
                        .color(EMBER_FORGE.dim),
                    );
                });
            });
            ui.add_space(style::SPACE_4);
            ui.horizontal_top(|ui| {
                ui.add_space(style::SPACE_6);
                ui.vertical(|ui| {
                    ui.set_width(520.0);
                    card(ui, "Recent projects", |ui| {
                        if view.recent.is_empty() {
                            ui.label(
                                egui::RichText::new(
                                    "No project yet: create one below, or open one you saved earlier.",
                                )
                                .small()
                                .color(EMBER_FORGE.mute),
                            );
                        } else {
                            for entry in view.recent.iter().take(6) {
                                let missing = !entry.path.is_file();
                                let subtitle = format!(
                                    "{} · {}",
                                    when_label(entry.opened, view.now),
                                    entry.path.display()
                                );
                                let response = widgets::list_row(
                                    ui,
                                    ui.make_persistent_id(("recent", &entry.path)),
                                    widgets::ListRow {
                                        icon: Some(Icon::Project),
                                        thumbnail: None,
                                        title: &entry.name,
                                        subtitle: Some(&subtitle),
                                        selected: false,
                                        badge: missing.then_some(("missing", BadgeTone::Warn)),
                                        tooltip: Some(if missing {
                                            "The project file is not there any more"
                                        } else {
                                            "Open this project"
                                        }),
                                    },
                                );
                                if response.clicked() {
                                    action = Some(Action::OpenRecent(entry.path.clone()));
                                }
                            }
                        }
                        ui.add_space(style::SPACE_2);
                        ui.horizontal(|ui| {
                            if widgets::button(
                                ui,
                                ButtonKind::Primary,
                                Some(Icon::Plus),
                                "New project…",
                                true,
                                "Name a mod and choose the folder it lives in",
                            )
                            .clicked()
                            {
                                action = Some(Action::NewProject);
                            }
                            if widgets::button(
                                ui,
                                ButtonKind::Default,
                                Some(Icon::Project),
                                "Open project…",
                                true,
                                "Open a project you saved earlier (.sfedit)",
                            )
                            .clicked()
                            {
                                action = Some(Action::OpenProject);
                            }
                            if widgets::button(
                                ui,
                                ButtonKind::Ghost,
                                Some(Icon::Map),
                                "Open a map…",
                                true,
                                "Edit one of the game's maps without starting a project",
                            )
                            .clicked()
                            {
                                action = Some(Action::OpenMap);
                            }
                        });
                        ui.horizontal(|ui| {
                            let undead = widgets::button(
                                ui,
                                ButtonKind::Ghost,
                                Some(Icon::Faction),
                                "Open the Undead example…",
                                true,
                                "Build the Undead example mod (a complete undead faction) from \
                                 your install into a folder you choose, and open it",
                            );
                            if undead.clicked() {
                                action = Some(Action::OpenUndeadExample);
                            }
                            *undead_at = Some(undead.rect.center());
                        });
                    });
                    ui.add_space(style::SPACE_3);
                    if view.has_project
                        && widgets::button(
                            ui,
                            ButtonKind::Ghost,
                            Some(Icon::Settings),
                            "Settings…",
                            true,
                            "Game folder, interface scale, autosave and the recent list",
                        )
                        .clicked()
                    {
                        action = Some(Action::Settings);
                    }
                });
                ui.add_space(style::SPACE_4);
                ui.vertical(|ui| {
                    ui.set_width(420.0);
                    card(ui, "Start from a template", |ui| {
                        for template in Template::ALL {
                            let response = ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(format!(
                                            "{}   {}",
                                            template.icon().glyph(),
                                            template.title()
                                        ))
                                        .color(EMBER_FORGE.text),
                                    )
                                    .fill(EMBER_FORGE.transparent)
                                    .stroke(egui::Stroke::NONE)
                                    .min_size(egui::vec2(ui.available_width(), style::ROW)),
                                )
                                .on_hover_text(template.hint());
                            if response.clicked() {
                                action = Some(Action::NewProjectWith(template));
                            }
                        }
                    });
                    ui.add_space(style::SPACE_3);
                    card(ui, "Game folder", |ui| {
                        ui.horizontal(|ui| {
                            ui.label(Icon::Folder.rich(style::ICON, EMBER_FORGE.dim));
                            match view.install {
                                Some(path) => {
                                    ui.label(path.display().to_string());
                                    if view.install_reads {
                                        widgets::badge(ui, BadgeTone::Ok, "reads");
                                    } else {
                                        widgets::badge(ui, BadgeTone::Error, "no GameData.cff");
                                    }
                                }
                                None => {
                                    ui.label(
                                        egui::RichText::new("No game folder yet")
                                            .color(EMBER_FORGE.warn),
                                    );
                                }
                            }
                        });
                        if let Some(path) = view.install {
                            ui.label(
                                egui::RichText::new(crate::ui::settings::install_kind(path))
                                    .small()
                                    .color(EMBER_FORGE.mute),
                            );
                        }
                        ui.add_space(style::SPACE_1);
                        if widgets::button(
                            ui,
                            ButtonKind::Ghost,
                            Some(Icon::Settings),
                            "Change",
                            true,
                            "Choose the folder SpellForce is installed in",
                        )
                        .clicked()
                        {
                            action = Some(Action::Settings);
                        }
                    });
                });
            });
            ui.add_space(style::SPACE_6);
        });
    action
}

/// A card: the panel fill, its edge, a heading and the body.
fn card<R>(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(EMBER_FORGE.bg2)
        .stroke(egui::Stroke::new(1.0, EMBER_FORGE.line))
        .corner_radius(egui::CornerRadius::same(style::RADIUS_LARGE))
        .inner_margin(egui::Margin::same(style::SPACE_3 as i8))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(title).strong().size(style::HEADING));
            ui.add_space(style::SPACE_1);
            body(ui)
        })
        .inner
}

/// The New-project dialog's state: the two fields, the template and the last complaint.
#[derive(Clone, Debug)]
pub struct NewProjectState {
    pub name: String,
    pub folder: String,
    /// The mods folder the default location is under: while [`Self::follows_name`] holds (the
    /// folder was not typed or picked), a rename of the mod moves the proposed folder.
    pub base: Option<PathBuf>,
    /// Whether the folder field is the one this dialog proposed (a name change follows) rather
    /// than one the user typed or picked.
    pub follows_name: bool,
    pub template: Template,
    pub problem: Option<String>,
}

impl NewProjectState {
    /// A dialog with the name field empty and the folder prefilled.
    pub fn new(folder: PathBuf, template: Template) -> Self {
        Self {
            name: String::new(),
            folder: folder.display().to_string(),
            base: None,
            follows_name: false,
            template,
            problem: None,
        }
    }

    /// A dialog for a new mod of the install: the folder starts at the mods folder and follows
    /// the name (`<mods>\<mod id>`) until the user types or picks one.
    pub fn under_mods(mods: PathBuf, template: Template) -> Self {
        let mut state = Self::new(mods.clone(), template);
        state.base = Some(mods);
        state.follows_name = true;
        state
    }

    /// The name changed: a folder this dialog proposed becomes the name's own again
    /// (`<mods>\<mod id>`; the mods folder itself while the name is empty).
    pub fn follow_name(&mut self) {
        if !self.follows_name {
            return;
        }
        let Some(base) = self.base.as_ref() else {
            return;
        };
        let id = mod_id(&self.name);
        self.folder = if id.is_empty() {
            base.display().to_string()
        } else {
            base.join(&id).display().to_string()
        };
    }

    /// The project this dialog describes, or the sentence that says what is missing. Never writes
    /// anything: the shell writes the project on Create.
    pub fn check(&self) -> Result<NewProjectRequest, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Type a name for the mod.".to_string());
        }
        if name.len() > 200 {
            return Err("The name is longer than 200 bytes.".to_string());
        }
        if name.chars().any(char::is_control) {
            return Err("The name contains a control character.".to_string());
        }
        let id = mod_id(name);
        if id.is_empty() {
            return Err("The name must hold at least one letter or digit.".to_string());
        }
        let typed = self.folder.trim().trim_matches('"');
        if typed.is_empty() {
            return Err("Choose a folder for the mod.".to_string());
        }
        let folder = std::path::absolute(Path::new(typed)).unwrap_or_else(|_| PathBuf::from(typed));
        if folder.exists() && !folder.is_dir() {
            return Err(format!("{} is a file, not a folder.", folder.display()));
        }
        if folder.is_dir() {
            if folder.join(sf_mod::MANIFEST_NAME).exists() {
                return Err(format!(
                    "{} already holds a mod ({} is there).",
                    folder.display(),
                    sf_mod::MANIFEST_NAME
                ));
            }
            let has_project = std::fs::read_dir(&folder)
                .map(|entries| {
                    entries.flatten().any(|entry| {
                        entry
                            .path()
                            .extension()
                            .and_then(|extension| extension.to_str())
                            .is_some_and(|extension| {
                                extension.eq_ignore_ascii_case(crate::project::EXTENSION)
                            })
                    })
                })
                .unwrap_or(false);
            if has_project {
                return Err(format!(
                    "{} already holds an editor project (.{}); open it from the start page.",
                    folder.display(),
                    crate::project::EXTENSION
                ));
            }
            // The folder this dialog proposed from the name: a folder already there under that
            // name is another mod's (or a leftover), not a place to write a second one into.
            if self.follows_name {
                let occupied = std::fs::read_dir(&folder)
                    .map(|mut entries| entries.next().is_some())
                    .unwrap_or(false);
                if occupied {
                    return Err(format!(
                        "{} already exists; type another name or choose another folder.",
                        folder.display()
                    ));
                }
            }
        }
        let path = folder.join(format!("{id}.{}", crate::project::EXTENSION));
        if path.exists() {
            return Err(format!("{} already exists.", path.display()));
        }
        let mut project = Project::new();
        project.mod_id = id;
        project.display_name = name.to_string();
        project.validate().map_err(|e| e.to_string())?;
        Ok(NewProjectRequest {
            project,
            folder,
            template: self.template,
        })
    }
}

/// The mod id a name gives: lowercase letters and digits, runs of anything else as one `-`.
pub fn mod_id(name: &str) -> String {
    let mut id = String::with_capacity(name.len());
    let mut dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            if dash && !id.is_empty() {
                id.push('-');
            }
            dash = false;
            id.push(ch.to_ascii_lowercase());
        } else {
            dash = true;
        }
        if id.len() >= 64 {
            break;
        }
    }
    id.trim_matches('-').to_string()
}

/// A checked New-project dialog: what the shell writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewProjectRequest {
    pub project: Project,
    pub folder: PathBuf,
    pub template: Template,
}

impl NewProjectRequest {
    /// The project file inside its folder.
    pub fn path(&self) -> PathBuf {
        self.folder.join(format!(
            "{}.{}",
            self.project.mod_id,
            crate::project::EXTENSION
        ))
    }
}

/// What the dialog asked for this frame.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)] // one value per frame; the request owns the whole project
pub enum DialogAction {
    Create(Box<NewProjectRequest>),
    Cancel,
}

/// Draw the New-project dialog. The dialog closes when this returns something.
pub fn dialog(ctx: &egui::Context, state: &mut NewProjectState) -> Option<DialogAction> {
    let mut answer = None;
    let mut create = false;
    // A modal (EDAUD-51): the start page and the title bar behind it take no clicks while the
    // dialog is up.
    let modal = egui::Modal::new(egui::Id::unique("new-project")).show(ctx, |ui| {
        ui.set_width(560.0);
        ui.label(
            egui::RichText::new(
                "A project is one file (.sfedit) inside the folder that is your mod: every \
                     edit the editor writes goes into that folder.",
            )
            .small()
            .color(EMBER_FORGE.dim),
        );
        ui.add_space(style::SPACE_2);
        egui::Grid::new("new-project-form")
            .num_columns(2)
            .spacing([style::SPACE_3, style::SPACE_1])
            .show(ui, |ui| {
                ui.label("Name");
                let named = ui.add(
                    crate::ui::widgets::line_edit(&mut state.name)
                        .desired_width(360.0)
                        .hint_text("e.g. My first mod"),
                );
                if named.changed() {
                    // The proposed folder is the name's: a rename before Create moves it.
                    state.follow_name();
                }
                ui.end_row();
                ui.label("Folder");
                let folder = crate::ui::dialog::path_row(
                    ui,
                    &mut state.folder,
                    "the folder your mod lives in (created when missing)",
                    360.0,
                    crate::ui::dialog::Pick::Folder,
                );
                if folder.edited || folder.picked {
                    state.follows_name = false;
                }
                ui.end_row();
            });
        let id = mod_id(&state.name);
        ui.label(
            egui::RichText::new(if id.is_empty() {
                "The mod id comes from the name.".to_string()
            } else {
                format!("Mod id: {id}")
            })
            .small()
            .color(EMBER_FORGE.mute),
        );
        ui.add_space(style::SPACE_2);
        ui.label(egui::RichText::new("Start with").strong());
        for template in Template::ALL {
            let selected = state.template == template;
            let response = ui
                .add(
                    egui::Button::new(
                        egui::RichText::new(format!(
                            "{}   {}",
                            template.icon().glyph(),
                            template.title()
                        ))
                        .color(if selected {
                            EMBER_FORGE.accent
                        } else {
                            EMBER_FORGE.text
                        }),
                    )
                    .fill(if selected {
                        EMBER_FORGE.accent_bg
                    } else {
                        EMBER_FORGE.bg1
                    })
                    .stroke(egui::Stroke::new(
                        1.0,
                        if selected {
                            EMBER_FORGE.accent
                        } else {
                            EMBER_FORGE.line
                        },
                    ))
                    .min_size(egui::vec2(ui.available_width(), style::ROW)),
                )
                .on_hover_text(template.hint());
            if response.clicked() {
                state.template = template;
            }
        }
        if let Some(problem) = &state.problem {
            ui.add_space(style::SPACE_2);
            ui.colored_label(EMBER_FORGE.error, problem);
        }
        ui.add_space(style::SPACE_2);
        ui.horizontal(|ui| {
            if widgets::button(
                ui,
                ButtonKind::Primary,
                Some(Icon::Plus),
                "Create project",
                true,
                "Write the project and its sfmod.json into the folder, then open it",
            )
            .clicked()
            {
                create = true;
            }
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                None,
                "Cancel",
                true,
                "Close without making a project",
            )
            .clicked()
            {
                answer = Some(DialogAction::Cancel);
            }
        });
    });
    if modal.should_close() {
        return Some(DialogAction::Cancel);
    }
    if create {
        match state.check() {
            Ok(request) => {
                state.problem = None;
                answer = Some(DialogAction::Create(Box::new(request)));
            }
            Err(problem) => state.problem = Some(problem),
        }
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openforce-new-project-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_mod_id_distance_name_rule() {
        assert_eq!(mod_id("My first mod"), "my-first-mod");
        assert_eq!(mod_id("  Two__Words!! "), "two-words");
        assert_eq!(mod_id("---"), "");
        assert_eq!(mod_id("Ä"), "");
    }

    #[test]
    fn every_template_names_an_editor_and_a_word() {
        let mut words = Vec::new();
        for template in Template::ALL {
            assert!(!template.title().is_empty());
            assert!(!template.hint().is_empty());
            words.push(template.title());
            assert_eq!(Template::from_name(template.title()), Some(template));
        }
        assert_eq!(Template::from_name("map"), Some(Template::CampaignMap));
        assert_eq!(Template::from_name("nonsense"), None);
        assert_eq!(Template::default(), Template::Blank);
    }

    #[test]
    fn a_new_project_needs_a_name_and_a_free_folder() {
        let dir = scratch("check");
        let mut state = NewProjectState::new(dir.clone(), Template::Blank);
        assert!(state.check().is_err_and(|e| e.contains("name")));
        state.name = "My first mod".to_string();
        let request = state.check().expect("a fresh folder is fine");
        assert_eq!(request.project.mod_id, "my-first-mod");
        assert_eq!(request.path(), dir.join("my-first-mod.sfedit"));

        // A folder holding a mod is refused, and so is one holding a project file.
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join(sf_mod::MANIFEST_NAME), b"{}").expect("manifest");
        assert!(state
            .check()
            .is_err_and(|e| e.contains("already holds a mod")));
        std::fs::remove_file(dir.join(sf_mod::MANIFEST_NAME)).expect("remove");
        std::fs::write(dir.join("other.sfedit"), b"{}").expect("other");
        assert!(state.check().is_err_and(|e| e.contains("editor project")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_start_page_and_the_dialog_draw() {
        let ctx = egui::Context::default();
        let recent = vec![RecentProject {
            path: PathBuf::from("C:\\mods\\demo.sfedit"),
            name: "Demo".to_string(),
            opened: 100,
        }];
        let view = PageView {
            recent: &recent,
            install: None,
            install_reads: false,
            has_project: false,
            now: 200,
        };
        let mut state = NewProjectState::new(PathBuf::from("C:\\mods\\new"), Template::Quest);
        let mut page_action = Some(Action::NewProject);
        let mut dialog_action = Some(DialogAction::Cancel);
        let mut undead_at = None;
        for _ in 0..2 {
            let mut output = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 900.0),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    style::apply(ctx);
                    ctx.root_ui(|ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            page_action = page(ui, &view, &mut undead_at);
                        });
                    });
                    dialog_action = dialog(ctx, &mut state);
                },
            );
            output.textures_delta.clear();
            assert!(!output.shapes.is_empty());
        }
        assert_eq!(page_action, None);
        assert!(dialog_action.is_none());
        assert!(
            undead_at.is_some(),
            "the start page drew its Undead example button"
        );
    }

    /// A new mod's folder is the mods folder plus the mod's id: it follows a rename until the
    /// user types a folder, and a folder already there is refused as a clash.
    #[test]
    fn a_new_mods_folder_follows_the_name_under_the_mods_folder() {
        let mods = scratch("mods");
        std::fs::create_dir_all(&mods).expect("mods");
        let mut state = NewProjectState::under_mods(mods.clone(), Template::Blank);
        assert_eq!(state.folder, mods.display().to_string());
        state.name = "My first mod".to_string();
        state.follow_name();
        assert_eq!(
            state.folder,
            mods.join("my-first-mod").display().to_string()
        );
        // Once the folder is typed (or picked), a rename leaves it alone.
        state.folder = mods.join("elsewhere").display().to_string();
        state.follows_name = false;
        state.name = "Renamed".to_string();
        state.follow_name();
        assert_eq!(state.folder, mods.join("elsewhere").display().to_string());
        // A folder the name points at, already holding something: a clash, refused.
        std::fs::create_dir_all(mods.join("taken")).expect("taken");
        std::fs::write(mods.join("taken/notes.txt"), b"x").expect("notes");
        state.follows_name = true;
        state.name = "Taken".to_string();
        state.follow_name();
        assert!(state
            .check()
            .is_err_and(|why| why.contains("already exists")));
        let _ = std::fs::remove_dir_all(&mods);
    }
}
