// SPDX-License-Identifier: GPL-3.0-or-later
//! The clan settings a platform's `Ai.lua` gives the strategy AI (AI-01-04).
//!
//! The engine evaluates `script/p<platform>/Ai.lua` in a Lua state of its own (with
//! `script/tool_lua.lua` loaded first) and reads the globals `Clan_<id>` as tables of numbers and
//! sub-tables. The script host does the evaluation (`sf-scriptapi`); the world only keeps the
//! tables it read.

use std::collections::BTreeMap;

/// One field of a clan table.
#[derive(Clone, Debug, PartialEq)]
pub enum AiValue {
    Number(f64),
    Text(String),
    Table(AiTable),
}

/// A Lua table as the AI reads it: fields by key (numeric keys as their decimal text).
pub type AiTable = BTreeMap<String, AiValue>;

/// The `Clan_<id>` tables of one platform.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AiScript {
    pub clans: BTreeMap<u8, AiTable>,
    /// The globals `Random` and `RandomSeed` (`AiHelper.lua`), which the Agressive goal reads
    /// beside its clan table (0x00770CC0).
    pub random: i32,
    pub random_seed: i32,
    /// The `Agressive` and `Defensive` tables of `script/AiFreeGame.lua`, which the multiplayer
    /// goals 7 and 8 read instead of a clan table (AI-01-36).
    pub free_agressive: Option<AiTable>,
    pub free_defensive: Option<AiTable>,
}

impl AiScript {
    /// The table of `clan`, if `Ai.lua` defines one.
    pub fn clan(&self, clan: u8) -> Option<&AiTable> {
        self.clans.get(&clan)
    }

    /// The free game's raid constants, read from `AiFreeGame.lua`'s `Agressive` table the way the
    /// multiplayer Agressive goal's `InitByScript` (0x00775D70) reads them (AI-04). No table at all
    /// (a campaign map's host, a test world) is the seat's baseline [`FreeGameRaid::default`] - the
    /// shipped file's crews with the goal ctor's times; a table replaces the keys it names.
    pub fn free_raid(&self) -> FreeGameRaid {
        self.free_agressive
            .as_ref()
            .map_or_else(FreeGameRaid::default, FreeGameRaid::from_agressive)
    }
}

/// The free game's raid constants: `script/AiFreeGame.lua`'s `Agressive` table as the
/// multiplayer Agressive goal reads it (AI-04; `InitByScript` 0x00775D70, key by key, AI-01-29).
///
/// **The engine's rule per key** (`0x00775D70` read to the end): the key is read as a signed
/// number; a zero - a missing key and a non-numeric one both read as 0, 0x00767A00 - keeps the
/// value the goal's ctor stored (0x00775AD0, each field's initialiser) and logs a "could not read
/// ... default is %i" line. The three times are **Lua seconds in the file and ticks in the goal**
/// (the reader multiplies by 10), so the shipped file's `AttackWaitTime = 600` would mean 6000
/// ticks. `MaximalNumberScoutGroups` below 4 is refused (4 kept). `Range` is clamped to the world
/// size; it and `HomePointRange` are recorded but not used by our seat (which has no scout area).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreeGameRaid {
    /// `MinimalHomePointCrew`: the figures kept at the home point; a wave is the pool above them.
    pub min_home_crew: i32,
    /// `MaximalHomePointCrew`: the readiness formula's denominator.
    pub max_home_crew: i32,
    /// `StandbyCrew`: read from the table and stored, unused by either goal's rule we read.
    pub standby_crew: i32,
    /// `ScoutGroupSize`: one scout group's members.
    pub scout_group_size: i32,
    /// `MaximalNumberScoutGroups`: below the engine's floor of 4 the ctor's 4 stays.
    pub max_scout_groups: i32,
    /// `AlarmedWaitTime` in ticks (the file's seconds x10; 0 keeps the ctor's 300).
    pub alarmed_wait: u32,
    /// `AttackWaitTime` in ticks (x10; 0 keeps the ctor's 12000).
    pub attack_wait: u32,
    /// `AttackFrequency` in ticks (x10; 0 keeps the ctor's 3000).
    pub attack_frequency: u32,
    /// `AttackGroupSize`: a wave's members; 0 means every figure above `min_home_crew`.
    pub attack_group_size: i32,
    /// `Range`: the goal's area around the home point, in cells (the file's value as read).
    pub range: u16,
}

impl Default for FreeGameRaid {
    /// The seat's baseline: the **shipped** `AiFreeGame.lua` (crews 5 / 20, scout group 2, at most
    /// 4 scout groups) with the goal ctor's times and wave size (0x00775AD0: 300 / 12000 / 3000,
    /// 0) and the Range default 0x60. A world whose script host read no table (a campaign map, a
    /// test world) plays these, as the seat did before AI-04 (AI-02-26); a shipped or mod table
    /// replaces them key by key ([`FreeGameRaid::from_agressive`]).
    fn default() -> FreeGameRaid {
        FreeGameRaid {
            min_home_crew: 5,
            max_home_crew: 20,
            standby_crew: 0,
            scout_group_size: 2,
            max_scout_groups: 4,
            alarmed_wait: 300,
            attack_wait: 12_000,
            attack_frequency: 3_000,
            attack_group_size: 0,
            range: 0x60,
        }
    }
}

/// The multiplayer goal's **ctor** values (0x00775AD0: `[0xE]`..`[0x16]`): what `InitByScript`
/// keeps for a key the file leaves out (a missing `MinimalHomePointCrew` reads 0, a missing
/// `MaximalHomePointCrew` 1, the ctor's own 4 for the scout groups and 0 for the scout group size).
fn engine_ctor() -> FreeGameRaid {
    FreeGameRaid {
        min_home_crew: 0,
        max_home_crew: 1,
        standby_crew: 0,
        scout_group_size: 0,
        max_scout_groups: 4,
        alarmed_wait: 300,
        attack_wait: 12_000,
        attack_frequency: 3_000,
        attack_group_size: 0,
        range: 0x60,
    }
}

impl FreeGameRaid {
    /// Read an `Agressive` table with `InitByScript`'s rules (0x00775D70): a key that reads 0
    /// keeps the **ctor's** value (not the seat's baseline - the engine's goal starts from its
    /// ctor), the times are seconds x10, and fewer than four scout groups are refused. `Range`
    /// keeps the file's number (the world-size clamp is the goal's, 0 -> 1, above the map's side ->
    /// the side).
    pub fn from_agressive(table: &AiTable) -> FreeGameRaid {
        let mut out = engine_ctor();
        let keep = |raw: i32, default: i32| if raw == 0 { default } else { raw };
        let ticks = |raw: i32, default: u32| {
            if raw == 0 {
                default
            } else {
                u32::try_from(raw.saturating_mul(10)).unwrap_or(u32::from(u16::MAX))
            }
        };
        out.min_home_crew = keep(int(table, "MinimalHomePointCrew"), out.min_home_crew);
        out.max_home_crew = keep(int(table, "MaximalHomePointCrew"), out.max_home_crew);
        out.standby_crew = keep(int(table, "StandbyCrew"), out.standby_crew);
        out.scout_group_size = keep(int(table, "ScoutGroupSize"), out.scout_group_size);
        let groups = int(table, "MaximalNumberScoutGroups");
        out.max_scout_groups = if groups < out.max_scout_groups {
            out.max_scout_groups
        } else {
            groups
        };
        out.alarmed_wait = ticks(int(table, "AlarmedWaitTime"), out.alarmed_wait);
        out.attack_wait = ticks(int(table, "AttackWaitTime"), out.attack_wait);
        out.attack_frequency = ticks(int(table, "AttackFrequency"), out.attack_frequency);
        out.attack_group_size = keep(int(table, "AttackGroupSize"), out.attack_group_size);
        let range = int(table, "Range");
        if range != 0 {
            out.range = u16::try_from(range).unwrap_or(u16::MAX);
        }
        out
    }
}

/// The integer a field holds, 0 when it is missing or not a number (the engine's parameter
/// reader keeps numbers only and truncates them, 0x00767A00 / 0x0076AA70).
pub fn int(table: &AiTable, key: &str) -> i32 {
    match table.get(key) {
        Some(AiValue::Number(n)) if n.is_finite() => *n as i32,
        _ => 0,
    }
}

/// A sub-table.
pub fn sub<'a>(table: &'a AiTable, key: &str) -> Option<&'a AiTable> {
    match table.get(key) {
        Some(AiValue::Table(t)) => Some(t),
        _ => None,
    }
}

/// A rectangle given as `{x1, y1, x2, y2}`, each pair taken as minimum and maximum.
pub fn rect(table: &AiTable) -> (u16, u16, u16, u16) {
    let clamp = |v: i32| v.clamp(0, i32::from(u16::MAX)) as u16;
    let (x1, y1, x2, y2) = (
        clamp(int(table, "x1")),
        clamp(int(table, "y1")),
        clamp(int(table, "x2")),
        clamp(int(table, "y2")),
    );
    (x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2))
}
