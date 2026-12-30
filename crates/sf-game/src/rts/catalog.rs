// SPDX-License-Identifier: GPL-3.0-or-later
//! What the RTS part reads from `GameData.cff` (RTS-01-02).
//!
//! Buildings (chunk 2029: race, worker places, life, required building), their costs (2031),
//! the army units' costs (2028) and required buildings (2001), the creature rows' spawn time
//! (2005 `CastTime`, the engine's `SpawnBaseTime`, read at 0x006686B0), the resource amount of
//! object types (2050 `ResourceAmount`) and the worker runes (2003 items of type 2 with a creature).

use std::collections::BTreeMap;

use sf_data::Database;

use crate::stats::AttributeId;

/// The chunk-2005 columns that set a block's base, as the unit catalogue reads them.
const CREO_FIELDS: [(&str, AttributeId); 14] = [
    ("Agility", AttributeId::Agility),
    ("Charisma", AttributeId::Charisma),
    ("Dexterity", AttributeId::Dexterity),
    ("Intelligence", AttributeId::Intelligence),
    ("Stamina", AttributeId::Stamina),
    ("Strength", AttributeId::Strength),
    ("Wisdom", AttributeId::Wisdom),
    ("ResistFire", AttributeId::ResistFire),
    ("ResistIce", AttributeId::ResistIce),
    ("ResistBlackMagic", AttributeId::ResistBlack),
    ("ResistMindMagic", AttributeId::ResistMind),
    ("WalkSpeed", AttributeId::WalkSpeed),
    ("FightSpeed", AttributeId::FightSpeed),
    ("CastSpeed", AttributeId::CastSpeed),
];

/// One building upgrade (chunk 2036 `upgrades`, the 90-byte record `0x0066EC50` reads).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpgradeDef {
    pub id: u16,
    /// `BuildingID`: the building type the upgrade is bought at (a byte in the engine's tests).
    pub building: u8,
    pub name_id: u16,
    pub tip_id: u16,
    /// The seven resources (2036 order: wood, stone, iron, lenya, aria, moonsilver, food).
    pub cost: Vec<(u8, u16)>,
    /// `ProductionTime` in ms (0x00726f40: `* 10 / 1000` ticks).
    pub time_ms: u32,
    /// `MeshName`: the button's picture (0x00A46330 loads it for the upgrade's button).
    pub mesh: String,
}

impl UpgradeDef {
    /// The activation's ticks (0x00726f40: `ProductionTime * 10 / 1000`).
    pub fn ticks(&self) -> u16 {
        (u64::from(self.time_ms) * 10 / 1000).min(u64::from(u16::MAX)) as u16
    }
}

/// One building type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildingDef {
    pub id: u8,
    pub race: u8,
    /// `WorkerPlaces` (2029): figures can enter it.
    pub worker_places: u8,
    /// `MaxWorkers`.
    pub max_workers: u8,
    /// `SpecialWalkJobDuration` (2029, ms): the time a worker spends going in at the door; non-zero
    /// exactly for the building types the engine's door test 0x006C7530 accepts (RACE-01-37).
    pub door_ms: u16,
    pub life: u16,
    pub name_id: u16,
    /// `DependentBuildingID`: a completed building of this type must stand first (0 none).
    pub requires: u16,
    /// `(good, amount)` (2031), in table order.
    pub cost: Vec<(u8, u16)>,
    /// `AngleOffset` (2029): the building's own heading, added to the placing turn
    /// (0x00A379B0 through 0x006683C0, record offset 18).
    pub angle_offset: u16,
}

impl BuildingDef {
    /// The construction work of the building: twice the sum of its costs (0x006D6A80; T-001
    /// saves: types 4, 7, 14, 2, 9, 13, 75 hold 80, 100, 140, 200, 120, 260, 140).
    pub fn build_work(&self) -> u16 {
        let total: u32 = self.cost.iter().map(|&(_, n)| u32::from(n)).sum();
        (total * 2).min(u32::from(u16::MAX)) as u16
    }
}

/// An army unit the monument can produce (2024 + 2028 + 2001).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArmyUnitDef {
    pub unit_id: u16,
    pub creo_id: u16,
    pub name_id: u16,
    pub cost: Vec<(u8, u16)>,
    pub requires: Vec<u16>,
}

/// The RTS tables.
#[derive(Clone, Debug, Default)]
pub struct RtsCatalog {
    pub buildings: BTreeMap<u8, BuildingDef>,
    pub army: BTreeMap<u16, ArmyUnitDef>,
    /// Creature spawn time in ms (2005 `CastTime`), by creature id.
    pub spawn_ms: BTreeMap<u16, u32>,
    /// Creature level and race (2005), by creature id.
    pub creatures: BTreeMap<u16, (u8, u8)>,
    /// Creature attribute bases (2005) in `AttributeId` order, by creature id.
    pub creature_bases: BTreeMap<u16, [u16; 17]>,
    /// `ResourceAmount` (2050) by object type.
    pub object_amount: BTreeMap<u16, u16>,
    /// The creature of each race's starting worker rune, by engine race (1 human, 2 dwarf, 3 elf,
    /// 4 troll, 5 orc, 6 dark elf: the 2005 `Race` and 2029 `RaceID` numbering).
    pub worker_runes: BTreeMap<u8, u16>,
    /// The plan items (2003, RTS-01-17).
    pub plans: crate::rts::plans::PlanTable,
    /// The races a hunter hunts: chunk 2022 rows whose `Flags` has bit 2 (the race test
    /// 0x0066DB10 called by the hunter's search 0x006EBB70).
    pub prey_races: std::collections::BTreeSet<u8>,
    /// The meat a unit's corpse holds (2024 `MeatAmount`; set on the corpse at its death by
    /// 0x006FF7E3 when the figure carries the meat key `0x32`).
    pub meat: BTreeMap<u16, u16>,
    /// The terrain rows (chunk 2032): `(BlockValue, CultivationFlags)` by terrain id, which the
    /// map's tile table takes its block value and its cultivation bits from (0x0074F780 through
    /// 0x0066E5C0); bit 0 of the cultivation is what a farmer sows on (RTS-01-23).
    pub terrain: BTreeMap<u16, (u8, u8)>,
    /// The building upgrades (chunk 2036, RTS-01-37), by upgrade id.
    pub upgrades: BTreeMap<u16, UpgradeDef>,
    /// The level table's `HealthFactor` (chunk 2048), by level: the repair amount's factor
    /// (0x0066F0B0, the same lookup FIG-STAT-04's life curve uses).
    pub health_factor: BTreeMap<u8, u16>,
    /// The races' extension rows (chunk 2037, ours — docs/spec/RACE-NEW.md): the headquarters,
    /// monument object and rune race the engine hard-codes for the shipped races. The map holds
    /// the shipped values; a 2037 row replaces its race's.
    pub race_defs: BTreeMap<u8, RaceDef>,
    /// The building-extension rows (chunk 2033, ours - docs/spec/FACTION-01.md): a faction's
    /// building and the shipped building whose engine role it plays. Empty for the shipped data.
    pub building_engine: BTreeMap<u8, u8>,
    /// The unit-extension rows (chunk 2034, ours): a faction's unit and the shipped unit whose
    /// art, army count and titan/swarm/siege family it plays.
    pub unit_engine: BTreeMap<u16, u16>,
    /// The race of each copied unit (chunk 2034 `Race`), so the faction's own unit of a shipped
    /// unit can be found without walking creatures.
    pub unit_race: BTreeMap<u16, u8>,
    /// The upgrade-extension rows (chunk 2035, ours): a faction's upgrade and the shipped
    /// upgrade whose family and summon it plays.
    pub upgrade_engine: BTreeMap<u16, u16>,
    /// The race body-extension rows (chunk 2038, ours): a race's worker body items (plain,
    /// employed) when it names its own instead of its engine race's hard-coded pair.
    pub race_worker_bodies: BTreeMap<u8, (u16, u16)>,
}

/// A race's extension row (chunk 2037): the facts about a race the original engine keeps in
/// three hard-coded tables, so a mod race can carry its own (docs/spec/RACE-NEW.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RaceDef {
    /// The engine race number (2022 `CreoID`, 2029 `RaceID` numbering).
    pub race: u8,
    /// The race's `(small, medium, large)` headquarters buildings (0x006C6960, 0x006C6900,
    /// 0x006C68A0; the worker cap 0x00727880 and the army level 0x00A46AC0 read them).
    pub headquarters: (u8, u8, u8),
    /// The special object kind that is the race's monument (0x0071D810: `0x303..=0x308`).
    pub monument: u16,
    /// The race's rune numbering in 2003 `ItemType2` (the item table's own order for the six
    /// shipped races: 1 human, 2 elf, 3 dwarf, 4 orc, 5 troll, 6 dark elf; RTS-01-02). A mod
    /// race takes a free value.
    pub rune_race: u8,
    /// The shipped race (1..=6) whose engine tables the race plays (chunk 2037 `EngineRace`,
    /// ours: docs/spec/FACTION-01.md): a faction copied from a shipped race names its source.
    /// A shipped race is its own; 0 = none (a race without the engine's per-race tables).
    pub engine_race: u8,
}

/// The shipped races' values, as the engine's hard-coded tables keep them (the defaults of
/// `HEADQUARTERS`, `objects::monument_race` and the rune races of RTS-01-02).
pub const DEFAULT_RACE_DEFS: [RaceDef; 6] = [
    RaceDef {
        race: 1,
        headquarters: (2, 1, 3),
        monument: 0x303,
        rune_race: 1,
        engine_race: 1,
    },
    RaceDef {
        race: 2,
        headquarters: (41, 42, 43),
        monument: 0x304,
        rune_race: 3,
        engine_race: 2,
    },
    RaceDef {
        race: 3,
        headquarters: (20, 21, 22),
        monument: 0x305,
        rune_race: 2,
        engine_race: 3,
    },
    RaceDef {
        race: 4,
        headquarters: (73, 74, 76),
        monument: 0x308,
        rune_race: 5,
        engine_race: 4,
    },
    RaceDef {
        race: 5,
        headquarters: (58, 59, 60),
        monument: 0x307,
        rune_race: 4,
        engine_race: 5,
    },
    RaceDef {
        race: 6,
        headquarters: (85, 86, 87),
        monument: 0x306,
        rune_race: 6,
        engine_race: 6,
    },
];

impl Default for RaceDef {
    fn default() -> Self {
        // Human, so a half-written row still plays like a race the engine knows.
        DEFAULT_RACE_DEFS[0]
    }
}

/// The `Flags` bit of a race row (chunk 2022) that makes its figures prey (0x0066DB10).
pub const PREY_RACE_FLAG: u8 = 0x04;

/// The creature of the human level-1 worker rune (item 781), used only when the tables are
/// absent. [trace T-001] the human worker's record (level 1, race 1, all attributes 25,
/// resistances 20/20/30/30) is this creature.
pub const HUMAN_WORKER_CREATURE: u16 = 137;

/// Item type (2003 `ItemType1`) of the runes. A worker rune has a race in `ItemType2` (1..=6, in
/// the item table's own order: 1 human, 2 elf, 3 dwarf, 4 orc, 5 troll, 6 dark elf) and its
/// creature in `CreoID` (items 781..795 "Rune for Human Workers": creatures 137..151).
const RUNE_ITEM: u8 = 2;

/// The chunk id of the race-extension table (ours; docs/spec/RACE-NEW.md). 2037 is a
/// `SFCFF.cdt` gap id the shipped data does not carry and no loader of the original opens. It
/// **was** 2027, which the original reads as 5-byte unit-action rows
/// (`CGdResource::LoadUnits` `0x0066B470`, `DATA-01-15`); [`RACE_EXTENSION_LEGACY`] keeps those
/// old mods readable.
pub const RACE_EXTENSION: u16 = 2037;

/// The race-extension table's first id, read for mods written before round 25 and never written
/// (`DATA-01-15`: the original reads 2027 as unit-action rows, so an 8-byte race row there is
/// actions of a unit it does not know). [`RACE_EXTENSION`] wins for a race both tables name.
pub const RACE_EXTENSION_LEGACY: u16 = 2027;

/// The chunk id of the building-extension table (ours; docs/spec/FACTION-01.md).
pub const BUILDING_EXTENSION: u16 = 2033;
/// The chunk id of the unit-extension table (ours).
pub const UNIT_EXTENSION: u16 = 2034;
/// The chunk id of the upgrade-extension table (ours).
pub const UPGRADE_EXTENSION: u16 = 2035;
/// The chunk id of the race body-extension table (ours): a race's worker body items.
pub const RACE_BODY_EXTENSION: u16 = 2038;

/// The chunk-2036 resource columns in record order and the good each one is spent as
/// (0x00726f40: the row's word at +8 is spent as good 1, +10 as 2, +12 as 7, +14 as 19,
/// +16 as 18, +18 as 4, +20 as 5 - RTS-01-47).
const UPGRADE_GOODS: [&str; 7] = [
    "ResWood",
    "ResStone",
    "ResIron",
    "ResLenya",
    "ResAria",
    "ResMithril",
    "ResFood",
];
const UPGRADE_GOOD_IDS: [u8; 7] = [1, 2, 7, 0x13, 0x12, 4, 5];

/// The titan creature a race's completed titan upgrade spawns (0x006f6dc9): the base creature
/// without, the stronger one with the race's titan upgrade learned (also pending). The six
/// creatures 1047, 1079, 1097..=1101 and 2281..=2286 are what 0x006B3590 calls a titan; the
/// dwarf kill-level excludes the same ids (RACE-01-20).
pub const TITAN_CREATURES: [(u8, u16, u16); 6] = [
    (1, 1099, 2284),
    (2, 1100, 2282),
    (3, 1079, 2283),
    (4, 1098, 2286),
    (5, 1047, 2285),
    (6, 1101, 2281),
];

/// The swarm creature a race's completed swarm upgrade summons (0x006f6781, engine race order).
pub const SWARM_CREATURES: [(u8, u16); 6] = [
    (1, 2223),
    (2, 2221),
    (3, 2222),
    (4, 2225),
    (5, 2224),
    (6, 2220),
];

/// The building-destructor creature a race's completed siege plan spawns (0x006f7599).
pub const SIEGE_CREATURES: [(u8, u16); 6] = [
    (1, 2236),
    (2, 2239),
    (3, 2238),
    (4, 2245),
    (5, 2244),
    (6, 2249),
];

/// The titan a race's titan upgrade is bought at: the race's large headquarters (0x006C68A0's
/// trio, RTS-01-05).
pub const TITAN_UPGRADES: [(u8, u16, u16); 6] = [
    (1, 1, 43),
    (2, 13, 45),
    (3, 7, 44),
    (4, 25, 47),
    (5, 19, 46),
    (6, 31, 48),
];

/// A race's titan and titan-upgrade upgrade ids (0x00726800's per-race pairs).
pub fn race_titan_ids(race: u8) -> Option<(u16, u16)> {
    TITAN_UPGRADES
        .iter()
        .find(|(r, _, _)| *r == race)
        .map(|&(_, titan, upgrade)| (titan, upgrade))
}

/// The scale per level of every upgrade summon (0x006F6DC9, 0x006F6781, 0x006F7599): the bases are
/// multiplied by `(level * factor + 5000) / 10000`, `level` being that of the player's figure. The
/// base titan, the swarm animals and the destructors take 166; a titan summoned while its
/// advancement is held takes 183 (RTS-01-37).
pub const SUMMON_LEVEL_FACTOR: u16 = 166;
pub const UPGRADED_TITAN_LEVEL_FACTOR: u16 = 183;

/// Each engine race's lowest-level worker rune creature. The item table numbers the rune races
/// its own way, so each rune race is matched to the race most of its creatures carry (2005
/// `Race`); within a race the rune of the lowest creature level wins, then the lowest item id.
/// A mod race carries runes of its own rune race (`ItemType2` above 6, RACE-NEW): the match runs
/// over the rune races present, and the shipped table (1..=6 only) is unaffected.
fn worker_runes(db: &Database, creatures: &BTreeMap<u16, (u8, u8)>) -> BTreeMap<u8, u16> {
    let Some(t) = db.table(2003) else {
        return BTreeMap::new();
    };
    // (rune race, item id, creature)
    let runes: Vec<(u8, u16, u16)> = t
        .iter()
        .filter(|r| r.u8("ItemType1") == Some(RUNE_ITEM))
        .filter_map(|r| {
            let kind = r.u8("ItemType2")?;
            let creo = r.u16("CreoID").filter(|c| *c != 0)?;
            (kind != 0).then_some((kind, r.u16("ItemID")?, creo))
        })
        .collect();
    let mut votes: BTreeMap<(u8, u8), u32> = BTreeMap::new();
    for &(kind, _, creo) in &runes {
        if let Some(&(_, race)) = creatures.get(&creo) {
            *votes.entry((kind, race)).or_default() += 1;
        }
    }
    let kinds: std::collections::BTreeSet<u8> = runes.iter().map(|(k, _, _)| *k).collect();
    let mut engine_race: BTreeMap<u8, u8> = BTreeMap::new();
    for kind in kinds {
        let best = votes
            .iter()
            .filter(|((k, _), _)| *k == kind)
            .max_by_key(|((_, race), n)| (**n, std::cmp::Reverse(*race)))
            .map(|((_, race), _)| *race);
        if let Some(race) = best {
            engine_race.insert(kind, race);
        }
    }
    let mut best: BTreeMap<u8, (u8, u16, u16)> = BTreeMap::new();
    for (kind, item, creo) in runes {
        let (Some(&race), Some(&(level, _))) = (engine_race.get(&kind), creatures.get(&creo))
        else {
            continue;
        };
        let e = best.entry(race).or_insert((level, item, creo));
        if (level, item) < (e.0, e.1) {
            *e = (level, item, creo);
        }
    }
    best.into_iter()
        .map(|(race, (_, _, creo))| (race, creo))
        .collect()
}

impl RtsCatalog {
    pub fn from_database(db: &Database) -> Self {
        let mut c = RtsCatalog::default();
        // The races' extension rows: the shipped values first, an extension row replaces its
        // race's (a mod may also re-point a shipped race's headquarters or monument). The legacy
        // table (2037, a mod written before round 25) is applied first, so a row of the current
        // table wins for the same race.
        c.race_defs
            .extend(DEFAULT_RACE_DEFS.iter().copied().map(|d| (d.race, d)));
        for chunk in [RACE_EXTENSION_LEGACY, RACE_EXTENSION] {
            let Some(t) = db.table(chunk) else {
                continue;
            };
            for r in t.iter() {
                let Some(race) = r.u8("Race").filter(|n| *n != 0) else {
                    continue;
                };
                c.race_defs.insert(
                    race,
                    RaceDef {
                        race,
                        headquarters: (
                            r.u8("HeadSmall").unwrap_or_default(),
                            r.u8("HeadMedium").unwrap_or_default(),
                            r.u8("HeadLarge").unwrap_or_default(),
                        ),
                        monument: r.u16("MonumentObject").unwrap_or_default(),
                        rune_race: r.u8("RuneRace").unwrap_or_default(),
                        // A shipped race is its own engine race whatever its row says.
                        engine_race: if (1..=6).contains(&race) {
                            race
                        } else {
                            r.u8("EngineRace")
                                .filter(|e| (1..=6).contains(e))
                                .unwrap_or(0)
                        },
                    },
                );
            }
        }
        if let Some(t) = db.table(BUILDING_EXTENSION) {
            for r in t.iter() {
                let (Some(id), Some(engine)) = (r.u16("BuildingID"), r.u16("EngineBuilding"))
                else {
                    continue;
                };
                let (id, engine) = (id.to_le_bytes()[0], engine.to_le_bytes()[0]);
                if id != 0 && engine != 0 {
                    c.building_engine.insert(id, engine);
                }
            }
        }
        if let Some(t) = db.table(UNIT_EXTENSION) {
            for r in t.iter() {
                let (Some(id), Some(engine)) = (r.u16("UnitID"), r.u16("EngineUnit")) else {
                    continue;
                };
                if id != 0 && engine != 0 && id != engine {
                    c.unit_engine.insert(id, engine);
                    if let Some(race) = r.u8("Race").filter(|n| *n != 0) {
                        c.unit_race.insert(id, race);
                    }
                }
            }
        }
        if let Some(t) = db.table(UPGRADE_EXTENSION) {
            for r in t.iter() {
                let (Some(id), Some(engine)) = (r.u16("UpgradeID"), r.u16("EngineUpgrade")) else {
                    continue;
                };
                if id != 0 && engine != 0 && id != engine {
                    c.upgrade_engine.insert(id, engine);
                }
            }
        }
        if let Some(t) = db.table(RACE_BODY_EXTENSION) {
            for r in t.iter() {
                let (Some(race), Some(plain), Some(employed)) =
                    (r.u8("Race"), r.u16("BodyPlain"), r.u16("BodyEmployed"))
                else {
                    continue;
                };
                if race != 0 && plain != 0 {
                    let employed = if employed == 0 { plain } else { employed };
                    c.race_worker_bodies.insert(race, (plain, employed));
                }
            }
        }
        if let Some(t) = db.table(2029) {
            for r in t.iter() {
                let Some(id) = r.u16("BuildingID") else {
                    continue;
                };
                let id = id.to_le_bytes()[0];
                c.buildings.insert(
                    id,
                    BuildingDef {
                        id,
                        race: r.u8("RaceID").unwrap_or(0),
                        worker_places: r.u8("WorkerPlaces").unwrap_or(0),
                        max_workers: r.u8("MaxWorkers").unwrap_or(0),
                        door_ms: r.u16("SpecialWalkJobDuration").unwrap_or(0),
                        life: r.u16("LifePoints").unwrap_or(0),
                        name_id: r.u16("StringID").unwrap_or(0),
                        requires: r.u16("DependentBuildingID").unwrap_or(0),
                        cost: Vec::new(),
                        angle_offset: r.u16("AngleOffset").unwrap_or(0),
                    },
                );
            }
        }
        if let Some(t) = db.table(2031) {
            for r in t.iter() {
                let (Some(id), Some(g), Some(n)) =
                    (r.u16("BuildingID"), r.u8("GoodID"), r.u16("Amount"))
                else {
                    continue;
                };
                if let Some(b) = c.buildings.get_mut(&id.to_le_bytes()[0]) {
                    if b.cost.len() < 5 {
                        b.cost.push((g, n));
                    }
                }
            }
        }
        if let Some(t) = db.table(2028) {
            for r in t.iter() {
                let (Some(u), Some(g), Some(n)) = (r.u16("UnitID"), r.u8("Good"), r.u8("Count"))
                else {
                    continue;
                };
                let e = c.army.entry(u).or_insert_with(|| ArmyUnitDef {
                    unit_id: u,
                    ..ArmyUnitDef::default()
                });
                e.cost.push((g, u16::from(n)));
            }
        }
        if let Some(t) = db.table(2001) {
            for r in t.iter() {
                let (Some(u), Some(b)) = (r.u16("UnitID"), r.u16("BuildingID")) else {
                    continue;
                };
                if let Some(e) = c.army.get_mut(&u) {
                    e.requires.push(b);
                }
            }
        }
        if let Some(t) = db.table(2032) {
            for r in t.iter() {
                if let Some(id) = r.u16("ID") {
                    c.terrain.insert(
                        id,
                        (
                            r.u8("BlockValue").unwrap_or(0),
                            r.u8("CultivationFlags").unwrap_or(0),
                        ),
                    );
                }
            }
        }
        if let Some(t) = db.table(2022) {
            for r in t.iter() {
                if let (Some(race), Some(flags)) = (r.u8("CreoID"), r.u8("Flags")) {
                    if flags & PREY_RACE_FLAG != 0 {
                        c.prey_races.insert(race);
                    }
                }
            }
        }
        if let Some(t) = db.table(2024) {
            for r in t.iter() {
                let Some(u) = r.u16("UnitID") else { continue };
                if let Some(m) = r.u16("MeatAmount").filter(|m| *m != 0) {
                    c.meat.insert(u, m);
                }
                if let Some(e) = c.army.get_mut(&u) {
                    e.creo_id = r.u16("CreoID").unwrap_or(0);
                    e.name_id = r.u16("StringID").unwrap_or(0);
                }
            }
        }
        if let Some(t) = db.table(2005) {
            for r in t.iter() {
                let Some(id) = r.u16("CreoID") else { continue };
                c.spawn_ms.insert(id, r.u32("CastTime").unwrap_or(0));
                let mut bases = [0u16; 17];
                for (name, attr) in CREO_FIELDS {
                    if let Some(b) = bases.get_mut(attr as usize) {
                        *b = r.i16(name).unwrap_or(0).max(0) as u16;
                    }
                }
                c.creature_bases.insert(id, bases);
                c.creatures.insert(
                    id,
                    (
                        r.u16("Level").unwrap_or(1).min(255) as u8,
                        r.u8("Race").unwrap_or(0),
                    ),
                );
            }
        }
        if let Some(t) = db.table(2050) {
            for r in t.iter() {
                if let (Some(id), Some(n)) = (r.u16("ObjectID"), r.u16("ResourceAmount")) {
                    c.object_amount.insert(id, n);
                }
            }
        }
        c.worker_runes = worker_runes(db, &c.creatures);
        if let Some(t) = db.table(2036) {
            for r in t.iter() {
                let Some(id) = r.u16("UpgradeID") else {
                    continue;
                };
                let cost = UPGRADE_GOODS
                    .iter()
                    .zip(UPGRADE_GOOD_IDS)
                    .filter_map(|(name, good)| r.u16(name).filter(|n| *n != 0).map(|n| (good, n)))
                    .collect();
                c.upgrades.insert(
                    id,
                    UpgradeDef {
                        id,
                        building: r.u16("BuildingID").unwrap_or(0).to_le_bytes()[0],
                        name_id: r.u16("StringID").unwrap_or(0),
                        tip_id: r.u16("UIExtTTId").unwrap_or(0),
                        cost,
                        time_ms: r.u32("ProductionTime").unwrap_or(0),
                        mesh: r
                            .string("MeshName")
                            .unwrap_or_default()
                            .trim_end_matches('\0')
                            .to_string(),
                    },
                );
            }
        }
        if let Some(t) = db.table(2048) {
            for r in t.iter() {
                if let (Some(level), Some(f)) = (r.u8("Level"), r.u16("HealthFactor")) {
                    c.health_factor.insert(level, f);
                }
            }
        }
        let races: BTreeMap<u8, u8> = c.buildings.iter().map(|(k, b)| (*k, b.race)).collect();
        let units: std::collections::BTreeSet<u16> = match db.table(2024) {
            Some(t) => t.iter().filter_map(|r| r.u16("UnitID")).collect(),
            None => c.army.keys().copied().collect(),
        };
        c.plans =
            crate::rts::plans::PlanTable::from_database(db, &|b| races.get(&b).copied(), &|u| {
                units.contains(&u)
            });
        c
    }

    /// The worker body items (plain, employed) of a race: its own chunk-2038 row when it has
    /// one, else the engine race's hard-coded pair (`workers::worker_body`).
    pub fn worker_body(&self, race: u8) -> Option<(u16, u16)> {
        self.race_worker_bodies
            .get(&race)
            .copied()
            .or_else(|| crate::rts::workers::worker_body(self.engine_race(race)))
    }

    /// The level table's `HealthFactor` of `level` (chunk 2048, 0x0066F0B0): the factor the
    /// building add and the repair amount scale life by; level 1 is 100. A level with no row
    /// reads 100 - the engine's map lookup returns 0 for it (0x0066F0B0's not-found branch), and
    /// the shipped table has a row for every level the map corpus uses (1..=40, FIG-STAT-05), so
    /// the fallback only keeps a hand-built fixture at level 1's life.
    pub fn health_factor(&self, level: u8) -> u16 {
        self.health_factor.get(&level).copied().unwrap_or(100)
    }

    /// A placed building's `life_max` (0x006D6A80 -> 0x006DABB0): the type row's `LifePoints`
    /// (2029) times the level's `HealthFactor` over 100, truncated. The engine multiplies the two
    /// 16-bit words in 32 bits, divides by 100 (0x006DABB0's `0x51EB851F`) and stores the quotient
    /// in a word, so the low 16 bits are what the record holds.
    pub fn building_life(&self, life: u16, level: u8) -> u16 {
        (u32::from(life) * u32::from(self.health_factor(level)) / 100) as u16
    }

    /// The creature a race's workers (and its army units without a creature of their own) are
    /// made from (RTS-01-05). The production commands carry the figure template of the player's
    /// worker rune for the race (client 0x00624B90 / 0x00624FE0 ask the rune board, whose
    /// `WorkerRace%u` slots are read at 0x0059F930; the server 0x006BA2A0 / 0x006BB290 creates
    /// the figure from it). The rune board is profile state the world does not keep: a player
    /// holds the race's lowest-level worker rune (human: item 781, creature 137 [trace T-001]).
    pub fn worker_creature(&self, race: u8) -> u16 {
        self.worker_runes
            .get(&race)
            .copied()
            .unwrap_or(HUMAN_WORKER_CREATURE)
    }

    /// The engine race of a unit-table army unit that has no creature row of its own (2024
    /// `CreoID` 0), read from the shipped tables: the item race of its unit plan (2003
    /// `ItemType2`, mapped to the engine race whose [`rune_race`](Self::rune_race) it is) or,
    /// for an upgraded unit, which has no plan of its own, the race of the unit it replaces
    /// ([`crate::rts::upgrades::UNIT_UPGRADES`]). `None` when neither names a race. The
    /// production takes its race from the monument; a fixture that spawns such a unit outside a
    /// production (`setup spawn`) has no monument to ask and reads it here.
    pub fn army_unit_race(&self, unit: u16) -> Option<u8> {
        let mut cur = unit;
        for _ in 0..8 {
            if let Some(plan) =
                self.plans.items.values().find(
                    |p| matches!(p.target, crate::rts::plans::PlanTarget::Unit(u) if u == cur),
                )
            {
                return (1u8..=6).find(|race| self.rune_race(*race) == Some(plan.race));
            }
            let base = crate::rts::upgrades::UNIT_UPGRADES
                .iter()
                .find(|&&(_, _, to)| to == cur)
                .map(|&(from, _, _)| from)?;
            cur = base;
        }
        None
    }

    /// The production time of a creature in ticks: its spawn time (2005 `CastTime`) in ms / 100
    /// (0x006BEC60: `ms * 10 / 1000`). A creature without a row takes 0.
    pub fn spawn_ticks(&self, creo: u16) -> u16 {
        let ms = self.spawn_ms.get(&creo).copied().unwrap_or(0);
        (ms / 100).min(u32::from(u16::MAX)) as u16
    }

    /// The race of a creature (2005 `Race`).
    pub fn creature_race(&self, creo: u16) -> Option<u8> {
        self.creatures.get(&creo).map(|&(_, race)| race)
    }

    /// The race of a figure made from creature `creo` at a monument of race `monument_race`.
    ///
    /// The creature's own 2005 race is the answer, except for the race's worker rune creature:
    /// the elves' worker rune (item 3759) and the dark elves' (3761) name the **same** creature,
    /// 1608, whose 2005 race is the dark elves' 6 - read off the creature, an elf monument made
    /// dark-elf workers (side, build board and goods of the other side; r66, anim-r66's finding).
    /// The rune is the race's own, so its figure belongs to the monument's race.
    pub fn race_for_creature(&self, creo: u16, monument_race: u8) -> Option<u8> {
        if self.worker_runes.get(&monument_race) == Some(&creo) {
            return Some(monument_race);
        }
        self.creature_race(creo)
    }

    /// The buildings of a race, in id order.
    pub fn race_buildings(&self, race: u8) -> Vec<&BuildingDef> {
        self.buildings.values().filter(|b| b.race == race).collect()
    }

    /// The race's extension row: the 2037 row when the database carries one, else the shipped
    /// values ([`DEFAULT_RACE_DEFS`], the engine's own hard-coded tables).
    pub fn race_def(&self, race: u8) -> Option<RaceDef> {
        self.race_defs.get(&race).copied()
    }

    /// The race's `(small, medium, large)` headquarters buildings.
    pub fn headquarters(&self, race: u8) -> Option<(u8, u8, u8)> {
        self.race_def(race).map(|d| d.headquarters)
    }

    /// The rune race (`ItemType2`) a race's worker runes and plans carry: the race row's
    /// `RuneRace` when the table has one (RACE-NEW 33; a mod race takes a free value above 6),
    /// else the engine's own numbering ([`crate::heroes::rune_race_of`], RTS-01-02). The six
    /// shipped races' defaults are that numbering, so their read is the identity.
    pub fn rune_race(&self, race: u8) -> Option<u8> {
        self.race_def(race)
            .map(|d| d.rune_race)
            .filter(|rune| *rune != 0)
            .or_else(|| crate::heroes::rune_race_of(race))
    }

    /// The engine race a monument kind stands for: the race table's rows first, then the shipped
    /// mapping (`rts::objects::monument_race`, 0x0071D810). A bindstone maps to no race.
    pub fn race_of_monument(&self, kind: u16) -> Option<u8> {
        self.race_defs
            .values()
            .find(|d| d.monument == kind && d.race != 0)
            .map(|d| d.race)
            .or_else(|| crate::rts::objects::monument_race(kind))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_work_is_twice_the_cost() {
        let b = BuildingDef {
            cost: vec![(1, 50), (2, 20)],
            ..BuildingDef::default()
        };
        assert_eq!(b.build_work(), 140);
    }
}
