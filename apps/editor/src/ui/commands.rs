// SPDX-License-Identifier: GPL-3.0-or-later
//! The command registry: every action the editor offers, as one table (UX-05).
//!
//! Owner's design (2026-11-25, `target/editorux12/mockups/shell.html` and `REPORT.md` §5.1):
//! **one command registry** feeds the command palette (Ctrl+K), Go to anything (Ctrl+P), the
//! keyboard-shortcut overlay (F1) and the shortcut rebinding. A command is data — a stable id,
//! its word, its group, an icon and its default chord — and [`Do`] is what the shell runs when it
//! is picked. Nothing here draws: `ui::palette` and `ui::shortcuts` are the two windows over this
//! table, and [`crate::app::Editor::run_command`] is the one place that carries a command out.
//!
//! # Why a table
//!
//! The alternative the redesign removes is what the editor had before: an action reachable only
//! from one button, its key written by hand in the shell and its sentence written again in a
//! tooltip. With one table, a command cannot exist in the palette and be missing from the F1
//! overlay, and a rebound key is the same chord lookup the palette displays.
//!
//! Source: the owner's command-and-shortcut set (REPORT §5.1, "Shortcut set"), the rail's
//! sections (`crate::sections::Section`) and the dock's tabs (`crate::ui::dock::DockTab`).

use crate::sections::Section;
use crate::ui::dock::DockTab;
use crate::ui::icons::Icon;

/// The palette's and the overlay's grouping of the commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Project,
    Edit,
    View,
    Navigate,
    Help,
}

impl Group {
    /// Every group, in the order the palette and the overlay list them.
    pub const ALL: [Group; 5] = [
        Group::Project,
        Group::Edit,
        Group::View,
        Group::Navigate,
        Group::Help,
    ];

    /// The heading above the group's commands.
    pub fn title(self) -> &'static str {
        match self {
            Group::Project => "Project",
            Group::Edit => "Edit",
            Group::View => "View",
            Group::Navigate => "Go to",
            Group::Help => "Help",
        }
    }
}

/// What the shell does when a command runs. Every variant is carried out by
/// [`crate::app::Editor::run_command`] through the code the matching button uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    NewProject,
    OpenProject,
    OpenMap,
    /// The New map dialog (a blank map of a chosen size, ground, height and climate).
    NewMap,
    Save,
    SaveAs,
    Play,
    CheckMod,
    /// "Export for the original SpellForce" (`crate::original`).
    ExportOriginal,
    /// The sound and video window (`crate::media`, editav12).
    Quit,
    Undo,
    Redo,
    /// Find in the current section: focus its search field (EDAUD-29).
    Find,
    /// Delete the current section's selection (EDAUD-29).
    Delete,
    /// Rename the current section's selection: focus its name field (EDAUD-29).
    Rename,
    /// Duplicate the current section's selection (EDAUD-29).
    Duplicate,
    /// Show one dock tab.
    Dock(DockTab),
    /// Open a rail section (its tab, or its view once the tab's data is there).
    Section(Section),
    /// The faction editor's own commands (UX-11): the palette reaches them like a button.
    FactionNew,
    FactionDuplicate,
    FactionValidate,
    /// The command palette (Ctrl+K).
    Palette,
    /// Go to anything (Ctrl+P).
    GoTo,
    /// The keyboard-shortcut overlay (F1).
    Shortcuts,
}

/// Where a command's chord may fire. Global commands fire wherever the editor has the keyboard
/// (except Undo and Redo, which stay with a focused text field); section commands are answered by
/// the section on show and never fire while a text field has the keyboard (EDAUD-08, EDAUD-29).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Section,
}

/// One command of the registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    /// A stable id: script steps, the settings file and the overlay name the command by it.
    pub id: &'static str,
    /// The command's word in the palette, the overlay and the status line (sentence case).
    pub label: &'static str,
    pub group: Group,
    pub icon: Icon,
    /// The default chord, as [`crate::ui::shortcuts::Chord`] writes it; `None` for a command
    /// without a default key.
    pub chord: Option<&'static str>,
    /// Further default chords the command answers to (the registry's synonyms, such as
    /// Ctrl+Shift+Z for Redo). They belong to the default: a rebound command keeps only its new
    /// chord.
    pub also: &'static [&'static str],
    /// Extra search words the palette matches besides the label (never shown).
    pub keywords: &'static str,
    pub run: Do,
}

impl Command {
    /// Whether the command's chord is global or answered by the section on show.
    pub fn scope(&self) -> Scope {
        match self.run {
            Do::Find | Do::Delete | Do::Rename | Do::Duplicate => Scope::Section,
            _ => Scope::Global,
        }
    }

    /// The sentence the status line shows when the command runs or cannot act: its word and the
    /// key it answers to *now* (`chord`, which the bindings own; `None` when it has none).
    pub fn sentence(&self, chord: Option<&str>) -> String {
        match chord {
            Some(chord) => format!("{} ({chord})", self.label),
            None => self.label.to_string(),
        }
    }
}

/// The registry. The order is the palette's order within a group: the everyday commands first.
pub const COMMANDS: [Command; 36] = [
    Command {
        id: "project.new",
        label: "New project…",
        group: Group::Project,
        icon: Icon::Plus,
        chord: None,
        also: &[],
        keywords: "start create mod folder template",
        run: Do::NewProject,
    },
    Command {
        id: "project.open",
        label: "Open project…",
        group: Group::Project,
        icon: Icon::Folder,
        chord: Some("Ctrl+O"),
        also: &[],
        keywords: "load mod sfedit file",
        run: Do::OpenProject,
    },
    Command {
        id: "project.open-map",
        label: "Open map…",
        group: Group::Project,
        icon: Icon::Map,
        chord: None,
        also: &[],
        keywords: "load terrain map file campaign",
        run: Do::OpenMap,
    },
    Command {
        id: "map.new",
        label: "New map…",
        group: Group::Project,
        icon: Icon::Map,
        chord: None,
        also: &[],
        keywords: "create blank terrain ground climate size height empty",
        run: Do::NewMap,
    },
    Command {
        id: "project.save",
        label: "Save",
        group: Group::Project,
        icon: Icon::Save,
        chord: Some("Ctrl+S"),
        also: &[],
        keywords: "write project map mod",
        run: Do::Save,
    },
    Command {
        id: "project.save-as",
        label: "Save as…",
        group: Group::Project,
        icon: Icon::Folder,
        chord: None,
        also: &[],
        keywords: "write copy new name folder",
        run: Do::SaveAs,
    },
    Command {
        id: "project.play",
        label: "Play on the map",
        group: Group::Project,
        icon: Icon::Play,
        chord: Some("F5"),
        also: &[],
        keywords: "start game test run save",
        run: Do::Play,
    },
    Command {
        id: "project.check",
        label: "Check mod",
        group: Group::Project,
        icon: Icon::Check,
        chord: Some("F7"),
        also: &[],
        keywords: "validate problems errors export package",
        run: Do::CheckMod,
    },
    Command {
        id: "project.export-original",
        label: "Export for the original SpellForce…",
        group: Group::Project,
        icon: Icon::Folder,
        chord: None,
        also: &[],
        keywords: "retail 1.66 sfsf gamedata cff dds wav compatibility works original stub",
        run: Do::ExportOriginal,
    },
    Command {
        id: "project.quit",
        label: "Close the editor",
        group: Group::Project,
        icon: Icon::Close,
        chord: None,
        also: &[],
        keywords: "exit quit",
        run: Do::Quit,
    },
    Command {
        id: "edit.undo",
        label: "Undo",
        group: Group::Edit,
        icon: Icon::Undo,
        chord: Some("Ctrl+Z"),
        also: &[],
        keywords: "take back revert last edit",
        run: Do::Undo,
    },
    Command {
        id: "edit.redo",
        label: "Redo",
        group: Group::Edit,
        icon: Icon::Redo,
        chord: Some("Ctrl+Y"),
        also: &["Ctrl+Shift+Z"],
        keywords: "again repeat",
        run: Do::Redo,
    },
    Command {
        id: "edit.find",
        label: "Find in this section",
        group: Group::Edit,
        icon: Icon::Search,
        chord: Some("Ctrl+F"),
        also: &[],
        keywords: "search filter focus find",
        run: Do::Find,
    },
    Command {
        id: "edit.delete",
        label: "Delete",
        group: Group::Edit,
        icon: Icon::Trash,
        chord: Some("Delete"),
        also: &[],
        keywords: "remove delete selected",
        run: Do::Delete,
    },
    Command {
        id: "edit.rename",
        label: "Rename",
        group: Group::Edit,
        icon: Icon::Scripts,
        chord: Some("F2"),
        also: &[],
        keywords: "name rename edit selected",
        run: Do::Rename,
    },
    Command {
        id: "edit.duplicate",
        label: "Duplicate",
        group: Group::Edit,
        icon: Icon::Copy,
        chord: Some("Ctrl+D"),
        also: &[],
        keywords: "copy clone duplicate selected",
        run: Do::Duplicate,
    },
    Command {
        id: "faction.new",
        label: "New faction…",
        group: Group::Edit,
        icon: Icon::Faction,
        chord: None,
        also: &[],
        keywords: "create race copy blank kit wizard mod",
        run: Do::FactionNew,
    },
    Command {
        id: "faction.duplicate",
        label: "Duplicate faction…",
        group: Group::Edit,
        icon: Icon::Copy,
        chord: None,
        also: &[],
        keywords: "copy race clone kit wizard name",
        run: Do::FactionDuplicate,
    },
    Command {
        id: "faction.validate",
        label: "Validate the faction",
        group: Group::Edit,
        icon: Icon::Check,
        chord: None,
        also: &[],
        keywords: "check completeness checklist rules errors warnings",
        run: Do::FactionValidate,
    },
    Command {
        id: "view.problems",
        label: "Show Problems",
        group: Group::View,
        icon: Icon::Alert,
        chord: Some("Ctrl+Shift+P"),
        also: &[],
        keywords: "dock errors warnings check list fix go",
        run: Do::Dock(DockTab::Problems),
    },
    Command {
        id: "view.history",
        label: "Show History",
        group: Group::View,
        icon: Icon::Clock,
        chord: None,
        also: &[],
        keywords: "dock undo steps past",
        run: Do::Dock(DockTab::History),
    },
    Command {
        id: "view.output",
        label: "Show Output",
        group: Group::View,
        icon: Icon::Terminal,
        chord: None,
        also: &[],
        keywords: "dock log messages console",
        run: Do::Dock(DockTab::Output),
    },
    Command {
        id: "go.maps",
        label: "Go to Maps",
        group: Group::Navigate,
        icon: Icon::Map,
        chord: Some("Ctrl+1"),
        also: &[],
        keywords: "terrain height paint place world",
        run: Do::Section(Section::Maps),
    },
    Command {
        id: "go.campaign",
        label: "Go to Campaign",
        group: Group::Navigate,
        icon: Icon::Campaign,
        chord: Some("Ctrl+2"),
        also: &[],
        keywords: "quests dialogs chain flow world",
        run: Do::Section(Section::Campaign),
    },
    Command {
        id: "go.cutscenes",
        label: "Go to Cutscenes",
        group: Group::Navigate,
        icon: Icon::Cutscene,
        chord: Some("Ctrl+3"),
        also: &[],
        keywords: "cinematics timeline camera world",
        run: Do::Section(Section::Cutscenes),
    },
    Command {
        id: "go.game-data",
        label: "Go to Game data",
        group: Group::Navigate,
        icon: Icon::Database,
        chord: Some("Ctrl+4"),
        also: &[],
        keywords: "catalogue units buildings items objects tables data",
        run: Do::Section(Section::GameData),
    },
    Command {
        id: "go.factions",
        label: "Go to Factions",
        group: Group::Navigate,
        icon: Icon::Faction,
        chord: Some("Ctrl+5"),
        also: &[],
        keywords: "races relations buildings roster economy",
        run: Do::Section(Section::Factions),
    },
    Command {
        id: "go.spells",
        label: "Go to Spells",
        group: Group::Navigate,
        icon: Icon::Spell,
        chord: Some("Ctrl+6"),
        also: &[],
        keywords: "spell lines levels school effects",
        run: Do::Section(Section::Spells),
    },
    Command {
        id: "go.effects",
        label: "Go to Effects",
        group: Group::Navigate,
        icon: Icon::Sparkles,
        chord: Some("Ctrl+7"),
        also: &[],
        keywords: "particles emitters tracks preview",
        run: Do::Section(Section::Effects),
    },
    Command {
        id: "go.scripts",
        label: "Go to Scripts",
        group: Group::Navigate,
        icon: Icon::Scripts,
        chord: Some("Ctrl+8"),
        also: &[],
        keywords: "lua code blocks api check",
        run: Do::Section(Section::Scripts),
    },
    Command {
        id: "go.assets",
        label: "Go to Assets",
        group: Group::Navigate,
        icon: Icon::Image,
        chord: Some("Ctrl+9"),
        also: &[],
        keywords: "import textures models audio ui skins layouts",
        run: Do::Section(Section::Assets),
    },
    Command {
        id: "go.project",
        label: "Go to Project",
        group: Group::Navigate,
        icon: Icon::Project,
        chord: None,
        also: &[],
        keywords: "mod settings package export id version",
        run: Do::Section(Section::Project),
    },
    Command {
        id: "go.settings",
        label: "Go to Settings",
        group: Group::Navigate,
        icon: Icon::Settings,
        chord: Some("Ctrl+,"),
        also: &[],
        keywords: "preferences interface scale language autosave keys settings tab",
        run: Do::Section(Section::Settings),
    },
    Command {
        id: "help.shortcuts",
        label: "Keyboard shortcuts",
        group: Group::Help,
        icon: Icon::Info,
        chord: Some("F1"),
        also: &[],
        keywords: "keys bindings rebind overlay help",
        run: Do::Shortcuts,
    },
    Command {
        id: "find.commands",
        label: "Run a command…",
        group: Group::Help,
        icon: Icon::Search,
        chord: Some("Ctrl+K"),
        also: &[],
        keywords: "palette search everything",
        run: Do::Palette,
    },
    Command {
        id: "find.anything",
        label: "Go to anything…",
        group: Group::Help,
        icon: Icon::Search,
        chord: Some("Ctrl+P"),
        also: &[],
        keywords: "palette jump map table row script faction",
        run: Do::GoTo,
    },
];

/// The command a stable id names, if the registry has it.
pub fn by_id(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.id == id)
}

/// The commands of one group, in registry order.
pub fn of_group(group: Group) -> impl Iterator<Item = &'static Command> {
    COMMANDS
        .iter()
        .filter(move |command| command.group == group)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::shortcuts::Chord;

    #[test]
    fn the_faction_editor_commands_are_in_the_registry() {
        for (id, run) in [
            ("faction.new", Do::FactionNew),
            ("faction.duplicate", Do::FactionDuplicate),
            ("faction.validate", Do::FactionValidate),
        ] {
            let command = by_id(id).unwrap_or_else(|| panic!("{id} is registered"));
            assert_eq!(command.run, run);
            assert_eq!(command.group, Group::Edit, "{id}");
            assert!(
                command.chord.is_none(),
                "{id}: the palette and the editor's own button are enough"
            );
        }
    }

    #[test]
    fn the_ids_are_unique_and_every_command_is_findable() {
        let mut ids: Vec<&str> = COMMANDS.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), COMMANDS.len());
        for command in &COMMANDS {
            assert_eq!(by_id(command.id).map(|c| c.id), Some(command.id));
            assert!(!command.label.is_empty());
            assert!(
                !command.keywords.is_empty(),
                "{} has search words",
                command.id
            );
            assert!(Icon::ALL.contains(&command.icon), "{}", command.id);
        }
        assert_eq!(by_id("no.such.command"), None);
    }

    #[test]
    fn every_default_chord_parses_and_can_never_eat_typing() {
        for command in COMMANDS
            .iter()
            .filter_map(|c| c.chord.map(|chord| (c, chord)))
        {
            let chord = Chord::parse(command.1).unwrap_or_else(|e| panic!("{}: {e}", command.0.id));
            match command.0.scope() {
                Scope::Global => assert!(
                    chord.is_global(),
                    "{} uses {}, which a text field needs",
                    command.0.id,
                    command.1
                ),
                Scope::Section => assert!(
                    chord.keeps_typing(),
                    "{} uses {}, which a text field needs while typing",
                    command.0.id,
                    command.1
                ),
            }
        }
    }

    #[test]
    fn the_section_commands_are_registered_with_their_defaults() {
        for (id, chord, run) in [
            ("edit.find", "Ctrl+F", Do::Find),
            ("edit.delete", "Delete", Do::Delete),
            ("edit.rename", "F2", Do::Rename),
            ("edit.duplicate", "Ctrl+D", Do::Duplicate),
        ] {
            let command = by_id(id).unwrap_or_else(|| panic!("{id} is registered"));
            assert_eq!(command.chord, Some(chord), "{id}");
            assert_eq!(command.run, run, "{id}");
            assert_eq!(command.group, Group::Edit, "{id}");
            assert_eq!(command.scope(), Scope::Section, "{id}");
        }
        let check = by_id("project.check").expect("Check mod is registered");
        assert_eq!(check.chord, Some("F7"));
        assert_eq!(check.scope(), Scope::Global);
    }

    #[test]
    fn no_two_commands_share_a_default_chord() {
        let mut chords: Vec<String> = COMMANDS
            .iter()
            .flat_map(|c| c.chord.into_iter().chain(c.also.iter().copied()))
            .map(|chord| {
                Chord::parse(chord)
                    .map(|chord| chord.to_string())
                    .unwrap_or_else(|_| String::new())
            })
            .collect();
        let count = chords.len();
        chords.sort_unstable();
        chords.dedup();
        assert_eq!(chords.len(), count);
    }

    #[test]
    fn the_extra_chords_are_safe_and_bring_back_the_old_undo_synonyms() {
        for command in COMMANDS.iter().filter(|c| !c.also.is_empty()) {
            for text in command.also {
                let chord = Chord::parse(text).unwrap_or_else(|e| panic!("{}: {e}", command.id));
                assert!(chord.is_global(), "{} uses {text}", command.id);
            }
        }
        // Ctrl+Shift+Z was the editor's second redo key before the registry; it still is.
        let redo = by_id("edit.redo").expect("redo is registered");
        assert_eq!(redo.also, &["Ctrl+Shift+Z"]);
    }

    #[test]
    fn the_owners_shortcut_set_is_the_default() {
        for (id, chord) in [
            ("project.save", "Ctrl+S"),
            ("project.check", "F7"),
            ("edit.undo", "Ctrl+Z"),
            ("edit.redo", "Ctrl+Y"),
            ("project.play", "F5"),
            ("help.shortcuts", "F1"),
            ("find.commands", "Ctrl+K"),
            ("find.anything", "Ctrl+P"),
        ] {
            assert_eq!(by_id(id).and_then(|c| c.chord), Some(chord), "{id}");
        }
        // Ctrl+1..9 are the rail's first nine items, in the rail's order; Ctrl+, is Settings.
        let numbered: Vec<&str> = COMMANDS
            .iter()
            .filter(|c| c.chord.is_some_and(|chord| chord.starts_with("Ctrl+")))
            .filter(|c| c.id.starts_with("go."))
            .filter(|c| {
                c.chord.is_some_and(|chord| {
                    chord.strip_prefix("Ctrl+").is_some_and(|key| {
                        !key.is_empty() && key.chars().all(|c| c.is_ascii_digit())
                    })
                })
            })
            .map(|c| c.id)
            .collect();
        assert_eq!(
            numbered,
            [
                "go.maps",
                "go.campaign",
                "go.cutscenes",
                "go.game-data",
                "go.factions",
                "go.spells",
                "go.effects",
                "go.scripts",
                "go.assets"
            ]
        );
        assert_eq!(
            by_id("go.settings").and_then(|c| c.chord),
            Some("Ctrl+,"),
            "Ctrl+, opens the Settings tab"
        );
    }

    #[test]
    fn every_rail_section_has_a_command_that_opens_it() {
        for section in Section::ALL {
            let found = COMMANDS
                .iter()
                .find(|c| c.run == Do::Section(section))
                .unwrap_or_else(|| panic!("{} has no command", section.title()));
            assert!(
                found.label.contains(section.title()),
                "{} is named {}",
                section.title(),
                found.label
            );
        }
    }

    #[test]
    fn the_groups_cover_the_registry_and_keep_their_order() {
        let mut total = 0;
        for group in Group::ALL {
            let count = of_group(group).count();
            assert!(count > 0, "{} is empty", group.title());
            total += count;
        }
        assert_eq!(total, COMMANDS.len());
        // The palette's order is the registry's: everyday commands lead their group.
        assert_eq!(
            of_group(Group::Project).next().map(|c| c.id),
            Some("project.new")
        );
        assert_eq!(
            of_group(Group::Help).last().map(|c| c.id),
            Some("find.anything")
        );
    }

    #[test]
    fn a_sentence_names_the_command_and_its_key() {
        let save = by_id("project.save").expect("save is registered");
        assert_eq!(save.sentence(save.chord), "Save (Ctrl+S)");
        // The status line passes the key the bindings hold now, which a rebind can change.
        assert_eq!(save.sentence(Some("F6")), "Save (F6)");
        assert_eq!(save.sentence(None), "Save");
        let new = by_id("project.new").expect("new is registered");
        assert_eq!(new.sentence(new.chord), "New project…");
    }
}
