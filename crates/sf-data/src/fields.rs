// SPDX-License-Identifier: GPL-3.0-or-later
//! The CFF field tables — the byte layout of `GameData.cff`, named as the **official tool names
//! them**.
//!
//! Two sources name these bytes: the C# editor field map (`docs/FORMATS.md` §2.5) and the
//! official `SFCFF.exe` (v0.32) that ships with the game, whose XML carries the DTD's attribute
//! names. The C# map is the byte-offset authority; the official tool's names are the official
//! ones, so **where the two disagree about a name, the tool's name is canonical here** and the
//! old name is kept as an alias (E-19, `crates/sf-data/src/oracle.rs`, `evidence/wave-n-19-oracle.md`).
//! Where the oracle *refutes* a span, the span is corrected (chunk 2029's rotation centre is
//! signed; chunk 2012's `IsScaledDown` is two bytes).
//!
//! Rules that keep this honest:
//! * a field we cannot attest stays `Raw(n)` and is preserved verbatim — never guessed;
//! * the Java editor's competing model (68-B `Spells`) is **not** transcribed; 76-B is the
//!   engine's layout (corroborated by the chunk closure 262,656/76);
//! * `Strings` (66 B) and `Text` (566 B) are two observed schemas of chunk id 2016; the
//!   parser resolves which schema a given file uses by exact division (variant 1 below);
//! * a record whose length is *in* the bytes is read that way: chunks 2030 and 2057 are
//!   [`Layout::OutlinePoints`] (E-19), and every other chunk is fixed-size.

/// A field's storage kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    U8,
    U16,
    U32,
    I8,
    I16,
    I32,
    F32,
    /// A fixed, NUL-terminated byte string (UI handles, text content); CP1252.
    Str(usize),
    /// An opaque span we keep verbatim (no attested layout).
    Raw(usize),
}

impl Kind {
    pub const fn size(self) -> usize {
        match self {
            Kind::U8 | Kind::I8 => 1,
            Kind::U16 | Kind::I16 => 2,
            Kind::U32 | Kind::I32 | Kind::F32 => 4,
            Kind::Str(n) | Kind::Raw(n) => n,
        }
    }
}

/// One field of one record type.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    /// The canonical name — the official `SFCFF.exe` name where the oracle names the span.
    pub name: &'static str,
    pub kind: Kind,
    /// Earlier names for the same span, kept so a consumer that reads a column by its old name
    /// keeps working. A canonical name always wins over an alias.
    pub aliases: &'static [&'static str],
}

const fn f(name: &'static str, kind: Kind) -> Field {
    Field {
        name,
        kind,
        aliases: &[],
    }
}

/// A field that also answers to an earlier name (see [`Field::aliases`]).
const fn fa(name: &'static str, kind: Kind, aliases: &'static [&'static str]) -> Field {
    Field {
        name,
        kind,
        aliases,
    }
}

/// How a chunk's records are laid out on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Every record is exactly `record_size` bytes; the payload is split at that stride.
    Fixed,
    /// Variable-length outline records — chunks 2030 `building_polygon` and 2057
    /// `object_outlines` only. A record is a 5-byte header
    /// `{ID u16, OutlineID u8, bCastShadow u8, Count u8}` followed by `Count × {X i16, Y i16}`,
    /// so its length is read from its own `Count` byte rather than chosen by a stride. Here
    /// `record_size` is the **header** (5) and `fields` describes the header; the points follow
    /// it as one `Coords2D` span. Settled by the official `SFCFF.exe` oracle (E-19): the oracle
    /// reads 232 records of 2030 and 55 of 2057, and `5·232 + 4·2,567 = 11,428` /
    /// `5·55 + 4·547 = 2,463` close the payloads exactly — the fixed 4-byte split closed only by
    /// coincidence (`evidence/wave-o-2030-2057.md`).
    OutlinePoints,
}

/// One chunk type: its declared record size, alternate sizes to try when the primary does
/// not divide the chunk exactly, and its fields in byte order.
#[derive(Clone, Copy, Debug)]
pub struct TableSpec {
    pub id: u16,
    pub name: &'static str,
    /// The fixed record size, or — for a [`Layout::OutlinePoints`] chunk — the 5-byte header.
    pub record_size: u16,
    /// Sizes tried when `record_size` does not divide the payload exactly (e.g. chunk 2016
    /// as the 66-B `Strings` schema in the older/mod samples).
    pub alt_sizes: &'static [u16],
    pub fields: &'static [Field],
    /// A second field list for `alt_sizes[0]` (only chunk 2016 needs it).
    pub alt_fields: &'static [Field],
    /// Whether the records are fixed-size or the variable-length outline shape.
    pub layout: Layout,
}

/// Look up a spec by chunk id.
pub fn spec(id: u16) -> Option<&'static TableSpec> {
    TABLE_SPECS.iter().find(|t| t.id == id)
}

pub const TABLE_SPECS: &[TableSpec] = &[
    // Ours, not the original's: the race-extension table a mod carries for races beyond the six
    // shipped ones — the headquarters, monument object and rune race the engine hard-codes
    // (0x006C6960/0x006C6900/0x006C68A0, 0x0071D810). The id 2037 is free in `GameData.cff`: no
    // loader of the original opens it there (the mod-database train of `0x0064C230` does not,
    // `CGdResource::LoadUnits` `0x0066B470` opens 2001 and 2024..2028 only, and the enumerated
    // set of ids is DATA-01-24), so a race row this project writes into a mod's file is read by
    // us and ignored by the original. 2037 is **not** a gap: in a **save** the same number is the
    // player database's script-variable page 0x7F5 (DATA-01-23, `crates/sf-save/src/scriptvars.rs`),
    // which is why 2027 - the original's 5-byte unit-action chunk (DATA-01-15) - is no longer used
    // (docs/spec/RACE-NEW.md).
    TableSpec {
        id: 2037,
        name: "race_extension",
        record_size: 8,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("Race", Kind::U8),
            f("HeadSmall", Kind::U8),
            f("HeadMedium", Kind::U8),
            f("HeadLarge", Kind::U8),
            f("MonumentObject", Kind::U16),
            f("RuneRace", Kind::U8),
            // The shipped race (1..=6) whose engine tables the race plays: worker bodies and
            // tools, refineries, food store, unit-goods categories (docs/spec/FACTION-01.md).
            // 0 = none (a shipped race is its own). The record's spare byte, so the size stays 8.
            f("EngineRace", Kind::U8),
        ],
    },
    // Ours: the race body-extension table (docs/spec/FACTION-01.md). The worker's body
    // equipment items (plain and employed, chest slot 2) are hard-coded by engine race
    // (0x006F83D0, 0x006F84C1: workers::worker_body); a mod race names its own pair here so its
    // workers can wear any shipped `sql_item.lua` body (the undead bodies 453/499/500/2542).
    // No row = the engine race's six bodies (shipped races and copies). 2038 is a free id of
    // the shipped data no original loader opens (DATA-01-24).
    TableSpec {
        id: 2038,
        name: "race_body_extension",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("Race", Kind::U8),
            f("BodyPlain", Kind::U16),
            f("BodyEmployed", Kind::U16),
        ],
    },
    // The race-extension table's **first** id, read for mods written before round 25 (the
    // migration of DATA-01-15). Chunk 2027 belongs to the original: `CGdResource::LoadUnits`
    // (`0x0066B470`) opens it as 5-byte unit-action rows, so an 8-byte race row there is read by
    // the original as actions of a unit id it does not know. It is read, never written; the
    // editor and a new mod write 2037.
    TableSpec {
        id: 2027,
        name: "race_extension_2027",
        record_size: 8,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("Race", Kind::U8),
            f("HeadSmall", Kind::U8),
            f("HeadMedium", Kind::U8),
            f("HeadLarge", Kind::U8),
            f("MonumentObject", Kind::U16),
            f("RuneRace", Kind::U8),
            f("EngineRace", Kind::U8),
        ],
    },
    // Ours, not the original's: the building-extension table (docs/spec/FACTION-01.md). The
    // engine decides a building's work place, tower crew, refinery, tools and food store by the
    // shipped building id (0x006EDA00, 0x006D8DE0, 0x006F1EF0, 0x006FD783 ...); a faction's
    // copied building names the shipped building whose role it plays. No row = the building is
    // its own (every shipped building).
    TableSpec {
        id: 2033,
        name: "building_extension",
        record_size: 4,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[f("BuildingID", Kind::U16), f("EngineBuilding", Kind::U16)],
    },
    // Ours: the unit-extension table (docs/spec/FACTION-01.md). The original's unit art (the
    // `ui_btn_unit_*` UiTypes table), the army-count exceptions and the titan/swarm/siege
    // families are keyed by shipped unit ids; a faction's copied unit names the shipped unit it
    // plays. No row = the unit is its own (every shipped unit).
    TableSpec {
        id: 2034,
        name: "unit_extension",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("UnitID", Kind::U16),
            f("Race", Kind::U8),
            f("EngineUnit", Kind::U16),
        ],
    },
    // Ours: the upgrade-extension table (docs/spec/FACTION-01.md). The engine's upgrade families
    // (titan 1|7|13|19|25|31, swarm 37..=42, siege 49..=54, the advancements 43..=48) and the
    // repair/dwarf-third rules switch on shipped upgrade ids; a faction's copied upgrade names
    // the shipped upgrade it plays. No row = the upgrade is its own.
    TableSpec {
        id: 2035,
        name: "upgrade_extension",
        record_size: 4,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[f("UpgradeID", Kind::U16), f("EngineUpgrade", Kind::U16)],
    },
    TableSpec {
        id: 2001,
        name: "army_unit_building_requirements",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("UnitID", Kind::U16, &["ArmyUnitID"]),
            fa("Count", Kind::U8, &["BuildingIndex"]),
            f("BuildingID", Kind::U16),
        ],
    },
    TableSpec {
        id: 2002,
        name: "spells",
        record_size: 76,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            // The oracle calls this `ID`; `SpellID` stays canonical only because `sf-mod`'s
            // overlay test pins that exact name through `identity_field` (E-19 finding).
            fa("SpellID", Kind::U16, &["ID"]),
            fa("SpellLine", Kind::U16, &["SpellLineID"]),
            // The oracle models this span as `RequiredAbilities`: three `Ability` children of
            // `{ID u8, Specialisation u8, Level u8}` (bytes 4..13) plus three bytes it does not
            // name (13..16). We keep the span opaque rather than invent a flat name for it.
            f("SkillReq", Kind::Raw(12)),
            fa("ManaUsage", Kind::U16, &["ManaCost"]),
            f("CastTime", Kind::U32),
            f("RecastTime", Kind::U32),
            fa("RangeMin", Kind::U16, &["MinRange"]),
            fa("RangeMax", Kind::U16, &["MaxRange"]),
            fa("Faction", Kind::U8, &["CastType1"]),
            fa("TargetType", Kind::U8, &["CastType2"]),
            // The oracle models this span as `SpellData`: ten `Data` children of one `u32`
            // each (32..72). Kept opaque here for the same reason as `SkillReq`.
            f("Params", Kind::Raw(40)),
            f("EffectPower", Kind::U16),
            f("EffectRange", Kind::U16),
        ],
    },
    TableSpec {
        id: 2003,
        name: "items",
        record_size: 22,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("ItemID", Kind::U16),
            // The oracle models these two as an `ItemCategory` child (`Category`,
            // `SubCategory`), not as attributes; our flat names stay.
            f("ItemType1", Kind::U8),
            f("ItemType2", Kind::U8),
            fa("StringID", Kind::U16, &["NameID"]),
            fa("CreoID", Kind::U16, &["UnitStatsID"]),
            fa("UnitID", Kind::U16, &["ArmyUnitID"]),
            f("BuildingID", Kind::U16),
            fa("Flags", Kind::U8, &["Option"]),
            fa("MerchantPurchasePrice", Kind::U32, &["SellValue"]),
            fa("MerchantSalesPrice", Kind::U32, &["BuyValue"]),
            fa("SetID", Kind::U8, &["ItemSetID"]),
        ],
    },
    TableSpec {
        id: 2004,
        name: "item_stats",
        record_size: 36,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("ItemID", Kind::U16),
            f("Strength", Kind::I16),
            f("Stamina", Kind::I16),
            f("Agility", Kind::I16),
            f("Dexterity", Kind::I16),
            fa("Life", Kind::I16, &["Health"]),
            f("Charisma", Kind::I16),
            f("Intelligence", Kind::I16),
            f("Wisdom", Kind::I16),
            f("Mana", Kind::I16),
            fa("AC", Kind::I16, &["ArmorClass"]),
            f("ResistFire", Kind::I16),
            f("ResistIce", Kind::I16),
            f("ResistBlackMagic", Kind::I16),
            f("ResistMindMagic", Kind::I16),
            fa("WalkSpeed", Kind::I16, &["SpeedWalk"]),
            fa("FightSpeed", Kind::I16, &["SpeedFight"]),
            fa("CastSpeed", Kind::I16, &["SpeedCast"]),
        ],
    },
    TableSpec {
        id: 2005,
        name: "creature_parameters",
        record_size: 47,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("CreoID", Kind::U16, &["StatsID"]),
            fa("Level", Kind::U16, &["UnitLevel"]),
            fa("Race", Kind::U8, &["UnitRace"]),
            f("Agility", Kind::I16),
            // The oracle settles the order: Charisma is at 7 and Dexterity at 9 (2,259 of the
            // 2,536 rows carry different values there). The C# map had them swapped; the old
            // names are not aliased because they *are* the swapped canonical names.
            f("Charisma", Kind::I16),
            f("Dexterity", Kind::I16),
            f("Intelligence", Kind::I16),
            f("Stamina", Kind::I16),
            f("Strength", Kind::I16),
            f("Wisdom", Kind::I16),
            f("RandomInit", Kind::U16),
            fa("ResistFire", Kind::I16, &["ResistanceFire"]),
            fa("ResistIce", Kind::I16, &["ResistanceIce"]),
            fa("ResistBlackMagic", Kind::I16, &["ResistanceBlack"]),
            fa("ResistMindMagic", Kind::I16, &["ResistanceMind"]),
            fa("WalkSpeed", Kind::I16, &["SpeedWalk"]),
            fa("FightSpeed", Kind::I16, &["SpeedFight"]),
            fa("CastSpeed", Kind::I16, &["SpeedCast"]),
            fa("Scaling", Kind::U16, &["UnitSize"]),
            f("ManaUsage", Kind::I16),
            fa("CastTime", Kind::U32, &["SpawnBaseTime"]),
            fa("Flags", Kind::U8, &["UnitFlags"]),
            fa("Head", Kind::U16, &["HeadID"]),
            fa("EquipMode", Kind::U8, &["EquipmentMode"]),
        ],
    },
    TableSpec {
        id: 2006,
        name: "creature_skills",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("CreoID", Kind::U16, &["UnitStatsID"]),
            // The oracle nests these three in an `Ability` child (`ID`, `Specialisation`,
            // `Level`); the flat names stay.
            f("SkillMajorID", Kind::U8),
            f("SkillMinorID", Kind::U8),
            f("SkillLevel", Kind::U8),
        ],
    },
    TableSpec {
        id: 2012,
        name: "item_ui",
        record_size: 69,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("ItemID", Kind::U16),
            fa("Count", Kind::U8, &["UIIndex"]),
            fa("MeshName", Kind::Str(64), &["UIHandle"]),
            // The oracle splits the old `IsScaledDown` u16: `DisplayMode` is a byte at 67 (its
            // values 0..3 match byte 67 in all 8,311 rows) and `UseAlphaMesh` the byte at 68.
            fa("DisplayMode", Kind::U8, &["IsScaledDown"]),
            f("UseAlphaMesh", Kind::U8),
        ],
    },
    TableSpec {
        id: 2013,
        name: "item_change_list",
        record_size: 4,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("ItemID", Kind::U16),
            fa("NewItemID", Kind::U16, &["InstalledScrollItemID"]),
        ],
    },
    TableSpec {
        id: 2014,
        name: "item_effects",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("ItemID", Kind::U16),
            fa("Count", Kind::U8, &["EffectIndex"]),
            fa("SpellID", Kind::U16, &["EffectID"]),
        ],
    },
    TableSpec {
        id: 2015,
        name: "item_weapon",
        record_size: 16,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("ItemID", Kind::U16),
            fa("DamageMin", Kind::U16, &["MinDamage"]),
            fa("DamageMax", Kind::U16, &["MaxDamage"]),
            fa("RangeMin", Kind::U16, &["MinRange"]),
            fa("RangeMax", Kind::U16, &["MaxRange"]),
            fa("Speed", Kind::U16, &["WeaponSpeed"]),
            f("WeaponType", Kind::U16),
            f("WeaponMaterial", Kind::U16),
        ],
    },
    TableSpec {
        // Chunk 2016 is the string/text chunk. The full `GameData.cff` carries the 566-B
        // `Text` schema; the 66-B `Strings` schema appears in the mod/editor samples and is
        // resolved per file by exact division (alt_sizes/alt_fields).
        id: 2016,
        name: "text",
        record_size: 566,
        alt_sizes: &[66],
        alt_fields: &[f("StringID", Kind::U16), f("Text", Kind::Str(64))],
        layout: Layout::Fixed,
        fields: &[
            fa("ID", Kind::U16, &["TextID"]),
            fa("Language", Kind::U8, &["LanguageID"]),
            fa("Dialog", Kind::U8, &["Mode"]),
            fa("Tag", Kind::Str(50), &["Handle"]),
            fa("String", Kind::Str(512), &["Content"]),
        ],
    },
    TableSpec {
        id: 2017,
        name: "item_requirements",
        record_size: 6,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("ItemID", Kind::U16),
            fa("Count", Kind::U8, &["ReqIndex"]),
            f("SkillMajorID", Kind::U8),
            f("SkillMinorID", Kind::U8),
            f("SkillLevel", Kind::U8),
        ],
    },
    TableSpec {
        id: 2018,
        name: "item_spell_reference",
        record_size: 4,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("ItemID", Kind::U16, &["SpellItemID"]),
            fa("SpellID", Kind::U16, &["EffectID"]),
        ],
    },
    TableSpec {
        id: 2022,
        name: "racevalues",
        record_size: 27,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("CreoID", Kind::U8, &["RaceID"]),
            fa("DayVisRange", Kind::U8, &["VisRangeDay"]),
            fa("NightVisRange", Kind::U8, &["VisRangeNight"]),
            f("HearRange", Kind::U8),
            fa("AggressionRange", Kind::U8, &["AggroRangeFactor"]),
            fa("Morale", Kind::U8, &["Moral"]),
            fa("AggressionAdaptation", Kind::U8, &["Aggresiveness"]),
            fa("StringID", Kind::U16, &["TextID"]),
            f("Flags", Kind::U8),
            fa("Faction", Kind::U16, &["FactionID"]),
            fa("SensitivityVSBlunt", Kind::U8, &["DmgTakenBlunt"]),
            fa("SensitivityVSSlash", Kind::U8, &["DmgTakenSlash"]),
            f("AIFlags", Kind::U16),
            f("GroupSizeMin", Kind::U8),
            f("GroupSizeMax", Kind::U8),
            f("GroupChance", Kind::U8),
            fa("GroupFormationType", Kind::U8, &["GroupFormation"]),
            f("Flee", Kind::U16),
            fa("RetreatOnDamage", Kind::U16, &["RetreatOnDmg"]),
            f("RetreatFollow", Kind::U16),
            fa("FightSpeed", Kind::U8, &["AttackSpeedFactor"]),
        ],
    },
    TableSpec {
        // Asymmetric by construction: all 32×32 directed pairs exist and 48 ordered cells
        // are asymmetric. Never symmetrise (`docs/FORMATS.md` §4).
        id: 2023,
        name: "factions_aggro",
        record_size: 3,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("FactionSource", Kind::U8),
            f("FactionTarget", Kind::U8),
            f("AggressionValue", Kind::I8),
        ],
    },
    TableSpec {
        id: 2024,
        name: "units",
        record_size: 64,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("UnitID", Kind::U16),
            fa("StringID", Kind::U16, &["NameID"]),
            fa("CreoID", Kind::U16, &["StatsID"]),
            fa("XP", Kind::U32, &["ExperienceGain"]),
            // The span the community model called `hpFactor` is `CoinDropAverage` (a copper
            // amount) plus `CoinDropRandom`; the oracle settles the split at 16/18/19/21 and
            // there is no hpFactor. See `evidence/wave-n-19-oracle.md`.
            fa("XPThreshold", Kind::U16, &["ExperienceFalloff"]),
            fa("CoinDropAverage", Kind::U32, &["CopperLoot"]),
            fa("CoinDropRandom", Kind::U16, &["CopperVariance"]),
            fa("Type", Kind::U8, &["Rangedness"]),
            fa("MeatAmount", Kind::U16, &["MeatValue"]),
            fa("ACBase", Kind::U16, &["Armor"]),
            fa("Description", Kind::Str(40), &["Handle"]),
            fa("Flags", Kind::U8, &["CanBePlaced"]),
        ],
    },
    TableSpec {
        id: 2025,
        name: "unit_equipment",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("UnitID", Kind::U16),
            fa("SlotType", Kind::U8, &["EquipmentIndex"]),
            f("ItemID", Kind::U16),
        ],
    },
    TableSpec {
        id: 2026,
        name: "unit_spells",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("UnitID", Kind::U16),
            fa("Count", Kind::U8, &["SpellIndex"]),
            f("SpellID", Kind::U16),
        ],
    },
    TableSpec {
        id: 2028,
        name: "army_unit_resource",
        record_size: 4,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("UnitID", Kind::U16, &["ArmyUnitID"]),
            fa("Good", Kind::U8, &["ResourceType"]),
            fa("Count", Kind::U8, &["ResourceValue"]),
        ],
    },
    TableSpec {
        id: 2029,
        name: "buildings",
        record_size: 23,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("BuildingID", Kind::U16),
            f("RaceID", Kind::U8),
            fa("WorkerPlaces", Kind::U8, &["CanEnter"]),
            fa("MaxWorkers", Kind::U8, &["Slots"]),
            fa("LifePoints", Kind::U16, &["Health"]),
            fa("StringID", Kind::U16, &["NameID"]),
            // Signed: the oracle reads -70 and -500 where our u16 read 65466 and 65036.
            fa("CenterOfRotationX", Kind::I16, &["RotCenterX"]),
            fa("CenterOfRotationY", Kind::I16, &["RotCenterY"]),
            fa("OutlineCount", Kind::U8, &["NumOfPolygons"]),
            fa("SpecialWalkJobDuration", Kind::U16, &["WorkerCycleTime"]),
            fa("DependentBuildingID", Kind::U16, &["BuildingReqID"]),
            fa("AngleOffset", Kind::U16, &["InitialAngle"]),
            fa("UIExtTTId", Kind::U16, &["DescriptionExtID"]),
            f("Flags", Kind::U8),
        ],
    },
    TableSpec {
        // **Variable-length**, settled by the official `SFCFF.exe` oracle (E-19). A record is a
        // 5-byte header `{BuildingID u16, OutlineID u8, bCastShadow u8, Count u8}` followed by
        // `Count × {X i16, Y i16}` (the tool's own note: *"Coordinates may be negative; they are
        // signed 16bit integers."*). The oracle reads 232 records and 2,567 points, and
        // `5×232 + 4×2,567 = 11,428` closes the payload exactly — our old fixed 4-byte split read
        // 2,857 nonsense records and closed only by coincidence. See
        // `evidence/wave-o-2030-2057.md`.
        id: 2030,
        name: "building_polygon",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::OutlinePoints,
        fields: &[
            f("BuildingID", Kind::U16),
            fa("OutlineID", Kind::U8, &["PolygonID"]),
            fa("bCastShadow", Kind::U8, &["CastsShadow"]),
            f("Count", Kind::U8),
        ],
    },
    TableSpec {
        id: 2031,
        name: "building_requirements",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("BuildingID", Kind::U16),
            fa("GoodID", Kind::U8, &["ResourceID"]),
            fa("Amount", Kind::U16, &["ResourceRequirement"]),
        ],
    },
    TableSpec {
        id: 2032,
        name: "terrain",
        record_size: 4,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("ID", Kind::U16, &["TerrainID"]),
            f("BlockValue", Kind::U8),
            f("CultivationFlags", Kind::U8),
        ],
    },
    TableSpec {
        id: 2036,
        name: "upgrades",
        record_size: 90,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("UpgradeID", Kind::U16, &["ButtonID"]),
            f("BuildingID", Kind::U16),
            fa("StringID", Kind::U16, &["ButtonNameID"]),
            fa("UIExtTTId", Kind::U16, &["ButtonDescriptionID"]),
            fa("ResWood", Kind::U16, &["Wood"]),
            fa("ResStone", Kind::U16, &["Stone"]),
            fa("ResIron", Kind::U16, &["Iron"]),
            fa("ResLenya", Kind::U16, &["Lenya"]),
            fa("ResAria", Kind::U16, &["Aria"]),
            fa("ResMithril", Kind::U16, &["Moonsilver"]),
            fa("ResFood", Kind::U16, &["Food"]),
            fa("MeshName", Kind::Str(64), &["Handle"]),
            fa("ProductionTime", Kind::U32, &["ResearchTime"]),
        ],
    },
    TableSpec {
        id: 2039,
        name: "ability_string_ids",
        record_size: 4,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("Ability", Kind::U8, &["SkillMajorID"]),
            fa("Specialisation", Kind::U8, &["SkillMinorID"]),
            fa("StringID", Kind::U16, &["TextID"]),
        ],
    },
    TableSpec {
        id: 2040,
        name: "unit_loot",
        record_size: 11,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("UnitID", Kind::U16),
            fa("Count", Kind::U8, &["LootIndex"]),
            f("ItemID1", Kind::U16),
            fa("Chance1", Kind::U8, &["ItemChance1"]),
            f("ItemID2", Kind::U16),
            fa("Chance2", Kind::U8, &["ItemChance2"]),
            f("ItemID3", Kind::U16),
        ],
    },
    TableSpec {
        id: 2041,
        name: "merchants",
        record_size: 4,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[f("MerchantID", Kind::U16), f("UnitID", Kind::U16)],
    },
    TableSpec {
        id: 2042,
        name: "merchant_items",
        record_size: 6,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("MerchantID", Kind::U16),
            f("ItemID", Kind::U16),
            fa("Count", Kind::U16, &["Stock"]),
        ],
    },
    TableSpec {
        id: 2044,
        name: "goods",
        record_size: 3,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("ID", Kind::U8, &["ResourceID"]),
            fa("StringID", Kind::U16, &["TextID"]),
        ],
    },
    TableSpec {
        id: 2047,
        name: "merchant_modifiers",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("MerchantID", Kind::U16),
            fa("ItemCategory", Kind::U8, &["ItemType"]),
            fa("PriceModifier", Kind::U16, &["PriceMultiplier"]),
        ],
    },
    TableSpec {
        id: 2048,
        name: "xp_table",
        record_size: 15,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("Level", Kind::U8),
            f("HealthFactor", Kind::U16),
            f("ManaFactor", Kind::U16),
            fa("XP", Kind::U32, &["ExperienceRequired"]),
            fa("BaseStatMax", Kind::U8, &["AttributePointLimit"]),
            fa("AbilityMax", Kind::U8, &["SkillPointLimit"]),
            fa("WeaponFactor", Kind::U16, &["DamageFactor"]),
            fa("ArmorFactor", Kind::U16, &["ArmorClassFactor"]),
        ],
    },
    TableSpec {
        id: 2049,
        name: "heads",
        record_size: 2,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[fa("ID", Kind::U16, &["HeadID"])],
    },
    TableSpec {
        id: 2050,
        name: "objects",
        record_size: 54,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("ObjectID", Kind::U16),
            fa("StringID", Kind::U16, &["NameID"]),
            f("Flags", Kind::U8),
            f("FlattenMode", Kind::U8),
            fa("OutlineCount", Kind::U8, &["PolygonNum"]),
            // The 41-byte fixed group name (the DTD fixes its length at 41).
            fa("Group", Kind::Str(41), &["Handle"]),
            f("ResourceAmount", Kind::U16),
            // The oracle's names sit at the opposite offsets from the C# map's: the u16 at 50
            // is `Height` and the u16 at 52 is `Width` (measured on every row where they
            // differ). Name-only disagreement, recorded in the E-19 evidence. The old names
            // are *not* aliased: each would be the other field's canonical name.
            f("Height", Kind::U16),
            f("Width", Kind::U16),
        ],
    },
    TableSpec {
        id: 2051,
        name: "npcs",
        record_size: 6,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("ID", Kind::U32, &["NPCID"]),
            fa("StringID", Kind::U16, &["TextID"]),
        ],
    },
    TableSpec {
        id: 2052,
        name: "platforms",
        record_size: 71,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("PlatformID", Kind::U32, &["MapID"]),
            fa("Type", Kind::U8, &["IsPersistent"]),
            fa("Filename", Kind::Str(64), &["Handle"]),
            fa("StringID", Kind::U16, &["NameID"]),
        ],
    },
    TableSpec {
        id: 2053,
        name: "portals",
        record_size: 13,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("PortalID", Kind::U16),
            fa("PlatformID", Kind::U32, &["MapID"]),
            fa("TargetX", Kind::U16, &["PosX"]),
            fa("TargetY", Kind::U16, &["PosY"]),
            fa("Flags", Kind::U8, &["IsDefault"]),
            fa("StringID", Kind::U16, &["NameID"]),
        ],
    },
    TableSpec {
        id: 2054,
        name: "spell_lines",
        record_size: 75,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            // The oracle calls this `ID`; `SpellLineID` stays canonical only because `sf-mod`'s
            // overlay test pins that exact name through `identity_field` (E-19 finding).
            fa("SpellLineID", Kind::U16, &["ID"]),
            fa("StringID", Kind::U16, &["TextID"]),
            f("Flags", Kind::U8),
            fa("MagicBase", Kind::U8, &["MagicType"]),
            f("MinLevel", Kind::U8),
            f("MaxLevel", Kind::U8),
            f("Availability", Kind::U8),
            fa("MeshName", Kind::Str(64), &["UIHandle"]),
            fa("UIExtTTId", Kind::U16, &["DescriptionID"]),
        ],
    },
    TableSpec {
        id: 2055,
        name: "effects",
        record_size: 3,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[f("Effect", Kind::U16), f("Flags", Kind::U8)],
    },
    TableSpec {
        id: 2056,
        name: "spell_line_effects",
        record_size: 6,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("SpellLine", Kind::U16),
            f("Type", Kind::U8),
            f("Count", Kind::U8),
            f("Effect", Kind::U16),
        ],
    },
    TableSpec {
        // **Variable-length**, like 2030: the oracle reads 55 records of
        // `{ObjectID u16, OutlineID u8, bCastShadow u8, Count u8}` + `Count × {X i16, Y i16}`
        // (5×55 + 4×547 = 2,463 bytes exactly, no remainder at all). The 3-byte remainder our
        // old fixed split carried was an artefact of that split. The old `PolygonID u16@2` is
        // now the two bytes `OutlineID u8@2` + `bCastShadow u8@3`; `PolygonID` is kept as an
        // alias of `OutlineID` so a `u16("PolygonID")` read still returns bytes 2..4.
        id: 2057,
        name: "object_outlines",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::OutlinePoints,
        fields: &[
            f("ObjectID", Kind::U16),
            fa("OutlineID", Kind::U8, &["PolygonID"]),
            f("bCastShadow", Kind::U8),
            f("Count", Kind::U8),
        ],
    },
    TableSpec {
        id: 2058,
        name: "descriptions",
        record_size: 4,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("ID", Kind::U16, &["DescriptionID"]),
            fa("StringID", Kind::U16, &["TextID"]),
        ],
    },
    TableSpec {
        id: 2059,
        name: "ext_descriptions",
        record_size: 6,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("ID", Kind::U16, &["ExtDescriptionID"]),
            fa("HeaderStringId", Kind::U16, &["TextID"]),
            fa("TextStringId", Kind::U16, &["ExtTextID"]),
        ],
    },
    TableSpec {
        id: 2061,
        name: "quests",
        record_size: 17,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("QuestID", Kind::U32),
            f("ParentQuestID", Kind::U32),
            fa("bMainQuestFlag", Kind::U8, &["IsMainQuest"]),
            fa("TitleStringID", Kind::U16, &["NameID"]),
            fa("DetailStringID", Kind::U16, &["DescriptionID"]),
            fa("SortOrder", Kind::U32, &["OrderIndex"]),
        ],
    },
    TableSpec {
        id: 2062,
        name: "skill_point_requirements",
        record_size: 9,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("Ability", Kind::U8, &["SkillMajorID"]),
            fa("Level", Kind::U8, &["SkillLevel"]),
            f("Strength", Kind::U8),
            f("Stamina", Kind::U8),
            f("Agility", Kind::U8),
            f("Dexterity", Kind::U8),
            f("Charisma", Kind::U8),
            f("Intelligence", Kind::U8),
            f("Wisdom", Kind::U8),
        ],
    },
    TableSpec {
        id: 2063,
        name: "weapon_types",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("ID", Kind::U16, &["WeaponTypeID"]),
            fa("StringID", Kind::U16, &["NameID"]),
            f("Sharpness", Kind::U8),
        ],
    },
    TableSpec {
        id: 2064,
        name: "weapon_materials",
        record_size: 4,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("ID", Kind::U16, &["WeaponMaterialID"]),
            fa("StringID", Kind::U16, &["NameID"]),
        ],
    },
    TableSpec {
        id: 2065,
        name: "object_loot",
        record_size: 11,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            f("ObjectID", Kind::U16),
            fa("Count", Kind::U8, &["LootIndex"]),
            f("ItemID1", Kind::U16),
            fa("Chance1", Kind::U8, &["ItemChance1"]),
            f("ItemID2", Kind::U16),
            fa("Chance2", Kind::U8, &["ItemChance2"]),
            f("ItemID3", Kind::U16),
        ],
    },
    TableSpec {
        id: 2067,
        name: "hero_spells",
        record_size: 5,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("CreoID", Kind::U16, &["UnitStatsID"]),
            fa("Count", Kind::U8, &["SpellIndex"]),
            f("SpellID", Kind::U16),
        ],
    },
    TableSpec {
        id: 2072,
        name: "item_sets",
        record_size: 4,
        alt_sizes: &[],
        alt_fields: &[],
        layout: Layout::Fixed,
        fields: &[
            fa("SetID", Kind::U8, &["ItemSetID"]),
            fa("StringID", Kind::U16, &["DescriptionID"]),
            fa("Effect", Kind::U8, &["ItemSetType"]),
        ],
    },
];

/// Chunk ids the shipped `GameData.cff` does not carry, `SFCFF.cdt` and `docs/FORMATS.md` §4
/// (correction 3) name: the gaps. No loader of the original opens one of these as game data
/// (`docs/spec/DATA-01.md` DATA-01-24), so a parser must not invent a table layout for an id here.
///
/// **Ours among them:** [`OUR_GAP_TABLES`] - 2033, 2034, 2035 and 2038 are this project's
/// faction building-, unit-, upgrade- and race-body-extension tables (`docs/spec/FACTION-01.md`), read from a *mod's*
/// own `GameData.cff` only; the original sees a free id there and reads no table.
///
/// **Not a gap, so not listed:** 2037. It is free in `GameData.cff` — and this project's
/// race-extension table lives there (`table spec 2037`) — but in a **save** the number is the
/// player database's script-variable page `0x7F5` (DATA-01-23, `crates/sf-save/src/scriptvars.rs`),
/// an id with a meaning, never one a parser may ignore.
pub const GAP_IDS: &[u16] = &[
    2019, 2020, 2021, 2043, 2045, 2046, 2060, 2066, 2068, 2069, 2070, 2071,
];

/// The gap ids above this project gives a **layout** to, in a mod's own `GameData.cff`: the faction
/// building-, unit- and upgrade-extension tables (specs 2033, 2034 and 2035,
/// `docs/spec/FACTION-01.md`). The shipped file has them free and no loader of the original opens
/// them, so a table written there is ours and the original ignores it. `crates/sf-data/tests/database.rs`
/// asserts every id here (and every [`GAP_IDS`] id) is absent from the shipped file.
pub const OUR_GAP_TABLES: &[u16] = &[2033, 2034, 2035, 2038];
