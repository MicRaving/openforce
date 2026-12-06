// SPDX-License-Identifier: GPL-3.0-or-later
//! The language database: one ChunkFile per language per layer, mounted beside `GameData.cff`.
//!
//! A product's text is a **second database namespace** (`docs/spec/SF2-TEXT.md`, SF2-TEXT-FILES):
//! `<layer>/data/<language>.cff` for every slot that carries one, with the same 21 chunks in every
//! file. Two chunks are keyed by a **string**, the dialog table `9050` and the UI table `9003`; the
//! other nineteen are keyed by a table id and supply the names and help texts of abilities,
//! buildings, items, objects, skills, spells, heroes, units, quests and item affixes
//! (SF2-TEXT-DOMAIN). The engine fills each slot's file with its own 21 loaders and keeps per-layer
//! origin; a later layer's file appends text rather than replacing it on every shipped key
//! (SF2-TEXT-LAYER).
//!
//! The reader is a plain view over those records:
//!
//! * [`Texts::dialog`] answers a script tag exactly (byte for byte, SF2-TEXT-TAG), and
//!   [`Texts::dialog_or`] applies the miss rule `[<tag>] <the script's text>` (`src: 0x006428e0`).
//! * [`Texts::ui`] answers a UI key, [`Texts::table`] one of the nineteen id-keyed tables, and the
//!   small views (`unit_name`, `spell_help`, `quest_text`, …) name the column a table carries so a
//!   caller never counts string positions.
//! * [`markup`] splits a line into literal text, `<…>` cues, `<BR>` and `%N%` slots.
//! * [`language`] holds the text language (a setting, default English) and the speech language
//!   (the install's `language.xml`).
//!
//! Nothing here mounts by itself: [`Texts::from_mount`] reads the language files of the same
//! [`ProductMount`] the [`crate::layers::LayerStack`] was built from, so both see the same layers.
//!
//! The shipped data is fixed, so the counts of SF2-TEXT-CENSUS are corpus-test material rather than
//! code constants.

pub mod language;
pub mod markup;

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use sf2_pak::{Layer, PakError, ProductMount};

use crate::layers::language_path;
use crate::plan::{Record, Value};
use crate::{Database, DbError, Decoded};

pub use language::{shipped, SpeechLanguage, TextLanguage};
pub use markup::{Line, Span};

/// The UI strings, keyed by name (`JourneyStone…`, `Map…`, `Loadscr…`).
pub const UI_CHUNK: u16 = 9003;
/// The dialog, outcry, cutscene and tutorial lines, keyed by script tag.
pub const DIALOG_CHUNK: u16 = 9050;

/// The 21 chunk ids every language file carries (`docs/spec/SF2-TEXT.md`, SF2-TEXT-FILES).
pub const TEXT_CHUNKS: [u16; 21] = [
    9003, 9018, 9035, 9036, 9037, 9039, 9040, 9041, 9042, 9043, 9044, 9045, 9046, 9047, 9048, 9050,
    9051, 9052, 9053, 9055, 9057,
];

/// The nineteen id-keyed language tables (`docs/spec/SF2-TEXT.md`, SF2-TEXT-DOMAIN).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TextTable {
    /// 9042, empty in every shipped layer.
    Empty,
    /// 9018: ability help and name, keyed by 9038's ids.
    Ability,
    /// 9035: building names of the campaign (9007 ids).
    NpcBuilding,
    /// 9036: building names and help of the skirmish game (9008 ids).
    RtsBuilding,
    /// 9037: building upgrade names and help, keyed by the upgrade id `>> 8`.
    BuildingUpgrade,
    /// 9039: equipment item names (9001 ids).
    EquipmentItem,
    /// 9040: miscellaneous item names (9034 ids).
    MiscItem,
    /// 9041: world object names ("Chest", "Door"; 9014 ids).
    Object,
    /// 9043: skill help and category (9027 ids). The skill's own name is 9027's string.
    Skill,
    /// 9044: spell help and name (9002 ids).
    Spell,
    /// 9045: hero and avatar names (9049 ids).
    Hero,
    /// 9046: campaign unit display names (9005 ids).
    NpcUnit,
    /// 9047: skirmish unit display names (9006 ids).
    RtsUnit,
    /// 9048: quest title, objective and description (9025 ids).
    Quest,
    /// 9051: generic item names (9030 ids).
    GenericItem,
    /// 9052: item prefix names (9031 ids), six forms per prefix.
    ItemPrefix,
    /// 9053: item suffix names (9032 ids).
    ItemSuffix,
    /// 9055: unit upgrade names and help (9054 ids).
    UnitUpgrade,
    /// 9057: item set names (9056 ids).
    ItemSet,
}

impl TextTable {
    /// Every table, in chunk order.
    pub const ALL: [Self; 19] = [
        Self::Empty,
        Self::Ability,
        Self::NpcBuilding,
        Self::RtsBuilding,
        Self::BuildingUpgrade,
        Self::EquipmentItem,
        Self::MiscItem,
        Self::Object,
        Self::Skill,
        Self::Spell,
        Self::Hero,
        Self::NpcUnit,
        Self::RtsUnit,
        Self::Quest,
        Self::GenericItem,
        Self::ItemPrefix,
        Self::ItemSuffix,
        Self::UnitUpgrade,
        Self::ItemSet,
    ];

    /// The chunk id the table lives in.
    pub fn chunk(self) -> u16 {
        match self {
            Self::Empty => 9042,
            Self::Ability => 9018,
            Self::NpcBuilding => 9035,
            Self::RtsBuilding => 9036,
            Self::BuildingUpgrade => 9037,
            Self::EquipmentItem => 9039,
            Self::MiscItem => 9040,
            Self::Object => 9041,
            Self::Skill => 9043,
            Self::Spell => 9044,
            Self::Hero => 9045,
            Self::NpcUnit => 9046,
            Self::RtsUnit => 9047,
            Self::Quest => 9048,
            Self::GenericItem => 9051,
            Self::ItemPrefix => 9052,
            Self::ItemSuffix => 9053,
            Self::UnitUpgrade => 9055,
            Self::ItemSet => 9057,
        }
    }

    /// The table an id-keyed chunk id names, `None` for the two string-keyed chunks.
    pub fn from_chunk(chunk: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.chunk() == chunk)
    }

    /// The wide-string column that holds the table's display name.
    ///
    /// `src: [data]` the shipped records (SF2-TEXT-DOMAIN): an item, unit, building or hero table
    /// keeps its name in the second wide string and an empty first one; a quest's title is the first
    /// of its three strings, and 9051/9052 put the name straight after their kind word.
    fn name_column(self) -> Option<usize> {
        match self {
            Self::Ability
            | Self::NpcBuilding
            | Self::RtsBuilding
            | Self::BuildingUpgrade
            | Self::EquipmentItem
            | Self::MiscItem
            | Self::Object
            | Self::Spell
            | Self::Hero
            | Self::NpcUnit
            | Self::RtsUnit
            | Self::ItemSuffix
            | Self::UnitUpgrade
            | Self::ItemSet => Some(1),
            Self::Quest | Self::GenericItem | Self::ItemPrefix => Some(0),
            Self::Skill | Self::Empty => None,
        }
    }

    /// The wide-string column that holds the table's help text.
    ///
    /// Only the tables SF2-TEXT-DOMAIN measures as `(description, name)` (or a skill's
    /// `(description, category)`) carry one; the six item/unit/object/hero/set tables leave their
    /// first string empty.
    fn help_column(self) -> Option<usize> {
        match self {
            Self::Ability
            | Self::RtsBuilding
            | Self::BuildingUpgrade
            | Self::Skill
            | Self::Spell
            | Self::UnitUpgrade => Some(0),
            _ => None,
        }
    }
}

/// One record of a language chunk: the wide strings it carries, in stream order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextRow {
    strings: Vec<String>,
}

impl TextRow {
    /// The wide strings, in the order the loader reads them.
    pub fn strings(&self) -> &[String] {
        &self.strings
    }

    /// One string by its column, if the record is that long.
    pub fn get(&self, column: usize) -> Option<&str> {
        self.strings.get(column).map(String::as_str)
    }

    /// The first string, which is the line of a 9050/9003 record.
    pub fn text(&self) -> Option<&str> {
        self.get(0)
    }
}

/// The rows of one id-keyed language table, keyed by the id they belong to.
///
/// A key can hold more than one row: `9052` carries six forms per item prefix (SF2-TEXT-DOMAIN) and
/// `9048` lists two of its 598 records under one quest id, so the rows are kept, not collapsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdRows {
    table: TextTable,
    rows: BTreeMap<u32, Vec<TextRow>>,
}

impl IdRows {
    fn new(table: TextTable) -> Self {
        Self {
            table,
            rows: BTreeMap::new(),
        }
    }

    /// The table this view is of.
    pub fn table(&self) -> TextTable {
        self.table
    }

    /// The number of ids the table lists.
    pub fn key_count(&self) -> usize {
        self.rows.len()
    }

    /// The number of records, over every id.
    pub fn record_count(&self) -> usize {
        self.rows.values().map(Vec::len).sum()
    }

    /// Every id, in ascending order.
    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.rows.keys().copied()
    }

    /// The rows one id holds (empty when the table does not list it).
    pub fn rows(&self, id: u32) -> &[TextRow] {
        self.rows.get(&id).map_or(&[], Vec::as_slice)
    }

    /// The first row of one id.
    pub fn first(&self, id: u32) -> Option<&TextRow> {
        self.rows.get(&id)?.first()
    }

    /// The display name of one id, from the table's name column.
    pub fn name(&self, id: u32) -> Option<&str> {
        self.first(id)?.get(self.table.name_column()?)
    }

    /// The help text of one id, from the table's help column.
    pub fn help(&self, id: u32) -> Option<&str> {
        self.first(id)?.get(self.table.help_column()?)
    }
}

/// A quest's three strings (`9048`): title, objective and description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestText<'a> {
    /// The quest's title (`Shadow Dance`).
    pub title: &'a str,
    /// The short objective line.
    pub objective: &'a str,
    /// The long description.
    pub description: &'a str,
}

/// A file of one layer that did not yield its records, with the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// The layer whose language file it is.
    pub layer: Layer,
    /// The chunk id.
    pub chunk: u16,
    /// Why the chunk has no rows.
    pub reason: String,
}

/// A product's text: the mounted language files, merged in slot order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texts {
    language: TextLanguage,
    layers: Vec<Layer>,
    strings: BTreeMap<u16, BTreeMap<String, Vec<TextRow>>>,
    ids: BTreeMap<TextTable, IdRows>,
    skipped: Vec<Skipped>,
}

impl Texts {
    /// An empty view for a language; [`Self::add_layer`] fills it.
    pub fn empty(language: TextLanguage) -> Self {
        Self {
            language,
            layers: Vec::new(),
            strings: BTreeMap::new(),
            ids: BTreeMap::new(),
            skipped: Vec::new(),
        }
    }

    /// Mount `<layer>/data/<language>.cff` for every layer of the product, in slot order, beside the
    /// layer's `GameData.cff`. A layer without that file is skipped, exactly as a missing database is
    /// (SF2-TEXT-MOUNT, `src: 0x00717820`).
    pub fn from_mount(mount: &ProductMount, language: TextLanguage) -> Result<Self, TextError> {
        let mut texts = Self::empty(language.clone());
        for layer in mount.layers() {
            let path = language_path(*layer, language.as_str());
            if !mount.contains(&path) {
                continue;
            }
            let bytes = mount.read(&path).map_err(TextError::Pak)?;
            let database = Database::from_bytes(&bytes).map_err(|source| TextError::Db {
                layer: *layer,
                source,
            })?;
            texts.add_layer(*layer, &database);
        }
        Ok(texts)
    }

    /// Merge one layer's language database into the view.
    ///
    /// A later layer's record replaces an earlier one's under the same key — the rule the layer stack
    /// applies to every id-keyed table (SF2-PRODUCTS-STACK). The shipped text never exercises it:
    /// Gold `base` and `addon1` share no key in any of the 21 chunks (SF2-TEXT-LAYER). Two records
    /// that share a key **inside one layer** are both kept ([`IdRows::rows`]).
    pub fn add_layer(&mut self, layer: Layer, database: &Database) {
        self.layers.push(layer);
        for id in TEXT_CHUNKS {
            let records = match language_records(database, id) {
                Ok(records) => records,
                Err(reason) => {
                    self.skipped.push(Skipped {
                        layer,
                        chunk: id,
                        reason,
                    });
                    continue;
                }
            };
            if id == DIALOG_CHUNK || id == UI_CHUNK {
                let mut rows: BTreeMap<String, Vec<TextRow>> = BTreeMap::new();
                for record in records.iter() {
                    let (Some(key), Some(row)) = (string_key(record), text_row(record)) else {
                        continue;
                    };
                    rows.entry(key).or_default().push(row);
                }
                self.strings.entry(id).or_default().extend(rows);
            } else if let Some(table) = TextTable::from_chunk(id) {
                let mut rows: BTreeMap<u32, Vec<TextRow>> = BTreeMap::new();
                for record in records.iter() {
                    let (Some(key), Some(row)) = (id_key(record), text_row(record)) else {
                        continue;
                    };
                    rows.entry(key).or_default().push(row);
                }
                let table_rows = self.ids.entry(table).or_insert_with(|| IdRows::new(table));
                for (key, rows) in rows {
                    table_rows.rows.insert(key, rows);
                }
            }
        }
    }

    /// The text language this view was mounted for.
    pub fn language(&self) -> &TextLanguage {
        &self.language
    }

    /// The layers whose language file was mounted, in slot order.
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// The chunks that yielded no rows, with the reason (a shipped file has none).
    pub fn skipped(&self) -> &[Skipped] {
        &self.skipped
    }

    /// Whether no row at all was read (a matrix without a language file).
    pub fn is_empty(&self) -> bool {
        self.strings.values().all(BTreeMap::is_empty)
            && self.ids.values().all(|t| t.key_count() == 0)
    }

    /// A string-keyed chunk (`9003` or `9050`), when it was mounted.
    pub fn string_table(&self, chunk: u16) -> Option<&BTreeMap<String, Vec<TextRow>>> {
        self.strings.get(&chunk)
    }

    /// The dialog, outcry, cutscene or tutorial line of a script tag.
    ///
    /// The lookup is exact: a key is a byte string and the engine compares bytes
    /// (SF2-TEXT-TAG, `src: 0x006f3160`), so a tag with another case or a trailing space is a miss.
    pub fn dialog(&self, tag: &str) -> Option<&str> {
        self.strings.get(&DIALOG_CHUNK)?.get(tag)?.first()?.text()
    }

    /// Whether the dialog table lists a tag (the soft twin of [`Self::dialog`],
    /// `src: 0x006f30e0`).
    pub fn has_dialog(&self, tag: &str) -> bool {
        self.dialog(tag).is_some()
    }

    /// A dialog line as displayed: its `9050` text when the tag is present, else the miss rule
    /// `[<tag>] <the script's own text>` (`src: 0x006428e0`, SF2-TEXT-TAG).
    pub fn dialog_or(&self, tag: &str, script_text: &str) -> String {
        match self.dialog(tag) {
            Some(text) => text.to_string(),
            None => format!("[{tag}] {script_text}"),
        }
    }

    /// A UI string (`9003`), keyed by its name.
    pub fn ui(&self, key: &str) -> Option<&str> {
        self.strings.get(&UI_CHUNK)?.get(key)?.first()?.text()
    }

    /// Whether the UI table lists a key.
    pub fn has_ui(&self, key: &str) -> bool {
        self.ui(key).is_some()
    }

    /// The number of dialog tags (`0` when the file was not mounted).
    pub fn dialog_count(&self) -> usize {
        self.strings.get(&DIALOG_CHUNK).map_or(0, BTreeMap::len)
    }

    /// The number of dialog records over every tag.
    pub fn dialog_record_count(&self) -> usize {
        self.strings
            .get(&DIALOG_CHUNK)
            .map_or(0, |rows| rows.values().map(Vec::len).sum())
    }

    /// The number of UI keys.
    pub fn ui_count(&self) -> usize {
        self.strings.get(&UI_CHUNK).map_or(0, BTreeMap::len)
    }

    /// Every dialog tag, in ascending order.
    pub fn dialog_tags(&self) -> impl Iterator<Item = &str> + '_ {
        self.strings
            .get(&DIALOG_CHUNK)
            .into_iter()
            .flat_map(|rows| rows.keys().map(String::as_str))
    }

    /// Every UI key, in ascending order.
    pub fn ui_keys(&self) -> impl Iterator<Item = &str> + '_ {
        self.strings
            .get(&UI_CHUNK)
            .into_iter()
            .flat_map(|rows| rows.keys().map(String::as_str))
    }

    /// One of the nineteen id-keyed tables.
    pub fn table(&self, table: TextTable) -> Option<&IdRows> {
        self.ids.get(&table)
    }

    /// The display name of one id in a table.
    pub fn name(&self, table: TextTable, id: u32) -> Option<&str> {
        self.table(table)?.name(id)
    }

    /// A campaign unit's display name (`9046`; SF2-TEXT-NAME).
    pub fn npc_unit_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::NpcUnit, id)
    }

    /// A skirmish unit's display name (`9047`; SF2-TEXT-NAME).
    pub fn rts_unit_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::RtsUnit, id)
    }

    /// A unit's display name: `9046` for the campaign, `9047` for the skirmish game.
    ///
    /// A unit id is listed by one of the two tables; this asks the campaign table first and falls
    /// back to the skirmish one, never to `GameData.cff`'s editor name (SF2-TEXT-NAME).
    pub fn unit_name(&self, id: u32) -> Option<&str> {
        self.npc_unit_name(id).or_else(|| self.rts_unit_name(id))
    }

    /// A hero's or avatar's display name (`9045`).
    pub fn hero_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::Hero, id)
    }

    /// An equipment item's name (`9039`, keyed by a 9001 id).
    pub fn item_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::EquipmentItem, id)
    }

    /// A miscellaneous item's name (`9040`, keyed by a 9034 id).
    pub fn misc_item_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::MiscItem, id)
    }

    /// A generic item base name (`9051`, keyed by a 9030 id).
    pub fn generic_item_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::GenericItem, id)
    }

    /// An item prefix ("Regular", "Balanced"; `9052`). English repeats the six forms, so the first
    /// one answers.
    pub fn item_prefix_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::ItemPrefix, id)
    }

    /// An item suffix ("of the Flame"; `9053`).
    pub fn item_suffix_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::ItemSuffix, id)
    }

    /// An item set's name (`9057`).
    pub fn item_set_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::ItemSet, id)
    }

    /// A spell's name (`9044`).
    pub fn spell_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::Spell, id)
    }

    /// A spell's help text (`9044`, the `%N%` templates live here).
    pub fn spell_help(&self, id: u32) -> Option<&str> {
        self.table(TextTable::Spell)?.help(id)
    }

    /// A skill's help text (`9043`). The skill's own name is `GameData.cff`'s 9027 string.
    pub fn skill_help(&self, id: u32) -> Option<&str> {
        self.table(TextTable::Skill)?.help(id)
    }

    /// A skill's category ("Combat", "Black Magic"; `9043`'s second string).
    pub fn skill_category(&self, id: u32) -> Option<&str> {
        self.table(TextTable::Skill)?.first(id)?.get(1)
    }

    /// An ability's name (`9018`, keyed by a 9038 id).
    pub fn ability_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::Ability, id)
    }

    /// An ability's help text (`9018`).
    pub fn ability_help(&self, id: u32) -> Option<&str> {
        self.table(TextTable::Ability)?.help(id)
    }

    /// A building's name: `9036` (skirmish) or `9035` (campaign), whichever lists the id.
    pub fn building_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::RtsBuilding, id)
            .or_else(|| self.name(TextTable::NpcBuilding, id))
    }

    /// A building's help text (`9036`; `9035` carries names only).
    pub fn building_help(&self, id: u32) -> Option<&str> {
        self.table(TextTable::RtsBuilding)?.help(id)
    }

    /// A building upgrade's name (`9037`, keyed by the upgrade id `>> 8`).
    pub fn building_upgrade_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::BuildingUpgrade, id)
    }

    /// A building upgrade's help text (`9037`).
    pub fn building_upgrade_help(&self, id: u32) -> Option<&str> {
        self.table(TextTable::BuildingUpgrade)?.help(id)
    }

    /// A unit upgrade's name (`9055`, keyed by a 9054 id).
    pub fn unit_upgrade_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::UnitUpgrade, id)
    }

    /// A unit upgrade's help text (`9055`).
    pub fn unit_upgrade_help(&self, id: u32) -> Option<&str> {
        self.table(TextTable::UnitUpgrade)?.help(id)
    }

    /// A world object's name ("Chest", "Door"; `9041`, keyed by a 9014 id).
    pub fn object_name(&self, id: u32) -> Option<&str> {
        self.name(TextTable::Object, id)
    }

    /// A quest's title, objective and description (`9048`, keyed by a 9025 id; SF2-TEXT-QUEST).
    pub fn quest_text(&self, id: u32) -> Option<QuestText<'_>> {
        let row = self.table(TextTable::Quest)?.first(id)?;
        Some(QuestText {
            title: row.get(0)?,
            objective: row.get(1)?,
            description: row.get(2)?,
        })
    }
}

/// The records of one language chunk. `crate::plan` lists all twenty-one language chunks now; a
/// chunk that kept its bytes is refused with the plan's own reason.
fn language_records(database: &Database, chunk: u16) -> Result<&[Record], String> {
    let Some(stored) = database.chunk(chunk) else {
        return Err("the language file carries no such chunk".to_string());
    };
    if let Some(records) = stored.records() {
        return Ok(records);
    }
    Err(match stored.decoded() {
        Decoded::Preserved { reason } => reason.clone(),
        Decoded::Records(_) => "the chunk decoded without records".to_string(),
    })
}

/// The id a record is keyed by: its first `u32`.
fn id_key(record: &Record) -> Option<u32> {
    record.fields.iter().find_map(|value| match value {
        Value::U32(id) => Some(*id),
        _ => None,
    })
}

/// The name a record of `9003` or `9050` is keyed by: its narrow string.
fn string_key(record: &Record) -> Option<String> {
    record.fields.iter().find_map(|value| match value {
        Value::Str(key) => Some(key.clone()),
        _ => None,
    })
}

/// The wide strings of one record, in stream order; `None` for a record without one.
fn text_row(record: &Record) -> Option<TextRow> {
    let strings: Vec<String> = record
        .fields
        .iter()
        .filter_map(|value| match value {
            Value::WStr(text) => Some(text.clone()),
            _ => None,
        })
        .collect();
    (!strings.is_empty()).then_some(TextRow { strings })
}

/// Every way mounting the text of a product can fail.
#[derive(Debug)]
pub enum TextError {
    /// The layer's language file could not be read.
    Pak(PakError),
    /// The layer's language file is not a ChunkFile v3 database.
    Db {
        /// The layer whose file it is.
        layer: Layer,
        /// What the container walk or the record stream refused.
        source: DbError,
    },
}

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pak(error) => write!(f, "{error}"),
            Self::Db { layer, source } => {
                write!(f, "{}/data/<language>.cff: {source}", layer.name())
            }
        }
    }
}

impl Error for TextError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Pak(error) => Some(error),
            Self::Db { source, .. } => Some(source),
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// A ChunkFile v3 image of one language-file payload per chunk.
    fn image(chunks: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&sf_io::chunkfile::MAGIC.to_le_bytes());
        out.extend_from_slice(&crate::DATABASE_CONTAINER_VERSION.to_le_bytes());
        out.extend_from_slice(&[0u8; 12]);
        for (id, data) in chunks {
            out.extend_from_slice(&u32::from(*id).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    fn narrow(text: &str) -> Vec<u8> {
        let mut out = (text.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(text.as_bytes());
        out
    }

    fn wide(text: &str) -> Vec<u8> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut out = (units.len() as u32).to_le_bytes().to_vec();
        for unit in units {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }

    /// A `9003`/`9050` payload: version 1, key, text.
    fn line_payload(rows: &[(&str, &str)]) -> Vec<u8> {
        let mut data = (rows.len() as u32).to_le_bytes().to_vec();
        for (key, text) in rows {
            data.push(1);
            data.extend(narrow(key));
            data.extend(wide(text));
        }
        data
    }

    /// An id-keyed payload: key, then `strings` wide strings.
    fn id_payload(rows: &[(u32, &[&str])]) -> Vec<u8> {
        let mut data = (rows.len() as u32).to_le_bytes().to_vec();
        for (key, strings) in rows {
            data.extend_from_slice(&key.to_le_bytes());
            for text in *strings {
                data.extend(wide(text));
            }
        }
        data
    }

    /// One chunk of a synthetic language file: its id and its payload.
    type Chunks = Vec<(u16, Vec<u8>)>;
    /// One layer of a synthetic mount.
    type LayerChunks = (Layer, Chunks);

    fn texts(layers: &[LayerChunks]) -> Texts {
        let padded: Vec<LayerChunks> = layers
            .iter()
            .map(|(layer, chunks)| {
                let mut all = chunks.clone();
                for id in TEXT_CHUNKS {
                    if !all.iter().any(|(have, _)| *have == id) {
                        all.push((id, 0u32.to_le_bytes().to_vec()));
                    }
                }
                (*layer, all)
            })
            .collect();
        texts_raw(&padded)
    }

    fn texts_raw(layers: &[LayerChunks]) -> Texts {
        let mut out = Texts::empty(TextLanguage::english());
        for (layer, chunks) in layers {
            let database = Database::from_bytes(&image(chunks)).unwrap();
            out.add_layer(*layer, &database);
        }
        out
    }

    #[test]
    fn a_tag_resolves_exactly_and_a_miss_shows_the_script_text() {
        let texts = texts(&[(
            Layer::Base,
            vec![(
                9050,
                line_payload(&[("P301_DLG_EINAR_002", "<no>I am sorry.")]),
            )],
        )]);
        assert_eq!(texts.dialog("P301_DLG_EINAR_002"), Some("<no>I am sorry."));
        assert!(texts.has_dialog("P301_DLG_EINAR_002"));
        assert!(
            !texts.has_dialog("p301_dlg_einar_002"),
            "a key is compared byte for byte"
        );
        assert_eq!(
            texts.dialog_or("P301_DLG_EINAR_002", "German"),
            "<no>I am sorry."
        );
        assert_eq!(
            texts.dialog_or("P300_DLG_JANDRIM_020", "Ich verstehe nicht."),
            "[P300_DLG_JANDRIM_020] Ich verstehe nicht."
        );
    }

    #[test]
    fn a_later_layer_replaces_a_key_and_one_layers_duplicates_are_kept() {
        let texts = texts(&[
            (
                Layer::Base,
                vec![
                    (
                        9003,
                        line_payload(&[("MapCrystalForest", "The Crystal Forest"), ("Old", "old")]),
                    ),
                    (9048, id_payload(&[(23, &["Title", "Short", "Long"])])),
                ],
            ),
            (
                Layer::Addon1,
                vec![
                    (9003, line_payload(&[("Old", "new")])),
                    (
                        9048,
                        id_payload(&[
                            (24, &["Second", "Short", "Long"]),
                            (24, &["Second again", "Short", "Long"]),
                        ]),
                    ),
                ],
            ),
        ]);
        assert_eq!(texts.ui("Old"), Some("new"));
        assert_eq!(texts.ui("MapCrystalForest"), Some("The Crystal Forest"));
        let quests = texts.table(TextTable::Quest).unwrap();
        assert_eq!(quests.key_count(), 2);
        assert_eq!(quests.record_count(), 3);
        assert_eq!(quests.rows(24).len(), 2);
        assert_eq!(texts.quest_text(23).unwrap().title, "Title");
        assert_eq!(texts.quest_text(24).unwrap().title, "Second");
        assert_eq!(texts.layers(), [Layer::Base, Layer::Addon1]);
    }

    #[test]
    fn the_named_views_read_the_column_their_table_carries() {
        let texts = texts(&[(
            Layer::Base,
            vec![
                (9046, id_payload(&[(77, &["", "Brown Bear"])])),
                (9047, id_payload(&[(69, &["", "Craftsman"])])),
                (9045, id_payload(&[(10, &["", "Mordecay"])])),
                (9044, id_payload(&[(2, &["Heals for %9%.", "Healing"])])),
                (9043, id_payload(&[(6, &["Uses staffs.", "Combat", ""])])),
                (9018, id_payload(&[(42, &["", "Slow Movement"])])),
                (
                    9048,
                    id_payload(&[(15, &["Shadow Dance", "Go home.", "It was peaceful."])]),
                ),
            ],
        )]);
        assert_eq!(texts.unit_name(77), Some("Brown Bear"));
        assert_eq!(texts.unit_name(69), Some("Craftsman"));
        assert_eq!(texts.hero_name(10), Some("Mordecay"));
        assert_eq!(texts.spell_name(2), Some("Healing"));
        assert_eq!(texts.spell_help(2), Some("Heals for %9%."));
        assert_eq!(texts.skill_category(6), Some("Combat"));
        assert_eq!(texts.skill_help(6), Some("Uses staffs."));
        assert_eq!(texts.ability_name(42), Some("Slow Movement"));
        let quest = texts.quest_text(15).unwrap();
        assert_eq!(
            (quest.title, quest.objective, quest.description),
            ("Shadow Dance", "Go home.", "It was peaceful.")
        );
        assert_eq!(texts.unit_name(9999), None);
    }

    #[test]
    fn a_record_that_is_short_or_missing_answers_none() {
        let texts = texts(&[(
            Layer::Base,
            vec![
                (9044, id_payload(&[(2, &["", ""])])),
                (9050, line_payload(&[("EMPTY", "")])),
            ],
        )]);
        assert_eq!(texts.spell_name(2), Some(""), "an empty string is a value");
        assert_eq!(texts.quest_text(2), None, "9044 is not the quest table");
        assert_eq!(texts.dialog("EMPTY"), Some(""));
        assert_eq!(texts.dialog("NONE"), None);
    }

    #[test]
    fn a_language_file_without_a_chunk_records_the_reason() {
        let texts = texts_raw(&[(Layer::Base, vec![(9050, line_payload(&[("A", "a")]))])]);
        assert_eq!(texts.skipped().len(), TEXT_CHUNKS.len() - 1);
        assert!(texts.skipped().iter().all(|s| s.layer == Layer::Base));
        assert!(texts.skipped().iter().any(|s| s.chunk == 9042));
        assert_eq!(texts.dialog("A"), Some("a"));
    }
}
