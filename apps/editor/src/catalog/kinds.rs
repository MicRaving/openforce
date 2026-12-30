// SPDX-License-Identifier: GPL-3.0-or-later
//! The catalogue's entries and their categories, derived from the game's own tables.
//!
//! Every kind the editor places or edits is one [`Kind`]. An [`Entry`] is one row of that kind
//! with the human-readable name the game shows, the categories it belongs to (derived from data
//! fields, never invented) and the UI art the game draws for it.
//!
//! # Where the categories come from
//!
//! | kind | table | category groups (field or engine table) |
//! |---|---|---|
//! | buildings | 2029 `buildings` | race (`RaceID` -> 2022 `racevalues` -> 2016 text), function (the engine's work-place table 0x006EDA00 through `sf_game::rts::construction::workplace`, headquarters `0x006C73E0`, tower `0x006D8DE0`) |
//! | units | 2024 `units` | race (`CreoID` -> 2005 `Race` -> 2022 text), role (worker/hero rune creature 2003, army cost 2028 and requirement 2001, a race without buildings = creature) |
//! | objects | 2050 `objects` | object group (`Group`), deposit kind (the engine's type ranges, `sf_game::rts::objects::Deposit`), loot (2065), state object (`Flags` 0x80), monument (`0x301`, `0x303..=0x309`) |
//! | items | 2003 `items` | kind (`ItemType1`), subtype (`ItemType2` where the game documents it) |
//! | spells | 2054 `spell_lines` | magic school (`MagicBase`, SPELL-01-02) |
//!
//! See `docs/spec/EDITOR-CATALOG.md` for the addresses and the measured counts.

use std::collections::{BTreeMap, BTreeSet};

use sf_data::Database;

/// The table of placed units (a unit's type; 64-byte rows, identity `UnitID`).
pub const UNITS: u16 = 2024;
/// `creature_parameters` (the race of a unit's body).
pub const CREATURES: u16 = 2005;
/// `racevalues` (a race's row, with its name in chunk 2016).
pub const RACES: u16 = 2022;
/// `buildings` (23-byte rows, identity `BuildingID`).
pub const BUILDINGS: u16 = 2029;
/// `objects` (54-byte rows, identity `ObjectID`).
pub const OBJECTS: u16 = 2050;
/// `object_loot` (the lootable object types and their chances).
pub const OBJECT_LOOT: u16 = 2065;
/// `items` (22-byte rows, identity `ItemID`).
pub const ITEMS: u16 = 2003;
/// `item_ui` (a chunk 2012 row names an item's icon mesh).
pub const ITEM_UI: u16 = 2012;
/// `spells` (a spell level).
pub const SPELLS: u16 = 2002;
/// `spell_lines` (a spell as a player learns it; owns the icon and the school).
pub const SPELL_LINES: u16 = 2054;
/// `army_unit_resource` (what an army unit costs; 2028).
pub const ARMY_COST: u16 = 2028;
/// `army_unit_buildings` (which building an army unit needs; 2001).
pub const ARMY_REQUIRES: u16 = 2001;
/// `unit_equipment` (2025).
pub const UNIT_EQUIPMENT: u16 = 2025;
/// `unit_spells` (2026).
pub const UNIT_SPELLS: u16 = 2026;
/// `unit_loot` (2040).
pub const UNIT_LOOT: u16 = 2040;
/// `upgrades` (2036; its `BuildingID` names the building whose button sells the upgrade).
pub const UPGRADES: u16 = 2036;

/// The display language of every name: **1**, English, the game's own.
pub const LANGUAGE: u8 = 1;

/// One kind of thing the editor catalogs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Buildings,
    Units,
    Objects,
    Items,
    Spells,
}

impl Kind {
    /// Every kind, in the order the Data tab lists them.
    pub const ALL: [Kind; 5] = [
        Kind::Buildings,
        Kind::Units,
        Kind::Objects,
        Kind::Items,
        Kind::Spells,
    ];

    /// The kind's human name (sentence case).
    pub fn title(self) -> &'static str {
        match self {
            Kind::Buildings => "Buildings",
            Kind::Units => "Units",
            Kind::Objects => "Objects",
            Kind::Items => "Items",
            Kind::Spells => "Spells",
        }
    }

    /// The kind's singular, for a status line or a tooltip.
    pub fn singular(self) -> &'static str {
        match self {
            Kind::Buildings => "building",
            Kind::Units => "unit",
            Kind::Objects => "object",
            Kind::Items => "item",
            Kind::Spells => "spell",
        }
    }

    /// The kind's stable word, for a script step or a saved filter.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Buildings => "buildings",
            Kind::Units => "units",
            Kind::Objects => "objects",
            Kind::Items => "items",
            Kind::Spells => "spells",
        }
    }

    /// The kind by its stable word.
    pub fn from_key(key: &str) -> Option<Kind> {
        let key = key.trim().to_ascii_lowercase();
        Kind::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// The category groups the placement palette clusters a kind by: the outer heading and, for a
/// big cluster, the inner one (EDITOR-CATALOG-10). The categories themselves are the data's
/// (EDITOR-CATALOG-02..04); this only says which of them make the headings.
pub fn cluster_groups(kind: Kind) -> (&'static str, Option<&'static str>) {
    match kind {
        Kind::Buildings => ("Race", Some("Function")),
        Kind::Units => ("Role", Some("Race")),
        Kind::Objects => ("Kind", Some("Group")),
        Kind::Items => ("Kind", Some("Subtype")),
        Kind::Spells => ("School", None),
    }
}

/// One cluster of the palette: a category label and its entries, in catalogue order.
#[derive(Clone, Debug)]
pub struct Cluster<'a> {
    pub label: String,
    pub entries: Vec<&'a Entry>,
}

/// The label an entry carries in a category group, or "Other".
fn label_in(entry: &Entry, group: &str) -> String {
    entry
        .categories
        .iter()
        .find(|c| c.group == group)
        .map(|c| c.label.clone())
        .unwrap_or_else(|| "Other".to_string())
}

/// Split entries into clusters by a category group: the clusters in label order ("Other" last),
/// each keeping the entries' order.
pub fn clusters<'a>(entries: &[&'a Entry], group: &str) -> Vec<Cluster<'a>> {
    let mut by_label: BTreeMap<String, Vec<&'a Entry>> = BTreeMap::new();
    for entry in entries {
        by_label
            .entry(label_in(entry, group))
            .or_default()
            .push(entry);
    }
    let other = by_label.remove("Other");
    let mut out: Vec<Cluster<'a>> = by_label
        .into_iter()
        .map(|(label, entries)| Cluster { label, entries })
        .collect();
    if let Some(entries) = other {
        out.push(Cluster {
            label: "Other".to_string(),
            entries,
        });
    }
    out
}

/// One category of one kind: a stable id, the group it belongs to and its human label.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Category {
    /// Stable and unique inside a kind, e.g. `race:human` or `role:worker`.
    pub id: String,
    /// The flyout's heading, e.g. "Race".
    pub group: &'static str,
    /// The word a player reads, e.g. "Human".
    pub label: String,
    /// The data's own label the display name came from, when the two differ ("Player Race
    /// Darkelf" behind "Darkelf", EDAUD-42): the flyout shows it on hover.
    pub raw: Option<String>,
}

impl Category {
    /// A category whose id is `<prefix>:<slug>`.
    pub fn new(
        group: &'static str,
        prefix: &str,
        slug: &str,
        label: impl Into<String>,
    ) -> Category {
        Category {
            id: format!("{prefix}:{slug}"),
            group,
            label: label.into(),
            raw: None,
        }
    }

    /// A category that also knows the data's own label (the race rows, EDAUD-42).
    pub fn with_raw(
        group: &'static str,
        prefix: &str,
        slug: &str,
        label: impl Into<String>,
        raw: impl Into<String>,
    ) -> Category {
        let raw = raw.into();
        let label: String = label.into();
        Category {
            id: format!("{prefix}:{slug}"),
            group,
            raw: (raw != label).then_some(raw),
            label,
        }
    }
}

/// The UI art the game draws for an entry.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IconSpec {
    /// UI icon meshes (chunk 2012 `MeshName` or a spell line's `MeshName`), drawn in order into
    /// the icon square. Empty when the data names no picture.
    Ui(Vec<String>),
    /// No shipped UI picture: a thumbnail of the unit's 3-D model (the game shows a unit as a
    /// figure, not as a 2-D icon), rendered offscreen at [`super::icons::SIZE`] pixels.
    Unit(u16),
    /// No shipped UI picture: a thumbnail of a building (2029) or a map object (2050) from the
    /// install's library meshes (`preview::static_model`), rendered offscreen.
    Static { chunk: u16, id: u16 },
    /// The game ships no picture for this kind (chunk 2050 has no UI art): the grid draws the
    /// name's initial on a plain tile.
    Initial,
}

impl IconSpec {
    /// No picture at all.
    pub fn none() -> IconSpec {
        IconSpec::Ui(Vec::new())
    }

    /// Whether the spec names any picture.
    pub fn is_empty(&self) -> bool {
        matches!(self, IconSpec::Ui(meshes) if meshes.is_empty())
    }
}

/// One row of one kind.
#[derive(Clone, Debug)]
pub struct Entry {
    pub kind: Kind,
    /// The row's identity in its table (a unit id, a building id, an object id, an item id, a
    /// spell **line** id).
    pub id: u16,
    /// The name the game shows (chunk 2016 through the row's `StringID`), with a fallback that
    /// names the row by its kind and id when the data has no text.
    pub name: String,
    /// A short second line: the race and role of a unit, the school of a spell, the family of an
    /// object.
    pub subtitle: String,
    /// The categories it belongs to, in a stable order (group, then label).
    pub categories: Vec<Category>,
    /// The game's UI art for it, or [`IconSpec::Initial`].
    pub icon: IconSpec,
}

impl Entry {
    /// Whether the entry has the category id.
    pub fn has_category(&self, id: &str) -> bool {
        self.categories.iter().any(|c| c.id == id)
    }

    /// The text the search field matches: the name, the id and every category label.
    pub fn haystack(&self) -> String {
        let mut out = format!("{} {} {}", self.name, self.id, self.subtitle);
        for category in &self.categories {
            out.push(' ');
            out.push_str(&category.label);
        }
        out.to_ascii_lowercase()
    }
}

/// A category with how many entries of its kind carry it (the flyout's count).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategorySummary {
    pub category: Category,
    pub count: usize,
}

/// The whole catalogue of one database.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    entries: BTreeMap<Kind, Vec<Entry>>,
    categories: BTreeMap<Kind, Vec<CategorySummary>>,
}

impl Catalog {
    /// Read every kind from the database.
    pub fn from_database(db: &Database) -> Catalog {
        let races = race_names(db);
        let mut entries = BTreeMap::new();
        entries.insert(Kind::Buildings, building_entries(db, &races));
        entries.insert(Kind::Units, unit_entries(db, &races));
        entries.insert(Kind::Objects, object_entries(db));
        entries.insert(Kind::Items, item_entries(db));
        entries.insert(Kind::Spells, spell_entries(db));
        let mut categories = BTreeMap::new();
        for (&kind, list) in &entries {
            categories.insert(kind, summarise(list));
        }
        Catalog {
            entries,
            categories,
        }
    }

    /// The entries of one kind, in id order.
    pub fn entries(&self, kind: Kind) -> &[Entry] {
        self.entries.get(&kind).map(Vec::as_slice).unwrap_or(&[])
    }

    /// One entry.
    pub fn entry(&self, kind: Kind, id: u16) -> Option<&Entry> {
        self.entries(kind).iter().find(|entry| entry.id == id)
    }

    /// The kind's categories with their counts, grouped by group and sorted by label.
    pub fn categories(&self, kind: Kind) -> &[CategorySummary] {
        self.categories.get(&kind).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The entries matching a filter, in id order.
    pub fn filtered(&self, kind: Kind, filter: &Filter) -> Vec<&Entry> {
        self.entries(kind)
            .iter()
            .filter(|entry| filter.matches(entry))
            .collect()
    }

    /// How many entries every kind has.
    pub fn counts(&self) -> BTreeMap<Kind, usize> {
        self.entries
            .iter()
            .map(|(&kind, list)| (kind, list.len()))
            .collect()
    }
}

/// What the palette and the list show: a search, the chosen categories and the map filter.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// Free text: every whitespace-separated word must occur in the name, the id, the subtitle
    /// or a category label (case-insensitive).
    pub search: String,
    /// The chosen category ids. Inside one group they are alternatives; across groups every
    /// group must be met.
    pub chosen: BTreeSet<String>,
    /// Only the entries placed on the open map, when the caller passes a set.
    pub placed_only: bool,
}

impl Filter {
    /// The group an id belongs to, from its prefix (`race:human` -> `race`). The prefix is the
    /// group's key, so a filter works without the catalogue.
    pub fn group_of(id: &str) -> &str {
        id.split_once(':').map(|(group, _)| group).unwrap_or(id)
    }

    /// Whether an entry passes the search and the category flyout (the map filter needs the
    /// placed set, which [`Filter::matches_on`] takes).
    pub fn matches(&self, entry: &Entry) -> bool {
        self.matches_text(entry) && self.matches_categories(entry)
    }

    /// Whether an entry passes, with the placed set the map filter needs. Without a set the
    /// "placed on this map" toggle does not filter.
    pub fn matches_on(&self, entry: &Entry, placed: Option<&PlacedSet>) -> bool {
        if !self.matches(entry) {
            return false;
        }
        match (self.placed_only, placed) {
            (true, Some(set)) => set.contains(entry.kind, entry.id),
            _ => true,
        }
    }

    /// The search alone: every whitespace-separated word must occur somewhere in the entry's
    /// text (the shared rule, `widgets::search_matches`).
    pub fn matches_text(&self, entry: &Entry) -> bool {
        let needle = self.search.trim();
        needle.is_empty() || crate::ui::widgets::search_matches(needle, &entry.haystack())
    }

    /// The category flyout alone: inside one group the chosen categories are alternatives;
    /// across groups every chosen group must be met.
    pub fn matches_categories(&self, entry: &Entry) -> bool {
        let mut wanted: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for id in &self.chosen {
            wanted
                .entry(Filter::group_of(id))
                .or_default()
                .insert(id.as_str());
        }
        wanted.iter().all(|(group, ids)| {
            entry.categories.iter().any(|category| {
                Filter::group_of(&category.id) == *group && ids.contains(category.id.as_str())
            })
        })
    }
}

/// The entries placed on the open map, for the "placed on this map" filter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlacedSet {
    seen: BTreeSet<(Kind, u16)>,
}

impl PlacedSet {
    pub fn insert(&mut self, kind: Kind, id: u16) {
        self.seen.insert((kind, id));
    }

    /// Every placement, in kind/id order.
    pub fn iter(&self) -> impl Iterator<Item = (Kind, u16)> + '_ {
        self.seen.iter().copied()
    }

    pub fn clear(&mut self) {
        self.seen.clear();
    }

    pub fn contains(&self, kind: Kind, id: u16) -> bool {
        self.seen.contains(&(kind, id))
    }

    pub fn len(&self) -> usize {
        self.seen.len()
    }

    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

/// The data's own race names by race byte (`racevalues` 2022 `CreoID` -> its `StringID` text,
/// as the table spells them: "Player Race Darkelf", "Clan Dark Elf 1 (24)"). The display label
/// a flyout shows is [`plain_race_name`] of it; the raw name stays on hover (EDAUD-42).
fn race_names(db: &Database) -> BTreeMap<u8, String> {
    let mut out = BTreeMap::new();
    let Some(table) = db.table(RACES) else {
        return out;
    };
    for row in table.iter() {
        let Some(race) = row.u8("CreoID") else {
            continue;
        };
        let name = row
            .u16("StringID")
            .and_then(|id| db.text(id, LANGUAGE))
            .unwrap_or_default();
        out.insert(race, name);
    }
    out
}

/// The shipped race label without its kind prefix, in the words a player reads: "Player Race
/// Human" -> "Human", "Clan Orc 1 (Grarg)" -> "Orc 1 (Grarg)", "Animal Wolf" -> "Wolf",
/// "MP Enemies" -> "Enemies", "DL Race X" -> "X".
///
/// Two data rules meet here: the text table spells the six avatar races "Player Race Human", "Player
/// Race Elf", … (chunk 2016 ids 186..191, the game's own HUD says "Human"), and the race rows carry
/// their *kind* in the same label for every other race ("Clan", "Animal", "DL Race", "MP" prefixes;
/// the shipped table even writes "ClanHuman 12 (…)" without a space).
pub fn plain_race_name(name: &str) -> String {
    let trimmed = name.trim();
    // The shipped table writes this one without a space: "ClanHuman 12 (...)".
    if let Some(rest) = trimmed.strip_prefix("ClanHuman ") {
        return format!("Human {rest}");
    }
    for prefix in [
        "Player Race ",
        "Player race ",
        "Clan ",
        "Animal ",
        "DL Race ",
        "Race ",
        "MP ",
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let rest = rest.trim();
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    trimmed.to_string()
}

/// A race's human name, or "Race N" where the data names none.
fn race_label(races: &BTreeMap<u8, String>, race: u8) -> String {
    match races.get(&race).map(|s| s.trim()) {
        Some(name) if !name.is_empty() => plain_race_name(name),
        _ if race == 0 => "No race".to_string(),
        _ => format!("Race {race}"),
    }
}

/// The Race category of one entry: the display label a player reads, the data's own name on
/// hover (EDAUD-42).
fn race_category(races: &BTreeMap<u8, String>, race: u8) -> Category {
    let label = race_label(races, race);
    match races.get(&race).map(|s| s.trim()) {
        Some(raw) if !raw.is_empty() => {
            Category::with_raw("Race", "race", &slug(&label), label, raw)
        }
        _ => Category::new("Race", "race", &slug(&label), label),
    }
}

/// A row's name from its `StringID`, or a fallback naming the row.
fn row_name(db: &Database, chunk: u16, id: u16, kind: &str) -> String {
    let name = db
        .table(chunk)
        .and_then(|table| table.iter().find(|r| identity(r, chunk) == Some(id)))
        .and_then(|row| row.u16("StringID"))
        .and_then(|text| db.text(text, LANGUAGE))
        .unwrap_or_default();
    let name = name.trim();
    if name.is_empty() {
        format!("{kind} {id}")
    } else {
        name.to_string()
    }
}

/// The identity field of a table (the first field the field map marks as identity).
fn identity(row: &sf_data::Record, chunk: u16) -> Option<u16> {
    let field = sf_mod::identity_field(chunk)?;
    row.u16(field)
}

/// A slug for a category id: lower case ASCII words joined by `-`.
fn slug(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "other".to_string()
    } else {
        out
    }
}

/// A 2050 `Group` handle as words: `nature_tree_01` -> "Nature tree".
fn humanise(handle: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    for part in handle.split(['_', '-', '/', '\\', ' ']) {
        let part = part.trim();
        if part.is_empty() || part.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let mut chars = part.chars();
        let Some(first) = chars.next() else {
            continue;
        };
        let mut word = String::new();
        word.extend(first.to_uppercase());
        word.push_str(chars.as_str());
        words.push(word);
    }
    if words.is_empty() {
        "Unnamed".to_string()
    } else {
        words.join(" ")
    }
}

/// The building functions the engine's work-place table gives (0x006EDA00).
fn building_function(id: u16) -> Option<(&'static str, &'static str)> {
    use sf_game::rts::construction::{workplace, Work};
    if id > u16::from(u8::MAX) {
        return None;
    }
    let kind = id.to_le_bytes()[0];
    if sf_game::rts::monument::HEADQUARTERS
        .iter()
        .any(|&(s, m, l)| [s, m, l].contains(&kind))
    {
        return Some(("headquarters", "Headquarters"));
    }
    if sf_game::rts::construction::tower_unit(kind).is_some() {
        return Some(("tower", "Tower"));
    }
    let work = workplace(kind)?;
    Some(match work.work {
        Work::Gather(sf_game::rts::objects::Resource::Tree) => ("woodcutter", "Woodcutter"),
        Work::Gather(sf_game::rts::objects::Resource::Stone) => ("quarry", "Quarry"),
        Work::Gather(sf_game::rts::objects::Resource::Iron) => ("mine", "Mine"),
        Work::Produce(_) => ("production", "Production"),
        Work::Hunt => ("hunting", "Hunting"),
        Work::Farm => ("farm", "Farm"),
        Work::Fish => ("fishing", "Fishing"),
        Work::Refine => ("refining", "Refining"),
        Work::Breed => ("cattle", "Cattle"),
        Work::Berries => ("berries", "Berries"),
        Work::Shrine => ("shrine", "Shrine"),
        Work::Plant => ("forestry", "Forestry"),
        Work::Corpses => ("corpse-collection", "Corpse collection"),
        Work::Other => ("other-work", "Other work"),
    })
}

/// The building entries of chunk 2029.
fn building_entries(db: &Database, races: &BTreeMap<u8, String>) -> Vec<Entry> {
    let mut out = Vec::new();
    let plans = plan_pictures(db);
    // The buildings that sell upgrades (chunk 2036 `BuildingID`; the engine's upgrade button
    // table, 0x00A46330).
    let upgrade_hosts: BTreeSet<u16> = db
        .table(UPGRADES)
        .map(|table| {
            table
                .iter()
                .filter_map(|row| row.u16("BuildingID"))
                .collect()
        })
        .unwrap_or_default();
    let Some(table) = db.table(BUILDINGS) else {
        return out;
    };
    for row in table.iter() {
        let Some(id) = row.u16("BuildingID") else {
            continue;
        };
        let race = row.u8("RaceID").unwrap_or(0);
        let race_name = race_label(races, race);
        let mut categories = vec![race_category(races, race)];
        let (function_id, function) = match building_function(id) {
            Some(pair) => pair,
            None if upgrade_hosts.contains(&id) => ("upgrades", "Offers upgrades"),
            None => ("other", "Other building"),
        };
        categories.push(Category::new("Function", "function", function_id, function));
        let mut subtitle = format!("{race_name} {function}");
        if let Some(workers) = row.u8("WorkerPlaces").filter(|n| *n > 0) {
            subtitle.push_str(&format!(", {workers} worker places"));
        }
        let icon = plans.buildings.get(&id).cloned().unwrap_or_else(|| {
            if u8::try_from(id).is_ok() {
                IconSpec::Static {
                    chunk: BUILDINGS,
                    id,
                }
            } else {
                IconSpec::none()
            }
        });
        out.push(Entry {
            kind: Kind::Buildings,
            id,
            name: row_name(db, BUILDINGS, id, "Building"),
            subtitle,
            categories,
            icon,
        });
    }
    out
}

/// The unit roles: a worker or hero rune's creature, an army unit, or neither.
struct UnitRoles {
    workers: BTreeSet<u16>,
    heroes: BTreeSet<u16>,
    army: BTreeSet<u16>,
}

impl UnitRoles {
    fn read(db: &Database) -> UnitRoles {
        let mut workers = BTreeSet::new();
        let mut heroes = BTreeSet::new();
        if let Some(table) = db.table(ITEMS) {
            for row in table.iter() {
                let Some(kind) = row.u8("ItemType1") else {
                    continue;
                };
                let Some(race) = row.u8("ItemType2") else {
                    continue;
                };
                let Some(creo) = row.u16("CreoID").filter(|c| *c != 0) else {
                    continue;
                };
                match kind {
                    2 if (1..=6).contains(&race) => {
                        workers.insert(creo);
                    }
                    2 | 3 if race == 0 => {
                        heroes.insert(creo);
                    }
                    _ => {}
                }
            }
        }
        let mut army = BTreeSet::new();
        for chunk in [ARMY_COST, ARMY_REQUIRES] {
            if let Some(table) = db.table(chunk) {
                for row in table.iter() {
                    if let Some(unit) = row.u16("UnitID") {
                        army.insert(unit);
                    }
                }
            }
        }
        UnitRoles {
            workers,
            heroes,
            army,
        }
    }
}

/// The unit entries of chunk 2024.
fn unit_entries(db: &Database, races: &BTreeMap<u8, String>) -> Vec<Entry> {
    let roles = UnitRoles::read(db);
    let mut creature_race: BTreeMap<u16, u8> = BTreeMap::new();
    if let Some(table) = db.table(CREATURES) {
        for row in table.iter() {
            if let (Some(creo), Some(race)) = (row.u16("CreoID"), row.u8("Race")) {
                creature_race.insert(creo, race);
            }
        }
    }
    let plans = plan_pictures(db);
    let mut out = Vec::new();
    let Some(table) = db.table(UNITS) else {
        return out;
    };
    for row in table.iter() {
        let Some(id) = row.u16("UnitID") else {
            continue;
        };
        let creo = row.u16("CreoID").unwrap_or(0);
        let race = creature_race.get(&creo).copied().unwrap_or(0);
        let race_name = race_label(races, race);
        let role = if roles.workers.contains(&creo) {
            ("worker", "Worker")
        } else if roles.heroes.contains(&creo) {
            ("hero", "Hero")
        } else if roles.army.contains(&id) {
            ("army", "Army unit")
        } else if creo == 0 {
            ("produced", "Produced body")
        } else if (1..=6).contains(&race) {
            ("npc", "NPC")
        } else {
            ("creature", "Creature")
        };
        let mut categories = vec![
            race_category(races, race),
            Category::new("Role", "role", role.0, role.1),
        ];
        if db
            .table(UNIT_LOOT)
            .is_some_and(|t| t.iter().any(|r| r.u16("UnitID") == Some(id)))
        {
            categories.push(Category::new(
                "Loot",
                "loot",
                "carries-loot",
                "Carries loot",
            ));
        }
        if db
            .table(UNIT_SPELLS)
            .is_some_and(|t| t.iter().any(|r| r.u16("UnitID") == Some(id)))
        {
            categories.push(Category::new("Spells", "spells", "casts", "Casts spells"));
        }
        let icon = plans.units.get(&id).cloned().unwrap_or_else(|| {
            if creo == 0 {
                IconSpec::none()
            } else {
                IconSpec::Unit(id)
            }
        });
        out.push(Entry {
            kind: Kind::Units,
            id,
            name: row_name(db, UNITS, id, "Unit"),
            subtitle: format!("{race_name} {}", role.1),
            categories,
            icon,
        });
    }
    out
}

/// The object entries of chunk 2050.
fn object_entries(db: &Database) -> Vec<Entry> {
    let lootable: BTreeSet<u16> = db
        .table(OBJECT_LOOT)
        .map(|table| table.iter().filter_map(|row| row.u16("ObjectID")).collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    let Some(table) = db.table(OBJECTS) else {
        return out;
    };
    for row in table.iter() {
        let Some(id) = row.u16("ObjectID") else {
            continue;
        };
        let mut categories = Vec::new();
        let handle = row.string_display("Group").unwrap_or_default();
        let group = if handle.trim().is_empty() {
            "No group".to_string()
        } else {
            humanise(&handle)
        };
        categories.push(Category::new(
            "Group",
            "group",
            &slug(&group),
            group.clone(),
        ));
        let lower = group.to_lowercase();
        let kind = if let Some(deposit) = sf_game::rts::objects::Deposit::of_type(id) {
            use sf_game::rts::objects::Deposit;
            let (key, label) = match deposit {
                Deposit::BerryBush => ("berry-bush", "Berry bush"),
                Deposit::Stone => ("stone", "Stone deposit"),
                Deposit::Tree => ("tree", "Tree"),
                Deposit::Wheat => ("wheat", "Wheat field"),
                Deposit::Mushroom => ("mushroom", "Mushroom"),
                Deposit::AriaSpring => ("aria", "Aria spring"),
                Deposit::LenyaHerb => ("lenya", "Lenya herb"),
                Deposit::Iron => ("iron", "Iron deposit"),
                Deposit::Moonsilver => ("moonsilver", "Moonsilver deposit"),
                Deposit::Fish => ("fish", "Fish shoal"),
            };
            categories.push(Category::new("Kind", "kind", key, label));
            label.to_string()
        } else if id == 0x301 {
            categories.push(Category::new("Kind", "kind", "bindstone", "Bindstone"));
            "Bindstone".to_string()
        } else if (0x303..=0x309).contains(&id) {
            categories.push(Category::new("Kind", "kind", "monument", "Monument"));
            "Monument".to_string()
        } else if id == 0x30A || id == 0xB2B {
            categories.push(Category::new("Kind", "kind", "portal", "Portal"));
            "Portal".to_string()
        } else if lower.contains("chest") || lower.contains("kiste") {
            categories.push(Category::new("Kind", "kind", "chest", "Chest"));
            "Chest".to_string()
        } else if lower.contains("corpse") {
            categories.push(Category::new("Kind", "kind", "corpse", "Corpse"));
            "Corpse".to_string()
        } else if lootable.contains(&id) {
            categories.push(Category::new("Kind", "kind", "lootable", "Lootable object"));
            "Lootable object".to_string()
        } else {
            categories.push(Category::new("Kind", "kind", "decoration", "Decoration"));
            "Decoration".to_string()
        };
        if lootable.contains(&id) {
            categories.push(Category::new("Loot", "loot", "lootable", "Lootable"));
        }
        if row.u16("ResourceAmount").is_some_and(|amount| amount > 0) {
            categories.push(Category::new(
                "Resource",
                "resource",
                "harvestable",
                "Harvestable",
            ));
        }
        out.push(Entry {
            kind: Kind::Objects,
            id,
            name: row_name(db, OBJECTS, id, "Object"),
            subtitle: format!("{group} - {kind}"),
            categories,
            icon: IconSpec::Static { chunk: OBJECTS, id },
        });
    }
    out
}

/// What an item's `ItemType1` says it is (the game's item categories).
fn item_kind_name(kind: u8) -> Option<(&'static str, &'static str)> {
    Some(match kind {
        1 => ("equipment", "Equipment"),
        2 => ("rune", "Rune"),
        3 => ("board-rune", "Rune on the board"),
        4 => ("scroll", "Spell scroll"),
        5 => ("spell", "Learned spell"),
        6 => ("unit-plan", "Unit plan"),
        7 => ("building-plan", "Building plan"),
        8 => ("unit-board", "Unit plan board"),
        9 => ("building-board", "Building plan board"),
        10 => ("miscellaneous", "Miscellaneous"),
        11 => ("other", "Other items"),
        _ => return None,
    })
}

/// What an item's `ItemType2` says it is, where the game documents the number.
fn item_subtype_name(kind: u8, sub: u8) -> Option<(&'static str, &'static str)> {
    if kind != 1 {
        return None;
    }
    Some(match sub {
        1 => ("helmet", "Helmet"),
        2 => ("chest", "Chest armour"),
        3 => ("legs", "Leg armour"),
        6 => ("ring", "Ring"),
        7 => ("one-handed", "One-handed weapon"),
        8 => ("two-handed", "Two-handed weapon"),
        9 => ("shield", "Shield"),
        10 => ("robe", "Robe"),
        11 | 13 => ("npc-figure", "NPC figure"),
        12 => ("ranged", "Ranged weapon"),
        _ => return None,
    })
}

/// The item entries of chunk 2003.
fn item_entries(db: &Database) -> Vec<Entry> {
    let icons = item_icons(db);
    let mut out = Vec::new();
    let Some(table) = db.table(ITEMS) else {
        return out;
    };
    for row in table.iter() {
        let Some(id) = row.u16("ItemID") else {
            continue;
        };
        let kind = row.u8("ItemType1").unwrap_or(0);
        let sub = row.u8("ItemType2").unwrap_or(0);
        let mut categories = Vec::new();
        let kind_name = item_kind_name(kind);
        if let Some((key, label)) = kind_name {
            categories.push(Category::new("Kind", "type", key, label));
        } else {
            categories.push(Category::new("Kind", "type", "other", "Other items"));
        }
        if let Some((key, label)) = item_subtype_name(kind, sub) {
            categories.push(Category::new("Subtype", "subtype", key, label));
        }
        let subtitle = match (kind_name, item_subtype_name(kind, sub)) {
            (Some((_, kind)), Some((_, sub))) => format!("{kind}, {sub}"),
            (Some((_, kind)), None) => kind.to_string(),
            (None, Some((_, sub))) => sub.to_string(),
            (None, None) => "Other items".to_string(),
        };
        let icon = icons.get(&id).cloned().unwrap_or_else(IconSpec::none);
        out.push(Entry {
            kind: Kind::Items,
            id,
            name: row_name(db, ITEMS, id, "Item"),
            subtitle,
            categories,
            icon,
        });
    }
    out
}

/// The spell entries: one per **spell line** (the thing a player learns and the row that owns
/// the icon and the school), chunk 2054.
fn spell_entries(db: &Database) -> Vec<Entry> {
    let mut levels: BTreeMap<u16, Vec<u8>> = BTreeMap::new();
    if let Some(table) = db.table(SPELLS) {
        for row in table.iter() {
            if let Some(line) = row.u16("SpellLine") {
                levels.entry(line).or_default().push(spell_level(row));
            }
        }
    }
    let mut out = Vec::new();
    let Some(table) = db.table(SPELL_LINES) else {
        return out;
    };
    for row in table.iter() {
        let Some(id) = row.u16("SpellLineID") else {
            continue;
        };
        let school = row.u8("MagicBase").unwrap_or(0);
        let (school_key, school_name) = school_name(school);
        let mut categories = vec![Category::new("School", "school", school_key, school_name)];
        if row.u8("Flags").is_some_and(|flags| flags & 0x04 != 0) {
            categories.push(Category::new("Effect", "effect", "aura", "Aura"));
        }
        let uses = levels.get(&id).map(Vec::as_slice).unwrap_or(&[]);
        if uses.is_empty() {
            categories.push(Category::new("Use", "use", "unused", "No spell level"));
        } else {
            categories.push(Category::new("Use", "use", "castable", "Castable"));
        }
        let subtitle = match (uses.iter().min(), uses.iter().max()) {
            (Some(min), Some(max)) if min != max => format!("{school_name}, levels {min}-{max}"),
            (Some(level), _) => format!("{school_name}, level {level}"),
            _ => format!("{school_name}, no level"),
        };
        let icon = row
            .string_display("MeshName")
            .filter(|mesh| !mesh.trim().is_empty())
            .map(|mesh| IconSpec::Ui(vec![mesh]))
            .unwrap_or_else(IconSpec::none);
        out.push(Entry {
            kind: Kind::Spells,
            id,
            name: row_name(db, SPELL_LINES, id, "Spell"),
            subtitle,
            categories,
            icon,
        });
    }
    out
}

/// A spell row's requirement level: the level of its first `SkillReq` entry, read the way
/// `spells::data::level_of` reads it (chunk 2002 bytes 4..16, ten 3-byte `{id, sub, level}`
/// entries).
fn spell_level(row: &sf_data::Record) -> u8 {
    let Some(raw) = row.raw_field("SkillReq") else {
        return 0;
    };
    raw.as_chunks::<3>()
        .0
        .iter()
        .find(|entry| entry.first().is_some_and(|id| *id != 0))
        .and_then(|entry| entry.get(2).copied())
        .unwrap_or(0)
}

/// The magic school's key and human name (`MagicBase`, SPELL-01-02).
pub fn school_name(school: u8) -> (&'static str, &'static str) {
    match school {
        0 => ("none", "No school"),
        1 => ("fire", "Fire"),
        2 => ("ice", "Ice"),
        3 => ("black", "Black magic"),
        4 => ("mind", "Mind magic"),
        5 => ("elemental", "Elemental"),
        _ => ("unknown", "Unknown school"),
    }
}

/// The pictures the game shows for the buildings and units: a plan item's picture (chunk 2012,
/// `Count` 2) of the board item that names the building or unit (`ItemType1` 9/8, else the scroll
/// 7/6).
#[derive(Default)]
pub(crate) struct PlanPictures {
    pub(crate) buildings: BTreeMap<u16, IconSpec>,
    pub(crate) units: BTreeMap<u16, IconSpec>,
}

pub(crate) fn plan_pictures(db: &Database) -> PlanPictures {
    let mut by_item: BTreeMap<u16, Vec<(u8, String)>> = BTreeMap::new();
    if let Some(table) = db.table(ITEM_UI) {
        for row in table.iter() {
            let (Some(item), Some(mesh)) = (row.u16("ItemID"), row.string_display("MeshName"))
            else {
                continue;
            };
            let alpha = mesh.trim();
            if alpha.is_empty() {
                continue;
            }
            by_item
                .entry(item)
                .or_default()
                .push((row.u8("Count").unwrap_or(0), alpha.to_string()));
        }
    }
    let picture = |item: u16| -> IconSpec {
        let Some(rows) = by_item.get(&item) else {
            return IconSpec::none();
        };
        // The picture is the `Count` 2 layer (the building or unit drawn on the plan); the
        // `Count` 1 layer is the scroll or board itself.
        let mut overlay: Vec<String> = rows
            .iter()
            .filter(|(count, _)| *count == 2)
            .map(|(_, mesh)| mesh.clone())
            .collect();
        if overlay.is_empty() {
            overlay = rows.iter().map(|(_, mesh)| mesh.clone()).collect();
        }
        IconSpec::Ui(overlay)
    };
    let mut plans = PlanPictures::default();
    let Some(table) = db.table(ITEMS) else {
        return plans;
    };
    for row in table.iter() {
        let Some(item) = row.u16("ItemID") else {
            continue;
        };
        let kind = row.u8("ItemType1").unwrap_or(0);
        let icon = picture(item);
        if icon.is_empty() {
            continue;
        }
        match kind {
            8 | 6 => {
                if let Some(unit) = row.u16("UnitID").filter(|u| *u != 0) {
                    plans.units.entry(unit).or_insert(icon);
                }
            }
            9 | 7 => {
                if let Some(building) = row.u16("BuildingID").filter(|b| *b != 0) {
                    plans.buildings.entry(building).or_insert(icon);
                }
            }
            _ => {}
        }
    }
    plans
}

/// Every item's own icon: the chunk 2012 rows of its id, drawn in `Count` order (the scroll's
/// base under the picture).
fn item_icons(db: &Database) -> BTreeMap<u16, IconSpec> {
    let mut out: BTreeMap<u16, Vec<(u8, String)>> = BTreeMap::new();
    if let Some(table) = db.table(ITEM_UI) {
        for row in table.iter() {
            let (Some(item), Some(mesh)) = (row.u16("ItemID"), row.string_display("MeshName"))
            else {
                continue;
            };
            let mesh = mesh.trim();
            if mesh.is_empty() {
                continue;
            }
            out.entry(item)
                .or_default()
                .push((row.u8("Count").unwrap_or(0), mesh.to_string()));
        }
    }
    out.into_iter()
        .map(|(item, mut rows)| {
            rows.sort();
            (
                item,
                IconSpec::Ui(rows.into_iter().map(|(_, mesh)| mesh).collect()),
            )
        })
        .collect()
}

/// The categories of a list with their counts.
fn summarise(entries: &[Entry]) -> Vec<CategorySummary> {
    let mut counts: BTreeMap<(String, &'static str, String), usize> = BTreeMap::new();
    for entry in entries {
        for category in &entry.categories {
            *counts
                .entry((category.id.clone(), category.group, category.label.clone()))
                .or_default() += 1;
        }
    }
    counts
        .into_iter()
        .map(|((id, group, label), count)| CategorySummary {
            category: Category {
                id,
                group,
                label,
                raw: None,
            },
            count,
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests;
