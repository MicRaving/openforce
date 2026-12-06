// SPDX-License-Identifier: GPL-3.0-or-later
//! The faction table: the six selectable factions, the campaign roster and the neutral rosters.
//!
//! A faction is a **class string** on the RTS unit rows (chunk 9006) and building rows (9008) of the
//! database; this module is the static table of what the class strings mean (which layer
//! introduces the faction, whether skirmish and co-op may offer it, which strings name it) and the
//! [`Rosters`] that group a [`LayerStack`]'s rows by that class (`docs/spec/SF2-PRODUCTS.md`,
//! SF2-PRODUCTS-FACTIONS).
//!
//! ```
//! use sf2_data::factions::{Faction, FACTIONS};
//! use sf2_pak::Layer;
//! let shaikan = Faction::Shaikan.info();
//! assert_eq!(shaikan.introduced, Layer::Addon1);
//! assert!(shaikan.selectable);
//! assert_eq!(FACTIONS.iter().filter(|f| f.selectable).count(), 6);
//! ```

use std::collections::BTreeMap;

use sf2_pak::Layer;

use crate::layers::LayerStack;
use crate::plan::{Record, Value};

/// A roster of the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Faction {
    /// Realm (humans).
    Realm,
    /// Clans (dwarves, orcs, trolls).
    Clan,
    /// Pact (dark elves).
    Pact,
    /// Undead.
    Undead,
    /// Shaikan (Dragon Storm).
    Shaikan,
    /// Demonic, shown as "Nameless" (Faith in Destiny).
    Demonic,
    /// Bharatvanshi: campaign-only roster of Faith in Destiny.
    Bharatvanshi,
    /// The Beast roster of the base table (not selectable).
    Beast,
    /// The Demon roster of the base table (not selectable).
    Demon,
}

/// Whether a lobby may offer a faction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offered {
    /// A string or list of the exe offers it.
    Yes,
    /// Nothing offers it.
    No,
    /// The product's code decides and is not readable (the Faith in Destiny and Demons of the Past
    /// game executables keep `.text` encrypted).
    Unverified,
}

/// One row of the faction table.
#[derive(Debug, Clone, Copy)]
pub struct FactionInfo {
    /// Which faction.
    pub faction: Faction,
    /// The name a menu shows.
    pub name: &'static str,
    /// The class string of its 9006 unit rows and 9008 building rows.
    pub class: &'static str,
    /// The layer that introduces it.
    pub introduced: Layer,
    /// One of the six factions a player picks.
    pub selectable: bool,
    /// Only campaigns use it.
    pub campaign_only: bool,
    /// Whether skirmish and player-versus-player lobbies offer it.
    pub skirmish: Offered,
    /// Whether the co-op lobby offers it.
    pub coop: Offered,
    /// The exe's faction key (`PGFraction...`).
    pub lang_key: Option<&'static str>,
    /// The co-op lobby button name (`pg_menu_coop_*_drop_fraction_<this>_btn`).
    pub coop_button: Option<&'static str>,
    /// The computer player's unit list, `<layer>/data/AI/<file>`.
    pub ai_units: Option<&'static str>,
}

/// The table. src: SF2-PRODUCTS-FACTIONS.
///
/// - class strings: `[data]` the 5th string of every 9006 row and the 3rd string of the 9008 share
///   (`sf2addons\factions.py`); `Realm Clans Pact Undead Beast Demon` in the base, `Shaikan` in
///   addon1, `Demonic` and `Bharatvanshi` in addon2.
/// - `lang_key`: `PGFractionClan/Pact/Realm/Shaikan/Undead` at 0x00b52360..0x00b523a8 [data Gold
///   exe]; `PGFractionDemonic` in the Faith in Destiny and Demons of the Past exes.
/// - skirmish: `PGFractionUndead` has one reference, 0x005a6160, the list that every faction
///   string shares; the other list (0x005c25b0) lacks Undead [xref of the Gold string index].
/// - coop: the buttons are `shaikan clan pact realm` (addon1/addon2/addon3 pages, plus `demon`
///   from addon2 on): no Undead button [data FiD and DotP exes].
/// - ai units: `base\data\ai\{beast,clan,pact,realm,undead}units.xml`,
///   `addon1\data\ai\shaikanunits.xml`, `addon2\data\ai\demonicunits.xml` [data].
pub const FACTIONS: [FactionInfo; 9] = [
    FactionInfo {
        faction: Faction::Realm,
        name: "Realm",
        class: "Realm",
        introduced: Layer::Base,
        selectable: true,
        campaign_only: false,
        skirmish: Offered::Yes,
        coop: Offered::Yes,
        lang_key: Some("PGFractionRealm"),
        coop_button: Some("realm"),
        ai_units: Some("base/data/AI/RealmUnits.xml"),
    },
    FactionInfo {
        faction: Faction::Clan,
        name: "Clans",
        class: "Clans",
        introduced: Layer::Base,
        selectable: true,
        campaign_only: false,
        skirmish: Offered::Yes,
        coop: Offered::Yes,
        lang_key: Some("PGFractionClan"),
        coop_button: Some("clan"),
        ai_units: Some("base/data/AI/ClanUnits.xml"),
    },
    FactionInfo {
        faction: Faction::Pact,
        name: "Pact",
        class: "Pact",
        introduced: Layer::Base,
        selectable: true,
        campaign_only: false,
        skirmish: Offered::Yes,
        coop: Offered::Yes,
        lang_key: Some("PGFractionPact"),
        coop_button: Some("pact"),
        ai_units: Some("base/data/AI/PactUnits.xml"),
    },
    FactionInfo {
        faction: Faction::Undead,
        name: "Undead",
        class: "Undead",
        introduced: Layer::Base,
        selectable: true,
        campaign_only: false,
        skirmish: Offered::Yes,
        coop: Offered::No,
        lang_key: Some("PGFractionUndead"),
        coop_button: None,
        ai_units: Some("base/data/AI/UndeadUnits.xml"),
    },
    FactionInfo {
        faction: Faction::Shaikan,
        name: "Shaikan",
        class: "Shaikan",
        introduced: Layer::Addon1,
        selectable: true,
        campaign_only: false,
        skirmish: Offered::Yes,
        coop: Offered::Yes,
        lang_key: Some("PGFractionShaikan"),
        coop_button: Some("shaikan"),
        ai_units: Some("addon1/data/AI/ShaikanUnits.xml"),
    },
    FactionInfo {
        faction: Faction::Demonic,
        name: "Nameless",
        class: "Demonic",
        introduced: Layer::Addon2,
        selectable: true,
        campaign_only: false,
        skirmish: Offered::Unverified,
        coop: Offered::Yes,
        lang_key: Some("PGFractionDemonic"),
        coop_button: Some("demon"),
        ai_units: Some("addon2/data/AI/DemonicUnits.xml"),
    },
    FactionInfo {
        faction: Faction::Bharatvanshi,
        name: "Bharatvanshi",
        class: "Bharatvanshi",
        introduced: Layer::Addon2,
        selectable: false,
        campaign_only: true,
        skirmish: Offered::No,
        coop: Offered::No,
        lang_key: None,
        coop_button: None,
        ai_units: None,
    },
    FactionInfo {
        faction: Faction::Beast,
        name: "Beast",
        class: "Beast",
        introduced: Layer::Base,
        selectable: false,
        campaign_only: false,
        skirmish: Offered::No,
        coop: Offered::No,
        lang_key: None,
        coop_button: None,
        ai_units: Some("base/data/AI/BeastUnits.xml"),
    },
    FactionInfo {
        faction: Faction::Demon,
        name: "Demon",
        class: "Demon",
        introduced: Layer::Base,
        selectable: false,
        campaign_only: false,
        skirmish: Offered::No,
        coop: Offered::No,
        lang_key: None,
        coop_button: None,
        ai_units: None,
    },
];

impl Faction {
    /// Every faction, in table order.
    pub const ALL: [Faction; 9] = [
        Faction::Realm,
        Faction::Clan,
        Faction::Pact,
        Faction::Undead,
        Faction::Shaikan,
        Faction::Demonic,
        Faction::Bharatvanshi,
        Faction::Beast,
        Faction::Demon,
    ];

    /// The table row.
    pub fn info(self) -> &'static FactionInfo {
        match self {
            Faction::Realm => &FACTIONS[0],
            Faction::Clan => &FACTIONS[1],
            Faction::Pact => &FACTIONS[2],
            Faction::Undead => &FACTIONS[3],
            Faction::Shaikan => &FACTIONS[4],
            Faction::Demonic => &FACTIONS[5],
            Faction::Bharatvanshi => &FACTIONS[6],
            Faction::Beast => &FACTIONS[7],
            Faction::Demon => &FACTIONS[8],
        }
    }

    /// The faction a class string names (`"Clans"` -> [`Faction::Clan`]).
    pub fn from_class(class: &str) -> Option<Faction> {
        FACTIONS
            .iter()
            .find(|f| f.class == class)
            .map(|f| f.faction)
    }

    /// The factions a player may pick, in table order.
    pub fn selectable() -> impl Iterator<Item = Faction> {
        FACTIONS.iter().filter(|f| f.selectable).map(|f| f.faction)
    }

    /// The factions the co-op lobby offers.
    pub fn coop() -> impl Iterator<Item = Faction> {
        FACTIONS
            .iter()
            .filter(|f| f.coop == Offered::Yes)
            .map(|f| f.faction)
    }
}

/// What a roster row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// A 9006 unit row.
    Unit,
    /// A 9008 building row.
    Building,
}

/// One unit or building row, as the roster sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterRow {
    /// Unit or building.
    pub kind: RowKind,
    /// The record id in 9006 / 9008.
    pub id: u32,
    /// The row's display name.
    pub name: String,
    /// The class string as the data spells it.
    pub class: String,
    /// The race id the row carries (0-52).
    pub race: u32,
    /// The layer that introduced the row.
    pub introduced: Layer,
}

/// The rows of a unit/building class, one faction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Roster {
    /// RTS units (chunk 9006), in id order.
    pub units: Vec<RosterRow>,
    /// Buildings (chunk 9008), in id order.
    pub buildings: Vec<RosterRow>,
}

impl Roster {
    /// Unit rows introduced by `layer`.
    pub fn units_from(&self, layer: Layer) -> usize {
        self.units.iter().filter(|r| r.introduced == layer).count()
    }

    /// Building rows introduced by `layer`.
    pub fn buildings_from(&self, layer: Layer) -> usize {
        self.buildings
            .iter()
            .filter(|r| r.introduced == layer)
            .count()
    }
}

/// Every roster of a stack (or of the survival namespace).
#[derive(Debug, Clone, Default)]
pub struct Rosters {
    by_faction: BTreeMap<Faction, Roster>,
    /// Rows whose class names no faction: `!DO NOT PLACE`, `PlaceHolder`, `LOGI`, the empty class.
    pub unplaced: Vec<RosterRow>,
}

fn number(value: &Value) -> Option<u32> {
    match value {
        Value::U8(v) => Some(u32::from(*v)),
        Value::U16(v) => Some(u32::from(*v)),
        Value::U32(v) => Some(*v),
        _ => None,
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Str(s) => Some(s.clone()),
        _ => None,
    }
}

/// The unit head: id at 0, race at 7, display name at 15, class at 17 (SF2-DB-UNITLAYOUT).
fn unit_row(record: &Record, introduced: Layer) -> Option<RosterRow> {
    let Value::Group(head) = record.fields.first()? else {
        return None;
    };
    Some(RosterRow {
        kind: RowKind::Unit,
        id: number(head.first()?)?,
        name: text(head.get(15))?,
        class: text(head.get(17))?,
        race: number(head.get(7)?)?,
        introduced,
    })
}

/// The building share: version at 0, id at 1, race at 2, name at 10, class at 12 (`Op::BuildingBase`).
fn building_row(record: &Record, introduced: Layer) -> Option<RosterRow> {
    let Value::Group(share) = record.fields.first()? else {
        return None;
    };
    Some(RosterRow {
        kind: RowKind::Building,
        id: number(share.get(1)?)?,
        name: text(share.get(10))?,
        class: text(share.get(12))?,
        race: number(share.get(2)?)?,
        introduced,
    })
}

impl Rosters {
    fn add(&mut self, row: RosterRow) {
        match Faction::from_class(&row.class) {
            Some(faction) => {
                let roster = self.by_faction.entry(faction).or_default();
                match row.kind {
                    RowKind::Unit => roster.units.push(row),
                    RowKind::Building => roster.buildings.push(row),
                }
            }
            None => self.unplaced.push(row),
        }
    }

    /// Group a stack's unit and building rows by class.
    pub fn build(stack: &LayerStack) -> Self {
        let mut rosters = Self::default();
        for resolved in stack.iter_chunk(9006) {
            if let Some(row) = unit_row(resolved.record, resolved.introduced) {
                rosters.add(row);
            }
        }
        for resolved in stack.iter_chunk(9008) {
            if let Some(row) = building_row(resolved.record, resolved.introduced) {
                rosters.add(row);
            }
        }
        rosters
    }

    /// Group the rows of `Survival.cff` (units only; the file carries no buildings), all introduced
    /// by `Layer::Addon3`.
    pub fn build_survival(stack: &LayerStack) -> Option<Self> {
        let database = stack.survival()?;
        let mut rosters = Self::default();
        let mut rows: Vec<RosterRow> = database
            .records(9006)
            .unwrap_or_default()
            .iter()
            .filter_map(|r| unit_row(r, Layer::Addon3))
            .collect();
        rows.sort_by_key(|r| r.id);
        for row in rows {
            rosters.add(row);
        }
        Some(rosters)
    }

    /// One faction's rows.
    pub fn get(&self, faction: Faction) -> Option<&Roster> {
        self.by_faction.get(&faction)
    }

    /// Unit rows of a faction (0 when it has none).
    pub fn unit_count(&self, faction: Faction) -> usize {
        self.get(faction).map_or(0, |r| r.units.len())
    }

    /// Building rows of a faction.
    pub fn building_count(&self, faction: Faction) -> usize {
        self.get(faction).map_or(0, |r| r.buildings.len())
    }

    /// Every distinct race id the rows of a faction carry, ascending.
    pub fn races(&self, faction: Faction) -> Vec<u32> {
        let mut races: Vec<u32> = self
            .get(faction)
            .into_iter()
            .flat_map(|r| r.units.iter().chain(r.buildings.iter()))
            .map(|row| row.race)
            .collect();
        races.sort_unstable();
        races.dedup();
        races
    }
}

/// One race of chunk 9004, with the layer that introduced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Race {
    /// The race id (`u8`, 0-52 in the shipped data).
    pub id: u32,
    /// The layer that listed it first.
    pub introduced: Layer,
}

/// The race table of a stack: 39 races in the base, +3 (ids 50-52) from addon2.
pub fn races(stack: &LayerStack) -> Vec<Race> {
    stack
        .iter_chunk(9004)
        .map(|r| Race {
            id: r.id,
            introduced: r.introduced,
        })
        .collect()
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

    #[test]
    fn the_table_has_six_selectable_factions_and_three_rosters_beside_them() {
        assert_eq!(FACTIONS.len(), 9);
        let selectable: Vec<_> = Faction::selectable().collect();
        assert_eq!(
            selectable,
            [
                Faction::Realm,
                Faction::Clan,
                Faction::Pact,
                Faction::Undead,
                Faction::Shaikan,
                Faction::Demonic
            ]
        );
        for faction in Faction::ALL {
            assert_eq!(faction.info().faction, faction);
            assert_eq!(Faction::from_class(faction.info().class), Some(faction));
        }
        assert!(Faction::Bharatvanshi.info().campaign_only);
        assert!(!Faction::Beast.info().selectable && !Faction::Demon.info().selectable);
    }

    #[test]
    fn undead_is_not_in_coop_and_the_add_on_factions_come_from_their_layers() {
        let coop: Vec<_> = Faction::coop().collect();
        assert_eq!(
            coop,
            [
                Faction::Realm,
                Faction::Clan,
                Faction::Pact,
                Faction::Shaikan,
                Faction::Demonic
            ]
        );
        assert_eq!(Faction::Shaikan.info().introduced, Layer::Addon1);
        assert_eq!(Faction::Demonic.info().introduced, Layer::Addon2);
        assert_eq!(Faction::Demonic.info().name, "Nameless");
        assert_eq!(Faction::Bharatvanshi.info().introduced, Layer::Addon2);
    }

    #[test]
    fn unit_and_building_rows_are_read_by_their_fixed_positions() {
        let mut head = vec![Value::U32(70), Value::U32(2), Value::U8(1)];
        head.extend([
            Value::U16(150),
            Value::U16(150),
            Value::U16(5),
            Value::U32(1_065_353_216),
            Value::U8(1),
        ]);
        head.extend([
            Value::U8(12),
            Value::U16(2),
            Value::U16(1),
            Value::U16(600),
            Value::U16(60),
        ]);
        // Indices 13..: figure, sound, name, icon, class, "", description.
        for s in [
            "fig",
            "snd",
            "Realm Crossbowman",
            "icon",
            "Realm",
            "",
            "desc",
        ] {
            head.push(Value::Str(s.to_string()));
        }
        let record = Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields: vec![Value::Group(head)],
        };
        let row = unit_row(&record, Layer::Base).unwrap();
        assert_eq!((row.id, row.race, row.class.as_str()), (70, 1, "Realm"));
        assert_eq!(row.name, "Realm Crossbowman");

        let share = vec![
            Value::U8(6),
            Value::U16(115),
            Value::U8(1),
            Value::U16(1600),
            Value::U16(0),
            Value::U16(0),
            Value::U32(0),
            Value::U32(0),
            Value::U32(0),
            Value::U8(0),
            Value::Str("Realm Stonemason".into()),
            Value::Str("desc".into()),
            Value::Str("Realm".into()),
            Value::Str(String::new()),
        ];
        let record = Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields: vec![Value::Group(share)],
        };
        let row = building_row(&record, Layer::Base).unwrap();
        assert_eq!((row.id, row.race, row.class.as_str()), (115, 1, "Realm"));
        assert_eq!(row.kind, RowKind::Building);
    }

    #[test]
    fn rows_with_a_foreign_class_are_unplaced_not_dropped() {
        let mut rosters = Rosters::default();
        for class in ["Realm", "!DO NOT PLACE", "Realm", "LOGI"] {
            rosters.add(RosterRow {
                kind: RowKind::Unit,
                id: 1,
                name: String::new(),
                class: class.to_string(),
                race: 1,
                introduced: Layer::Base,
            });
        }
        assert_eq!(rosters.unit_count(Faction::Realm), 2);
        assert_eq!(rosters.unplaced.len(), 2);
        assert_eq!(rosters.races(Faction::Realm), [1]);
        assert_eq!(rosters.unit_count(Faction::Pact), 0);
    }
}
