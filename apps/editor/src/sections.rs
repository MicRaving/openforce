// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's sections: what the left rail offers and what the centre shows.
//!
//! The owner's design (2026-11-25, `target/editorux12/mockups/shell.html`) puts one **icon rail**
//! beside the workspace, grouped **World** (Maps, Campaign, Cutscenes), **Game data** (Game data,
//! Factions, Spells), **Content** (Effects, Scripts, Assets) and **Project** (Project), with
//! Settings at the bottom. The old tabs run unchanged inside the shell: a rail item opens the tab
//! that carries its content today (Spells is the Game data tab's spell editor, Assets is the
//! import window), and a later editor lane replaces one tab at a time.
//!
//! The names the old navigation, `--section NAME` and the `section:` script step used still
//! resolve ([`locate`]): they point at the tab (or the view, the window, or the action) that
//! carries them now, so a scenario written before the redesign keeps working.

use crate::ui::icons::Icon;

/// One editor tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tab {
    /// The map: the 3-D view in the centre, the minimap and the selection on the left, the
    /// palettes on the right (`docs/EDITOR-PLAN.md` §4.1).
    Map,
    /// The Game data tab: one catalogue over the game's tables (units, heroes, buildings, items,
    /// objects, spells), with the raw tables as its second mode.
    Data,
    /// The faction editor (UX-11): one race and its whole RTS kit, with the completeness
    /// checklist. Its own rail item.
    Factions,
    /// The spell editor (UX-16): the spell lines by school, one row per level, the effect cues
    /// with their preview and the link into Effects. Its own rail item.
    Spells,
    /// The particle editor (§4.4 of the design; `docs/EDITOR-PLAN.md` §4.3 effects).
    Particles,
    /// The campaign chain, quests, dialogs and the save-game quest book (§4.7).
    Campaign,
    /// The cutscene timeline (§4.8).
    Cinematics,
    /// The Lua script editor, code and block view (§4.9).
    Scripts,
    /// The Assets hub (UX-20): the tiles and the inspector over the project's and the game's
    /// pictures, sounds, models and videos; the import page; the interface skins and layouts.
    Assets,
    /// The project's mod settings and the package (§4.11, M-E8 options).
    ModSettings,
    /// The editor's own settings (UX-03): game and mod folder, interface scale, language,
    /// keyboard shortcuts, autosave and its snapshots, startup and the recent projects.
    Settings,
}

/// The tabs, in the order the old ribbon drew them (the rail's order is [`Section`]'s).
///
/// The shell hosts these seven editors; a rail item routes to one of them. Kept as the stable
/// table (the rail's items and the spec name the same set), so a later lane that replaces an
/// editor keeps the count and the ids.
#[allow(dead_code)] // The rail draws `Section`, not this table; the tests and the spec read it.
pub const TABS: [Tab; 7] = [
    Tab::Map,
    Tab::Data,
    Tab::Particles,
    Tab::Campaign,
    Tab::Cinematics,
    Tab::Scripts,
    Tab::ModSettings,
];

/// A part of a tab's content a rail item or an old name asks for.
///
/// The Game data tab shows its catalogue today; a rail item that names its spell editor opens
/// the tab on that chip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Focus {
    /// Whatever the tab showed last (its own default on first entry).
    #[default]
    None,
    /// The rich spell editor the Game data tab's Spells chip still hosts as an old alias (UX-16
    /// gave it its own rail view; the start page's spell template still names it).
    Spells,
    /// One page of the Assets hub (the Import page from the old `Import` name, the skin and
    /// layout tools from the old `UI` name).
    Assets(crate::assets::Page),
}

/// Where a name or a rail item points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// A tab, opened on one part of its content.
    Tab(Tab, Focus),
    /// The Assets hub's Import page, named by the old `Import` navigation word (the shell used
    /// to open a window here; since UX-20 it shows the hub on that page).
    ImportWindow,
    /// Play is an action, not a section: save the map and start the game on it.
    Play,
}

impl Route {
    /// A tab, showing whatever it showed last.
    pub const fn tab(tab: Tab) -> Route {
        Route::Tab(tab, Focus::None)
    }

    /// A tab, opened on one view.
    pub const fn on(tab: Tab, focus: Focus) -> Route {
        Route::Tab(tab, focus)
    }

    /// The tab the route shows, if it shows one.
    #[allow(dead_code)] // Read by the rail's tests and the lane report, not the frame itself.
    pub fn tab_of(self) -> Option<Tab> {
        match self {
            Route::Tab(tab, _) => Some(tab),
            Route::ImportWindow | Route::Play => None,
        }
    }
}

/// One group caption of the rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    World,
    GameData,
    Content,
    Project,
    /// The bottom of the rail, apart from the groups above.
    Bottom,
}

impl Group {
    /// The caption the rail draws above the group's items.
    pub fn title(self) -> &'static str {
        match self {
            Group::World => "World",
            Group::GameData => "Game data",
            Group::Content => "Content",
            Group::Project => "Project",
            Group::Bottom => "",
        }
    }
}

/// One item of the left rail, in the owner's (2026-11-25) naming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Maps,
    Campaign,
    Cutscenes,
    GameData,
    Factions,
    Spells,
    Effects,
    Scripts,
    Assets,
    Project,
    Settings,
}

impl Section {
    /// Every rail item, top to bottom.
    pub const ALL: [Section; 11] = [
        Section::Maps,
        Section::Campaign,
        Section::Cutscenes,
        Section::GameData,
        Section::Factions,
        Section::Spells,
        Section::Effects,
        Section::Scripts,
        Section::Assets,
        Section::Project,
        Section::Settings,
    ];

    /// The item's word under its icon.
    pub fn title(self) -> &'static str {
        match self {
            Section::Maps => "Maps",
            Section::Campaign => "Campaign",
            Section::Cutscenes => "Cutscenes",
            Section::GameData => "Game data",
            Section::Factions => "Factions",
            Section::Spells => "Spells",
            Section::Effects => "Effects",
            Section::Scripts => "Scripts",
            Section::Assets => "Assets",
            Section::Project => "Project",
            Section::Settings => "Settings",
        }
    }

    /// A stable id for script steps, logs and the rail's widget ids.
    #[allow(dead_code)] // Script steps and logs name a section by this id; the frame draws titles.
    pub fn id(self) -> &'static str {
        match self {
            Section::Maps => "maps",
            Section::Campaign => "campaign",
            Section::Cutscenes => "cutscenes",
            Section::GameData => "game-data",
            Section::Factions => "factions",
            Section::Spells => "spells",
            Section::Effects => "effects",
            Section::Scripts => "scripts",
            Section::Assets => "assets",
            Section::Project => "project",
            Section::Settings => "settings",
        }
    }

    /// The item's icon.
    pub fn icon(self) -> Icon {
        match self {
            Section::Maps => Icon::Map,
            Section::Campaign => Icon::Campaign,
            Section::Cutscenes => Icon::Cutscene,
            Section::GameData => Icon::Database,
            Section::Factions => Icon::Faction,
            Section::Spells => Icon::Spell,
            Section::Effects => Icon::Sparkles,
            Section::Scripts => Icon::Scripts,
            Section::Assets => Icon::Image,
            Section::Project => Icon::Project,
            Section::Settings => Icon::Settings,
        }
    }

    /// The rail group the item belongs to.
    pub fn group(self) -> Group {
        match self {
            Section::Maps | Section::Campaign | Section::Cutscenes => Group::World,
            Section::GameData | Section::Factions | Section::Spells => Group::GameData,
            Section::Effects | Section::Scripts | Section::Assets => Group::Content,
            Section::Project => Group::Project,
            Section::Settings => Group::Bottom,
        }
    }

    /// What the item opens today.
    pub fn route(self) -> Option<Route> {
        match self {
            Section::Maps => Some(Route::tab(Tab::Map)),
            Section::Campaign => Some(Route::tab(Tab::Campaign)),
            Section::Cutscenes => Some(Route::tab(Tab::Cinematics)),
            // Spells has its own editor (UX-16); the Game data tab's Spells chip stays as an old
            // alias. Factions has its own editor too (UX-11).
            Section::GameData => Some(Route::tab(Tab::Data)),
            Section::Factions => Some(Route::tab(Tab::Factions)),
            Section::Spells => Some(Route::tab(Tab::Spells)),
            Section::Effects => Some(Route::tab(Tab::Particles)),
            Section::Scripts => Some(Route::tab(Tab::Scripts)),
            // The Assets hub: browse, import, interface skins and interface layouts (UX-20).
            Section::Assets => Some(Route::tab(Tab::Assets)),
            Section::Project => Some(Route::tab(Tab::ModSettings)),
            // The Settings tab: game folder, interface scale, autosave, recent projects (UX-03).
            Section::Settings => Some(Route::tab(Tab::Settings)),
        }
    }

    /// Whether the item does something today; a disabled one says why in its hover text.
    pub fn enabled(self) -> bool {
        self.route().is_some()
    }

    /// The item's hover text: what it opens, or why it cannot open anything yet.
    pub fn summary(self) -> &'static str {
        match self {
            Section::Maps => {
                "The map: heights and ground painting, water, placed buildings, units \
                             and objects, lint and play-in-game."
            }
            Section::Campaign => {
                "The campaign chain, its quests, dialogs and start screens, and a \
                                  save game's quest book."
            }
            Section::Cutscenes => {
                "A map's cutscenes as timelines: camera, figure movement, \
                                   animation, speech and scripted events."
            }
            Section::GameData => {
                "One catalogue over the game's tables: units, heroes, \
                                  buildings, items, objects and spells, with one search, filters, \
                                  used-by, my changes and the raw tables as a mode."
            }
            Section::Factions => {
                "One race and its whole kit: overview, roster, buildings and tech, \
                                  economy, relations, start and the completeness checklist."
            }
            Section::Spells => {
                "Spell lines by school: one row per level, the effect cues with a live preview \
                 and the link into the Effects editor."
            }
            Section::Effects => {
                "The particle editor: an effect's object tree, its tracks and a \
                                 live 3-D preview."
            }
            Section::Scripts => {
                "The mod's Lua scripts first, the game's below, a game script made yours by \
                 typing in it, with syntax findings in the Problems dock."
            }
            Section::Assets => {
                "Browse this project's and the game's pictures, sounds, models and videos \
                 with their licences, import new ones by dropping them here, and the game's \
                 interface skins and layouts."
            }
            Section::Project => {
                "The project: its id, name, version, dependencies, content and the \
                                 package it exports."
            }
            Section::Settings => {
                "The editor's settings: the game folder, interface scale, language, autosave \
                 and its snapshots, the start page and recent projects."
            }
        }
    }

    /// The rail item that shows the given tab, if any (the first one that opens it plainly).
    pub fn of_tab(tab: Tab) -> Option<Section> {
        Section::ALL
            .into_iter()
            .find(|section| section.route() == Some(Route::tab(tab)))
    }
}

impl Tab {
    /// Every tab, in the rail's order (the sessions' words and the tests read it).
    pub const ALL: [Tab; 11] = [
        Tab::Map,
        Tab::Data,
        Tab::Factions,
        Tab::Spells,
        Tab::Particles,
        Tab::Campaign,
        Tab::Cinematics,
        Tab::Scripts,
        Tab::Assets,
        Tab::ModSettings,
        Tab::Settings,
    ];

    /// The tab a saved session's word names (`data`, `game data`, `mod-settings`, …).
    pub fn from_id(id: &str) -> Option<Tab> {
        let id = id.trim().to_ascii_lowercase();
        Tab::ALL
            .into_iter()
            .find(|tab| tab.id() == id || tab.id().replace('-', " ") == id)
    }

    /// The label in the workspace and the rail.
    pub fn title(self) -> &'static str {
        match self {
            Tab::Map => "Maps",
            Tab::Data => "Game data",
            Tab::Factions => "Factions",
            Tab::Spells => "Spells",
            Tab::Particles => "Effects",
            Tab::Campaign => "Campaign",
            Tab::Cinematics => "Cutscenes",
            Tab::Scripts => "Scripts",
            Tab::Assets => "Assets",
            Tab::ModSettings => "Project",
            Tab::Settings => "Settings",
        }
    }

    /// A stable id for script steps, logs and widget ids (`tab:map`).
    pub fn id(self) -> &'static str {
        match self {
            Tab::Map => "map",
            Tab::Data => "data",
            Tab::Factions => "factions",
            Tab::Spells => "spells",
            Tab::Particles => "particles",
            Tab::Campaign => "campaign",
            Tab::Cinematics => "cinematics",
            Tab::Scripts => "scripts",
            Tab::Assets => "assets",
            Tab::ModSettings => "mod-settings",
            Tab::Settings => "settings",
        }
    }

    /// What the tab holds, in one line: the rail item's and the old tab's hover text.
    pub fn summary(self) -> &'static str {
        match self {
            Tab::Map => {
                "The map: heights and ground painting, water, the passability overlay, climate, \
                 lint and play-in-game, with the entities placed on it."
            }
            Tab::Data => {
                "One catalogue over the game's tables: units, heroes, buildings, items, objects \
                 and spells, with one search, kind chips and filters, multi-select bulk edit, \
                 used-by, my changes, compare and the raw tables as a mode."
            }
            Tab::Factions => {
                "One race and its whole RTS kit: overview, roster, buildings and tech, economy, \
                 relations, the map-start template and the completeness checklist."
            }
            Tab::Spells => {
                "The spell editor: spell lines by school, one row per level with every stat, the \
                 handler parameters, the effect cues with a live preview and the link into Effects."
            }
            Tab::Particles => {
                "The particle editor: an effect's object tree, its tracks and a live 3-D preview."
            }
            Tab::Campaign => {
                "The campaign chain (map sequence, unlocks, rewards, carryover), dialog trees, \
                 quests, start screens and the save-game quest book."
            }
            Tab::Cinematics => {
                "A timeline per cutscene: camera splines, figure movement, animation clips, \
                 dialog with audio, subtitles, scripted events."
            }
            Tab::Scripts => {
                "The mod's script tree over the game's: the mod's scripts first, a game script \
                 made yours by typing in it, the code and block views, and syntax findings in the \
                 one Problems dock."
            }
            Tab::Assets => {
                "The project's and the game's pictures, sounds, models and videos as tiles, the \
                 import page with drag and drop and the licence step, and the interface skins \
                 and layouts tools."
            }
            Tab::ModSettings => {
                "The project's mod id, display name, version, dependencies, content files and \
                 the package it exports."
            }
            Tab::Settings => {
                "The editor's own settings: the game and mod folder, interface scale, language, \
                 keyboard shortcuts, autosave and its snapshots, startup and recent projects, \
                 with a page each and one search."
            }
        }
    }

    /// Whether the tab's editor is in the tree. Every tab is built now: the Particles tab is
    /// e-particles' editor, and the plan's UI editor (§4.10) lives in Mod settings as its options.
    #[allow(dead_code)] // The rail decides what the shell shows; every tab answers true.
    pub fn implemented(self) -> bool {
        true
    }
}

/// The section a name points at today, case-insensitively.
///
/// The names are the old navigation's (`Terrain`, `Units`, …, `Import`, `Play`), the rail's own
/// (`Maps`, `Cutscenes`, `Game data`, `Project`) and the tabs' ids (`map`, `mod-settings`). A name
/// nothing answers to is `None`.
pub fn locate(name: &str) -> Option<Route> {
    let name = name.trim().replace(['_', '-'], " ").to_ascii_lowercase();
    let route = match name.as_str() {
        "map" | "maps" | "terrain" => Route::tab(Tab::Map),
        "data" | "game data" | "gamedata" | "units" | "unit" | "equipment" | "buildings"
        | "building" | "items" | "objects" | "catalogue" | "catalog" => Route::tab(Tab::Data),
        "factions" | "faction" => Route::tab(Tab::Factions),
        // UX-16: `spells`/`spell` open the Spells editor's own rail view. The Game data tab's
        // Spells chip stays as an in-tab alias; the start page's spell template still names it.
        "spells" | "spell" => Route::tab(Tab::Spells),
        "particles" | "particle" | "effects" | "effect" => Route::tab(Tab::Particles),
        "campaign" | "quests" | "quest editor" | "maps and dialogs" | "map progression" => {
            Route::tab(Tab::Campaign)
        }
        "cinematics" | "cinematic" | "cutscenes" | "cutscene" => Route::tab(Tab::Cinematics),
        "scripts" | "script" => Route::tab(Tab::Scripts),
        // The Assets hub (UX-20): the section's own word is its Browse page; the old `Import`
        // name is its import page, and the old `UI` name (skins and layouts under Project) now
        // reaches the two UI tools where they live.
        "assets" | "asset" => Route::tab(Tab::Assets),
        "import" | "imports" => Route::ImportWindow,
        "ui" | "ui skins" | "interface skins" | "skins" => {
            Route::on(Tab::Assets, Focus::Assets(crate::assets::Page::Skins))
        }
        "ui layouts" | "interface layouts" | "layouts" => {
            Route::on(Tab::Assets, Focus::Assets(crate::assets::Page::Layouts))
        }
        "packs" | "pack" | "ofpak" => {
            Route::on(Tab::Assets, Focus::Assets(crate::assets::Page::Packs))
        }
        "project" | "mod settings" | "modsettings" => Route::tab(Tab::ModSettings),
        // The Settings tab (UX-03). `--section settings` used to mean Mod settings, which the
        // Project item and the `mod settings` name still reach.
        "settings" | "editor settings" => Route::tab(Tab::Settings),
        "play" => Route::Play,
        _ => return None,
    };
    Some(route)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seven_tabs_carry_the_owners_names() {
        let titles: Vec<&str> = TABS.iter().map(|t| t.title()).collect();
        assert_eq!(
            titles,
            [
                "Maps",
                "Game data",
                "Effects",
                "Campaign",
                "Cutscenes",
                "Scripts",
                "Project"
            ]
        );
    }

    #[test]
    fn the_old_navigation_names_still_reach_their_content() {
        // Every name a scenario or the old navigation used must still land somewhere.
        for (name, route) in [
            ("Terrain", Route::tab(Tab::Map)),
            ("Units", Route::tab(Tab::Data)),
            // UX-16: the old spell name opens the spell editor's own rail view.
            ("Spells", Route::tab(Tab::Spells)),
            ("Equipment", Route::tab(Tab::Data)),
            ("Buildings", Route::tab(Tab::Data)),
            ("Factions", Route::tab(Tab::Factions)),
            ("Campaign", Route::tab(Tab::Campaign)),
            // The old Campaign tab's three page names stay script aliases (UX-18): they open the
            // one campaign editor on the view that carries their content.
            ("Quest editor", Route::tab(Tab::Campaign)),
            ("Map progression", Route::tab(Tab::Campaign)),
            ("Maps and dialogs", Route::tab(Tab::Campaign)),
            ("Cinematics", Route::tab(Tab::Cinematics)),
            ("Scripts", Route::tab(Tab::Scripts)),
            ("Mod settings", Route::tab(Tab::ModSettings)),
            // The UI skins and layouts panels moved into the Assets hub (UX-20): their old name
            // still reaches them, on the page that holds them.
            (
                "UI",
                Route::on(Tab::Assets, Focus::Assets(crate::assets::Page::Skins)),
            ),
            ("Import", Route::ImportWindow),
            ("Assets", Route::tab(Tab::Assets)),
            ("Play", Route::Play),
        ] {
            assert_eq!(locate(name), Some(route), "{name}");
        }
        assert_eq!(locate("data"), Some(Route::tab(Tab::Data)));
        assert_eq!(locate("mod-settings"), Some(Route::tab(Tab::ModSettings)));
        assert_eq!(locate("settings"), Some(Route::tab(Tab::Settings)));
        assert_eq!(locate("nonsense"), None);
    }

    #[test]
    fn the_rail_names_reach_the_same_content() {
        // The rail's own words are script names too: a capture names one directly.
        for section in Section::ALL.into_iter().filter(|s| s.enabled()) {
            assert_eq!(
                locate(section.title()),
                section.route(),
                "{}",
                section.title()
            );
        }
        assert_eq!(locate("Maps"), Some(Route::tab(Tab::Map)));
        assert_eq!(locate("Game data"), Some(Route::tab(Tab::Data)));
        assert_eq!(locate("Cutscenes"), Some(Route::tab(Tab::Cinematics)));
        assert_eq!(locate("Assets"), Some(Route::tab(Tab::Assets)));
        assert_eq!(locate("Factions"), Some(Route::tab(Tab::Factions)));
        assert_eq!(locate("Settings"), Some(Route::tab(Tab::Settings)));
    }

    #[test]
    fn the_rail_has_the_mockups_items_in_their_groups() {
        let items: Vec<(&str, Group)> = Section::ALL
            .iter()
            .filter(|section| section.group() != Group::Bottom)
            .map(|section| (section.title(), section.group()))
            .collect();
        assert_eq!(
            items,
            [
                ("Maps", Group::World),
                ("Campaign", Group::World),
                ("Cutscenes", Group::World),
                ("Game data", Group::GameData),
                ("Factions", Group::GameData),
                ("Spells", Group::GameData),
                ("Effects", Group::Content),
                ("Scripts", Group::Content),
                ("Assets", Group::Content),
                ("Project", Group::Project),
            ]
        );
        assert_eq!(Section::Settings.group(), Group::Bottom);
    }

    #[test]
    fn every_item_has_an_icon_word_and_answer() {
        for section in Section::ALL {
            assert!(!section.title().is_empty());
            assert!(!section.summary().is_empty());
            assert!(Icon::ALL.contains(&section.icon()), "{}", section.title());
            assert_eq!(section.enabled(), section.route().is_some());
        }
        // Every rail item opens something now; Settings opens its own tab (UX-03).
        assert!(Section::ALL.iter().all(|section| section.enabled()));
        assert_eq!(Section::Settings.route(), Some(Route::tab(Tab::Settings)));
        assert!(Section::Settings.summary().contains("autosave"));
    }

    #[test]
    fn every_tab_is_named_and_explained() {
        for tab in TABS {
            assert!(!tab.title().is_empty());
            assert!(!tab.id().is_empty());
            assert!(!tab.summary().is_empty());
            assert_eq!(locate(tab.id()), Some(Route::tab(tab)));
            assert_eq!(locate(tab.title()), Some(Route::tab(tab)));
            // Every tab is reachable from the rail.
            assert!(Section::of_tab(tab).is_some(), "{}", tab.title());
        }
        assert_eq!(Section::of_tab(Tab::Map), Some(Section::Maps));
        assert_eq!(Section::of_tab(Tab::Data), Some(Section::GameData));
        assert_eq!(Section::of_tab(Tab::Particles), Some(Section::Effects));
        assert_eq!(Section::of_tab(Tab::Cinematics), Some(Section::Cutscenes));
        assert_eq!(Section::of_tab(Tab::ModSettings), Some(Section::Project));
    }

    #[test]
    fn the_faction_editor_is_its_own_tab_and_keeps_the_seven_ids_unique() {
        // UX-11 adds an editor; it is not one of the seven the ribbon had, so `TABS` keeps its
        // own meaning and the new tab proves the same facts on its own.
        assert_eq!(Tab::Factions.title(), "Factions");
        assert_eq!(Tab::Factions.id(), "factions");
        assert!(!Tab::Factions.summary().is_empty());
        assert!(Tab::Factions.implemented());
        assert_eq!(locate("factions"), Some(Route::tab(Tab::Factions)));
        assert_eq!(locate("Factions"), Some(Route::tab(Tab::Factions)));
        assert_eq!(Section::of_tab(Tab::Factions), Some(Section::Factions));
        assert_eq!(Section::Factions.route(), Some(Route::tab(Tab::Factions)));
        assert!(Section::Factions.enabled());
        let mut ids: Vec<&str> = TABS
            .iter()
            .map(|tab| tab.id())
            .chain(std::iter::once(Tab::Factions.id()))
            .chain(std::iter::once(Tab::Spells.id()))
            .chain(std::iter::once(Tab::Assets.id()))
            .chain(std::iter::once(Tab::Settings.id()))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), TABS.len() + 4);
    }

    #[test]
    fn the_spells_editor_is_its_own_tab_and_keeps_the_old_names_as_aliases() {
        // UX-16: the spell editor moved out of the Game data tab into a rail view of its own.
        assert_eq!(Tab::Spells.title(), "Spells");
        assert_eq!(Tab::Spells.id(), "spells");
        assert!(!Tab::Spells.summary().is_empty());
        assert!(Tab::Spells.implemented());
        assert_eq!(locate("spells"), Some(Route::tab(Tab::Spells)));
        assert_eq!(locate("Spells"), Some(Route::tab(Tab::Spells)));
        assert_eq!(locate("spell"), Some(Route::tab(Tab::Spells)));
        assert_eq!(Section::of_tab(Tab::Spells), Some(Section::Spells));
        assert_eq!(Section::Spells.route(), Some(Route::tab(Tab::Spells)));
        assert!(Section::Spells.enabled());
        // The old names that used to reach the spell editor still resolve: Game data and the
        // start page's spell template name the tab's own view, and the Data tab stays its alias.
        assert_eq!(locate("Game data"), Some(Route::tab(Tab::Data)));
        assert_eq!(
            locate("data"),
            Some(Route::tab(Tab::Data)),
            "the Data tab still opens the catalogue, whose Spells chip keeps the old view"
        );
        // `Focus::Spells` survives for the start page's spell template; it is no longer a route.
        assert_eq!(
            Route::on(Tab::Data, Focus::Spells).tab_of(),
            Some(Tab::Data)
        );
    }

    #[test]
    fn the_assets_hub_is_its_own_tab_with_the_old_names_as_aliases() {
        assert_eq!(Tab::Assets.title(), "Assets");
        assert_eq!(Tab::Assets.id(), "assets");
        assert!(!Tab::Assets.summary().is_empty());
        assert!(Tab::Assets.implemented());
        assert_eq!(locate("assets"), Some(Route::tab(Tab::Assets)));
        assert_eq!(Section::of_tab(Tab::Assets), Some(Section::Assets));
        assert_eq!(Section::Assets.route(), Some(Route::tab(Tab::Assets)));
        assert!(Section::Assets.enabled());
        // The old names still land on the page that carries their content.
        assert_eq!(locate("Import"), Some(Route::ImportWindow));
        assert_eq!(
            locate("ui skins"),
            Some(Route::on(
                Tab::Assets,
                Focus::Assets(crate::assets::Page::Skins)
            ))
        );
        assert_eq!(
            locate("ui-layouts"),
            Some(Route::on(
                Tab::Assets,
                Focus::Assets(crate::assets::Page::Layouts)
            ))
        );
    }

    #[test]
    fn the_tab_ids_are_unique() {
        let mut ids: Vec<&str> = TABS.iter().map(|t| t.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), TABS.len());
        let mut rail: Vec<&str> = Section::ALL.iter().map(|s| s.id()).collect();
        rail.sort_unstable();
        rail.dedup();
        assert_eq!(rail.len(), Section::ALL.len());
    }

    #[test]
    fn a_saved_session_word_finds_its_tab() {
        for tab in Tab::ALL {
            assert_eq!(Tab::from_id(tab.id()), Some(tab), "{}", tab.id());
        }
        assert_eq!(Tab::from_id(" Data "), Some(Tab::Data));
        assert_eq!(Tab::from_id("mod-settings"), Some(Tab::ModSettings));
        assert_eq!(Tab::from_id("mod settings"), Some(Tab::ModSettings));
        assert_eq!(Tab::from_id(""), None);
        assert_eq!(Tab::from_id("nonsense"), None);
        assert_eq!(Tab::ALL.len(), 11);
        assert_eq!(Tab::from_id("settings"), Some(Tab::Settings));
        assert_eq!(Section::of_tab(Tab::Settings), Some(Section::Settings));
        assert_eq!(Tab::Settings.title(), "Settings");
        assert_eq!(Tab::Settings.id(), "settings");
        assert!(!Tab::Settings.summary().is_empty());
        assert!(Tab::Settings.implemented());
    }

    #[test]
    fn every_tab_is_built() {
        // The particles editor landed in an earlier wave; the plan's UI editor is Project's options.
        let built: Vec<&str> = TABS
            .iter()
            .filter(|t| t.implemented())
            .map(|t| t.title())
            .collect();
        assert_eq!(
            built,
            [
                "Maps",
                "Game data",
                "Effects",
                "Campaign",
                "Cutscenes",
                "Scripts",
                "Project"
            ]
        );
    }
}
