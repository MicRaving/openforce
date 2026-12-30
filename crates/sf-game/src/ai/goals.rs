// SPDX-License-Identifier: GPL-3.0-or-later
//! The goals: what each kind reads from `Ai.lua`, its first-trigger set-up and its decision
//! (AI-01-06 .. AI-01-14).

use std::collections::BTreeMap;

use super::activities::{Activity, Lookout, Scout};
use super::script::{int, rect, sub, AiTable};
use super::{
    ai_flags, status, valid, Area, Clan, ClanAttackRequest, ClanView, Goal, GoalKind, Group,
    HomePoint, ANY_RACE, PLAYER_CLAN,
};
use crate::figure::Cell;
use crate::world::World;

/// Group kinds (the goal's `type` argument of MakeGroup).
pub(crate) mod kind {
    pub const POOL: u8 = 0;
    pub const SCRIPT: u8 = 2;
    pub const SCOUTS: u8 = 5;
    pub const IDLE: u8 = 7;
    pub const ATTACK: u8 = 8;
}

/// Object kinds that do not make a player a target: the bindstone and 0x309 (0x007708E0).
const IGNORED_OBJECTS: [u16; 2] = [0x301, 0x309];

/// The map object type of a creep camp's spawn object (0x0069AF70 keeps the type word 0x9ED as
/// a home point of the multiplayer goals, AI-01-55 / AI-01-60).
const SPAWN_CAMP_OBJECT: u16 = 0x9ED;
/// The group size a goal starts with (0x0076ECE0, 0x00770600).
const DEFAULT_GROUP_SIZE: u8 = 5;
/// The scout's radius into its cell and around its targets (scout `+0x154`).
pub(crate) const SCOUT_RADIUS: u8 = 5;

/// The goal-specific state.
#[derive(Clone, Debug, PartialEq)]
pub enum GoalDetail {
    Plain,
    Nomadic { range: Area },
    Agressive(Box<Agressive>),
    Defensive(Box<Defensive>),
    Script(ScriptGoal),
}

/// One lookout post of a Defensive clan (`Lookout = {Lookout1 = {...}, ...}` in `Ai.lua`,
/// 16 bytes from goal `+0x3C`; 0x00773B20).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LookoutPost {
    /// Where the post stands (`x`, `y`).
    pub cell: Cell,
    /// How many figures watch there (`Groupsize`); a post is only staffed when the pool holds
    /// at least this many.
    pub group_size: u8,
    /// The unit the watchers must be (`UnitId`); 0 ends the list for the first staffing.
    pub unit: u16,
    /// How far from the post a watcher may stand (`Spread`, 5 when absent or 0).
    pub spread: u8,
    /// Whether the watchers fight (`Fight`); a lookout that does not fight runs home to report.
    pub fight: i32,
}

/// The Defensive goal (AI-01-14; ctor 0x007733F0, init from `Ai.lua` 0x00773B20, decision
/// 0x00773630, attack 0x00775810). Times in ticks.
#[derive(Clone, Debug, PartialEq)]
pub struct Defensive {
    /// Whether `Ai.lua` gave the clan a Defensive table.
    pub configured: bool,
    /// `MinimalHomePointCrew` (`+0x30`): read, not used by the decision.
    pub min_crew: u32,
    /// `AlarmedWaitTime` (`+0x34`, 50 from the ctor): how long a lookout waits after an alarm.
    pub alarmed_wait: u32,
    /// `UpdateWaitTime` (`+0x38`, 3000): the posts are manned again at most this often
    /// (0x007738DD `cmp eax, [ebx+0x38]`).
    pub update_wait: u32,
    /// `FirstAttackWaitTime` (`+0xE0`, 12000): the first attack leaves once the enemy has been
    /// ready longer than this (0x00773815 `cmp eax, [ebx+0xE0]`).
    pub first_attack_wait: u32,
    /// `AttackGroupSize` (`+0xE4`, 0 = the whole pool).
    pub attack_size: u32,
    /// `AttackFrequency` (`+0xE8`, 3000).
    pub attack_frequency: u32,
    /// `Range = {x1, y1, x2, y2}` (`+0xEC`): the attack's area; the whole map without it.
    pub range: Area,
    /// The lookout posts, at most ten (`+0x3C`, count `+0xDC`).
    pub posts: Vec<LookoutPost>,
    /// The byte at `+0xF4` (5 from the ctor), saved, read by no code.
    pub saved_byte: u8,
    /// When the posts were last manned (`+0xF8`).
    pub last_staffing: u64,
    /// When the enemy became ready (`+0xFC`, 0 = not yet).
    pub ready_since: u64,
    /// When the last attack left (`+0x100`).
    pub last_attack: u64,
    /// Where a lookout last saw the enemy (`+0x106`, `+0x108`; (0, 0) = nowhere).
    pub alarm_at: Cell,
    /// The stored enemy player slot (`+0x104`): vtable slot 21's answer (0 = none). Not in the
    /// engine's save image; resolved again from the world while the goal is not yet ready.
    pub enemy_player: u16,
}

impl Default for Defensive {
    fn default() -> Self {
        Defensive {
            configured: false,
            min_crew: 0,
            alarmed_wait: 50,
            update_wait: 3_000,
            first_attack_wait: 12_000,
            attack_size: 0,
            attack_frequency: 3_000,
            range: Area::default(),
            posts: Vec::new(),
            saved_byte: 5,
            last_staffing: 0,
            ready_since: 0,
            last_attack: 0,
            alarm_at: Cell::default(),
            enemy_player: 0,
        }
    }
}

/// At most this many lookout posts (0x00773B20: "Too much lookouts").
pub const MAX_LOOKOUTS: usize = 10;
/// A lookout's spread when `Ai.lua` gives none.
const DEFAULT_SPREAD: u8 = 5;
/// The group kind of a lookout group (0x00775570).
pub(crate) const LOOKOUT_KIND: u8 = 9;

/// The Script goal's queue of `ClanAttack` requests (AI-01-13).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptGoal {
    pub queue: Vec<ClanAttackRequest>,
    pub pending: bool,
}

/// The Agressive goal's parameters and clocks (AI-01-10). Times in ticks.
#[derive(Clone, Debug, PartialEq)]
pub struct Agressive {
    /// Whether `Ai.lua` gave the clan an Agressive table.
    pub configured: bool,
    pub min_crew: u32,
    pub max_crew: u32,
    pub standby_crew: u32,
    pub scout_size: u32,
    pub max_scouts: u32,
    pub alarmed_wait: u32,
    pub attack_wait: u32,
    pub attack_frequency: u32,
    pub attack_size: u32,
    pub area: Area,
    pub quadrants: [Area; 4],
    pub no_scout: Vec<Area>,
    /// `Random` and `RandomSeed` from `AiHelper.lua`.
    pub random: i32,
    pub seed: u16,
    /// Quadrants whose scouts came home.
    pub done: [bool; 4],
    /// When the first scouts left (0 = not yet).
    pub scouts_since: u64,
    /// When the last wave left (0 = none yet).
    pub last_wave: u64,
    /// Whether the enemy is ready to be scouted (`+0xFC`; not saved, so a load asks again).
    pub ready: bool,
    /// Two words the save carries that no code read here changes: the byte at `+0xB8` (5 from
    /// the ctor) and the word at `+0xBC` (4) (SAVE-01-T7).
    pub saved_byte: u8,
    pub saved_word: u32,
    /// The stored enemy player slot (`+0xF8`): vtable slot 21's answer (0 = none), stored by
    /// the init (0x00770CC0 / 0x00775D70 call slot 21) and asked again by the decision only
    /// while the goal is not yet ready and the slot is not live.
    pub enemy_player: u16,
}

impl Default for Agressive {
    fn default() -> Self {
        Agressive {
            configured: false,
            min_crew: 0,
            max_crew: 1,
            standby_crew: 0,
            scout_size: 0,
            max_scouts: 4,
            alarmed_wait: 300,
            attack_wait: 12_000,
            attack_frequency: 3_000,
            attack_size: 0,
            area: Area::default(),
            quadrants: [Area::default(); 4],
            no_scout: Vec::new(),
            random: 0,
            seed: 0,
            done: [false; 4],
            scouts_since: 0,
            last_wave: 0,
            ready: false,
            saved_byte: 5,
            saved_word: 4,
            enemy_player: 0,
        }
    }
}

/// A goal with only its pool (the Default ctor 0x0076BD30).
pub(crate) fn empty_goal(kind: GoalKind) -> Goal {
    let mut groups = BTreeMap::new();
    groups.insert(0, Group::new(kind::POOL, 0, Activity::None));
    Goal {
        kind,
        pool: 0,
        groups,
        group_size: DEFAULT_GROUP_SIZE,
        initialized: false,
        joins: 0,
        detail: GoalDetail::Plain,
    }
}

fn clamp_u16(v: i32) -> u16 {
    v.clamp(0, i32::from(u16::MAX)) as u16
}

/// The Defensive goal's init from `Ai.lua` (0x00773B20). The clan entry starts with home (0, 0)
/// and range 10 (the ctor 0x007733F0); a table whose `Goal` is not 5 changes nothing more.
fn read_defensive(
    table: Option<&AiTable>,
    kind: GoalKind,
    clan: &mut Clan,
    size: u16,
    mp_home: Option<Cell>,
) -> Defensive {
    let mut d = Defensive {
        range: Area {
            min: Cell::default(),
            max: Cell::new(size, size),
        },
        ..Defensive::default()
    };
    clan.home = HomePoint::default();
    // The multiplayer goal takes its home point from the map's spawn camps (0x00777A10 with
    // 0x0076C990, AI-01-60) before it reads its table, and has none of the campaign's key.
    if let Some(home) = mp_home {
        clan.home.cell = home;
    }
    // The multiplayer goal reads its file's table without the `Goal` check (AI-01-36).
    let Some(t) = table.filter(|t| kind == GoalKind::DefensiveMp || int(t, "Goal") == 5) else {
        return d;
    };
    d.configured = true;
    let set = |v: i32, slot: &mut u32| {
        if v != 0 {
            *slot = v as u32;
        }
    };
    set(int(t, "MinimalHomePointCrew"), &mut d.min_crew);
    set(
        int(t, "AlarmedWaitTime").wrapping_mul(10),
        &mut d.alarmed_wait,
    );
    set(
        int(t, "UpdateWaitTime").wrapping_mul(10),
        &mut d.update_wait,
    );
    set(
        int(t, "FirstAttackWaitTime").wrapping_mul(10),
        &mut d.first_attack_wait,
    );
    set(int(t, "AttackGroupSize"), &mut d.attack_size);
    set(
        int(t, "AttackFrequency").wrapping_mul(10),
        &mut d.attack_frequency,
    );
    let home_range = int(t, "HomePointRange");
    if home_range != 0 {
        clan.home.range = home_range as u8;
    }
    // `Range` counts only as a table whose four corners are all at least 1; each pair is taken
    // as minimum and maximum. The engine asserts when a pair is equal (GdAiGoalDefensive.cpp
    // 0xc5/0xc6); sf-game takes the equal value for both.
    if let Some(r) = sub(t, "Range") {
        let (x1, x2, y1, y2) = (int(r, "x1"), int(r, "x2"), int(r, "y1"), int(r, "y2"));
        if x1 >= 1 && x2 >= 1 && y1 >= 1 && y2 >= 1 {
            let pair = |a: i32, b: i32| ((a.min(b) as u16), (a.max(b) as u16));
            let (xa, xb) = pair(x1, x2);
            let (ya, yb) = pair(y1, y2);
            d.range = Area {
                min: Cell::new(xa, ya),
                max: Cell::new(xb, yb),
            };
        }
    }
    if mp_home.is_none() {
        let mut home = sub(t, "HomePoint")
            .map(|h| (int(h, "x") as u16, int(h, "y") as u16))
            .unwrap_or((0, 0));
        if home == (0, 0) {
            home = (size / 2, size / 2);
        }
        clan.home.cell = Cell::new(home.0, home.1);
    }
    let enemy = sub(t, "Enemy").map_or(0, |e| int(e, "Clan"));
    clan.enemy = if (1..=32).contains(&enemy) {
        enemy as u8
    } else {
        PLAYER_CLAN
    };
    if let Some(posts) = sub(t, "Lookout") {
        // `Lookout1`, `Lookout2`, ... are manned in that order (0x00773A40 reads the posts as an
        // array); the Lua table's keys are not necessarily in numeric order in a map.
        let mut ordered: Vec<(&String, &super::AiValue)> = posts.iter().collect();
        ordered.sort_by_key(|(key, _)| {
            key.strip_prefix("Lookout")
                .and_then(|n| n.parse::<u32>().ok())
                .or_else(|| key.parse::<u32>().ok())
                .unwrap_or(u32::MAX)
        });
        for (_, p) in ordered {
            let super::AiValue::Table(p) = p else {
                continue;
            };
            let spread = match int(p, "Spread") {
                0 => DEFAULT_SPREAD,
                s => s as u8,
            };
            d.posts.push(LookoutPost {
                cell: Cell::new(int(p, "x") as u16, int(p, "y") as u16),
                group_size: int(p, "Groupsize") as u8,
                unit: int(p, "UnitId") as u16,
                spread,
                fight: int(p, "Fight"),
            });
            if d.posts.len() >= MAX_LOOKOUTS {
                break;
            }
        }
    }
    d
}

/// Split an area into its four quadrants around the middle (0x00770CC0): top-left, top-right,
/// bottom-left, bottom-right.
fn quadrants(a: Area) -> [Area; 4] {
    let mx = a.min.x + (a.max.x - a.min.x) / 2;
    let my = a.min.y + (a.max.y - a.min.y) / 2;
    let q = |x0: u16, y0: u16, x1: u16, y1: u16| Area {
        min: Cell::new(x0.min(x1), y0.min(y1)),
        max: Cell::new(x0.max(x1), y0.max(y1)),
    };
    [
        q(a.min.x, a.min.y, mx, my),
        q(a.max.x, a.min.y, mx, my),
        q(a.min.x, a.max.y, mx, my),
        q(a.max.x, a.max.y, mx, my),
    ]
}

impl World {
    /// Make a goal of `kind` for `clan` and read its `Ai.lua` parameters (the goal ctors and
    /// their init from the script, AI-01-04).
    pub(crate) fn make_goal(&mut self, id: u8, clan: &mut Clan, kind: GoalKind) -> Goal {
        let mut goal = empty_goal(kind);
        // The multiplayer goals read the free game's own table file instead of the clan table
        // (AI-01-36, 0x00775D70 / 0x00777A10).
        let table: Option<AiTable> = match kind {
            GoalKind::AgressiveMp => self.ai.script.free_agressive.clone(),
            GoalKind::DefensiveMp => self.ai.script.free_defensive.clone(),
            _ => self.ai.script.clan(id).cloned(),
        };
        let size = self.grid.size();
        match kind {
            GoalKind::Idle => {
                if let Some(p) = goal.groups.get_mut(&0) {
                    p.size = DEFAULT_GROUP_SIZE;
                }
            }
            GoalKind::Nomadic => {
                let mut range = Area {
                    min: Cell::default(),
                    max: Cell::new(size, size),
                };
                if let Some(t) = table.as_ref().filter(|t| int(t, "Goal") == 3) {
                    if let Some(r) = sub(t, "NomadicRange") {
                        let (x0, y0, x1, y1) = rect(r);
                        if (x0, y0, x1, y1) != (0, 0, 0, 0) && x0 != x1 && y0 != y1 {
                            range = Area {
                                min: Cell::new(x0, y0),
                                max: Cell::new(x1, y1),
                            };
                        }
                    }
                }
                goal.detail = GoalDetail::Nomadic { range };
            }
            GoalKind::Agressive | GoalKind::AgressiveMp => {
                let a = self.read_agressive(id, table.as_ref(), kind, clan, size);
                if let Some(p) = goal.groups.get_mut(&0) {
                    p.size = DEFAULT_GROUP_SIZE;
                }
                goal.detail = GoalDetail::Agressive(Box::new(a));
            }
            GoalKind::Defensive | GoalKind::DefensiveMp => {
                let mp_home = (kind == GoalKind::DefensiveMp).then(|| self.mp_home_point(id, size));
                let d = read_defensive(table.as_ref(), kind, clan, size, mp_home);
                if let Some(p) = goal.groups.get_mut(&0) {
                    p.size = DEFAULT_GROUP_SIZE;
                }
                goal.detail = GoalDetail::Defensive(Box::new(d));
            }
            GoalKind::Script => {
                if let Some(p) = goal.groups.get_mut(&0) {
                    p.size = 0xFF;
                }
                goal.detail = GoalDetail::Script(ScriptGoal::default());
            }
            _ => {}
        }
        goal
    }

    /// The home point of a multiplayer goal 7 / 8 clan (0x00775D70 / 0x00777A10 with 0x0076C990
    /// -> 0x0069AF70, AI-01-55 / AI-01-60): the AI tool's homepoint list is every map object of
    /// type 0x9ED (the creep camps' spawn object) in cell order, y outer then x inner; the clan's
    /// entry is index `clan - 2`. An entry of (0, 0) or none logs "No Homepoint for clan %i" and
    /// takes the map's middle (size / 2 on both axes). The shipped `AiFreeGame.lua` names no
    /// HomePoint key: the list is the only source of these goals' home.
    fn mp_home_point(&self, id: u8, size: u16) -> Cell {
        let mut camps: Vec<Cell> = self
            .map_objects
            .iter()
            .filter(|o| o.kind == SPAWN_CAMP_OBJECT)
            .map(|o| o.cell)
            .collect();
        camps.sort_by_key(|c| (c.y, c.x));
        match camps.get(usize::from(id.saturating_sub(2))) {
            Some(&c) if c != Cell::default() => c,
            _ => Cell::new(size / 2, size / 2),
        }
    }

    /// The Agressive goal's init from `Ai.lua` (0x00770CC0); a Defensive table is read with the
    /// keys the two share (AI-01-14, draft).
    fn read_agressive(
        &self,
        id: u8,
        table: Option<&AiTable>,
        kind: GoalKind,
        clan: &mut Clan,
        size: u16,
    ) -> Agressive {
        let mut a = Agressive::default();
        clan.home = HomePoint::default();
        let mp_home = (kind == GoalKind::AgressiveMp).then(|| self.mp_home_point(id, size));
        if let Some(home) = mp_home {
            clan.home.cell = home;
        }
        // A campaign goal counts its table only when its `Goal` names it; the multiplayer goal
        // reads its file's table whatever it holds (AI-01-36).
        let Some(t) = table.filter(|t| kind == GoalKind::AgressiveMp || int(t, "Goal") == 4) else {
            return a;
        };
        a.configured = true;
        let set = |v: i32, slot: &mut u32| {
            if v != 0 {
                *slot = v.max(0) as u32;
            }
        };
        set(int(t, "MinimalHomePointCrew"), &mut a.min_crew);
        set(int(t, "MaximalHomePointCrew"), &mut a.max_crew);
        set(int(t, "StandbyCrew"), &mut a.standby_crew);
        set(int(t, "ScoutGroupSize"), &mut a.scout_size);
        let scouts = int(t, "MaximalNumberScoutGroups");
        if scouts >= 4 {
            a.max_scouts = scouts as u32;
        }
        set(
            int(t, "AlarmedWaitTime").saturating_mul(10),
            &mut a.alarmed_wait,
        );
        set(
            int(t, "AttackWaitTime").saturating_mul(10),
            &mut a.attack_wait,
        );
        set(
            int(t, "AttackFrequency").saturating_mul(10),
            &mut a.attack_frequency,
        );
        set(int(t, "AttackGroupSize"), &mut a.attack_size);
        let range = match int(t, "Range") {
            0 if !t.contains_key("Range") => 0x60,
            0 => 1,
            r => r.min(i32::from(size)),
        };
        let home_range = int(t, "HomePointRange");
        if home_range != 0 {
            clan.home.range = home_range.clamp(0, 255) as u8;
        }
        if mp_home.is_none() {
            let mut home = sub(t, "HomePoint")
                .map(|h| (clamp_u16(int(h, "x")), clamp_u16(int(h, "y"))))
                .unwrap_or((0, 0));
            if home == (0, 0) {
                home = (size / 2, size / 2);
            }
            clan.home.cell = Cell::new(home.0.min(size), home.1.min(size));
        }
        let area = sub(t, "AreaRange").map(rect).and_then(|(x0, y0, x1, y1)| {
            let usable = (x0, y0, x1, y1) != (0, 0, 0, 0)
                && x0 != x1
                && y0 != y1
                && x0 <= size
                && y0 <= size;
            usable.then(|| Area {
                min: Cell::new(x0, y0),
                max: Cell::new(x1.min(size), y1.min(size)),
            })
        });
        a.area = area.unwrap_or_else(|| {
            // Without an area: the home point and the range (draft: the engine's split of this
            // case, 0x00770CC0 lines 524..710, is taken as the same middle split).
            let r = range;
            let c = clan.home.cell;
            let lo = |v: u16| clamp_u16(i32::from(v) - r).min(size);
            let hi = |v: u16| clamp_u16(i32::from(v) + r).min(size);
            Area {
                min: Cell::new(lo(c.x), lo(c.y)),
                max: Cell::new(hi(c.x), hi(c.y)),
            }
        });
        a.quadrants = quadrants(a.area);
        if let Some(areas) = sub(t, "NoScoutAreas") {
            for r in areas.values() {
                let super::AiValue::Table(r) = r else {
                    continue;
                };
                let (x0, y0, x1, y1) = rect(r);
                if x0 == x1 || y0 == y1 {
                    continue;
                }
                let area = Area {
                    min: Cell::new(x0, y0),
                    max: Cell::new(x1, y1),
                };
                if area.contains(clan.home.cell) || x1 > size || y1 > size {
                    continue;
                }
                a.no_scout.push(area);
                if a.no_scout.len() >= 10 {
                    break;
                }
            }
        }
        let enemy = sub(t, "Enemy").map_or(0, |e| int(e, "Clan"));
        clan.enemy = if (1..=32).contains(&enemy) {
            enemy as u8
        } else {
            PLAYER_CLAN
        };
        // The Agressive init stores vtable slot 21's answer at +0xF8 right after reading the
        // enemy clan (0x00770CC0 and 0x00775D70 both call it): 0 when a multiplayer team has no
        // player with a special object yet; the decision asks again while the slot is not live
        // and the goal is not ready. The Defensive init (0x00773B20 / 0x00777A10) calls no such
        // slot; its stored word stays 0 until the first decision.
        a.enemy_player = self.resolve_enemy_slot(clan.enemy, kind == GoalKind::AgressiveMp);
        a.random = self.ai.script.random;
        a.seed = clamp_u16(self.ai.script.random_seed);
        a
    }

    /// Read the `Ai.lua` parameters of every goal again, keeping the goals' state: what the
    /// engine's load does when it makes each saved goal anew before reading its record
    /// (0x00768330 -> SetStrategyGoal, then slot 3). The saved parts (the quadrants, the done
    /// flags, the clocks, the groups) stay as they are.
    pub(crate) fn reread_ai_script(&mut self) {
        let ids: Vec<u8> = self.ai.clans.keys().copied().collect();
        for id in ids {
            let Some(mut clan) = self.ai.clans.remove(&id) else {
                continue;
            };
            let kind = clan.goal.kind;
            let fresh = self.make_goal(id, &mut clan, kind);
            match (&mut clan.goal.detail, fresh.detail) {
                (GoalDetail::Nomadic { range }, GoalDetail::Nomadic { range: new }) => *range = new,
                (GoalDetail::Agressive(a), GoalDetail::Agressive(new)) => {
                    let kept = Agressive {
                        quadrants: a.quadrants,
                        done: a.done,
                        scouts_since: a.scouts_since,
                        last_wave: a.last_wave,
                        ready: a.ready,
                        saved_byte: a.saved_byte,
                        saved_word: a.saved_word,
                        ..*new
                    };
                    **a = kept;
                }
                (GoalDetail::Defensive(d), GoalDetail::Defensive(new)) => {
                    let kept = Defensive {
                        saved_byte: d.saved_byte,
                        last_staffing: d.last_staffing,
                        ready_since: d.ready_since,
                        last_attack: d.last_attack,
                        alarm_at: d.alarm_at,
                        ..*new
                    };
                    **d = kept;
                }
                _ => {}
            }
            let world_rng = match &clan.goal.detail {
                GoalDetail::Agressive(a) => a.random != 0,
                _ => false,
            };
            for g in clan.goal.groups.values_mut() {
                if let Activity::Scout(s) = &mut g.activity {
                    s.world_rng = world_rng;
                }
            }
            self.ai.clans.insert(id, clan);
        }
    }

    /// The first trigger (slot 19).
    pub(crate) fn goal_init(&mut self, view: &ClanView, goal: &mut Goal) {
        match goal.kind {
            GoalKind::Idle | GoalKind::Nomadic => {
                let pool = goal.pool;
                let first = goal.groups.get(&pool).and_then(|p| {
                    p.members
                        .iter()
                        .copied()
                        .find(|&m| self.figure(m).is_some_and(valid))
                });
                if let Some(m) = first {
                    let race = self.figure(m).map_or(ANY_RACE, |f| f.race);
                    let n = self
                        .battle
                        .as_ref()
                        .and_then(|r| r.race(race))
                        .map_or(0, |r| r.group_size_max);
                    goal.group_size = n;
                    if let Some(p) = goal.groups.get_mut(&pool) {
                        p.size = n;
                    }
                }
            }
            GoalKind::Agressive | GoalKind::AgressiveMp => {
                let pool = goal.pool;
                self.set_group_activity(goal, pool, Activity::idle());
            }
            GoalKind::Defensive | GoalKind::DefensiveMp => self.defensive_init(view, goal),
            _ => {}
        }
    }

    /// The decision (slot 20).
    pub(crate) fn goal_decision(&mut self, view: &ClanView, clan: &mut Clan) {
        match clan.goal.kind {
            GoalKind::Idle => self.idle_decision(&mut clan.goal),
            GoalKind::Nomadic => self.nomadic_decision(&mut clan.goal),
            GoalKind::Agressive | GoalKind::AgressiveMp => self.agressive_decision(view, clan),
            GoalKind::Defensive | GoalKind::DefensiveMp => self.defensive_decision(view, clan),
            _ => {}
        }
    }

    // ---- Defensive (AI-01-14) ----

    /// The first trigger (0x00773A40): the pool idles about the home point, and the posts are
    /// manned in order, each watcher put straight onto its post, until a post finds no watcher,
    /// a post names no unit or ten are manned; the staffing time is stamped.
    fn defensive_init(&mut self, view: &ClanView, goal: &mut Goal) {
        let pool = goal.pool;
        self.set_group_activity(goal, pool, Activity::idle());
        let GoalDetail::Defensive(mut d) = std::mem::replace(&mut goal.detail, GoalDetail::Plain)
        else {
            return;
        };
        for (n, post) in d.posts.clone().iter().enumerate() {
            if post.unit == 0 || !self.man_post(view, goal, &d, post, n as u8, false) {
                break;
            }
        }
        d.last_staffing = self.tick;
        goal.detail = GoalDetail::Defensive(d);
    }

    /// Man post `n` (0x00775570): when the pool holds at least the post's group size, its
    /// members of the post's unit (lowest ids first, at most the group size) form a lookout group
    /// (kind 9). The group's first trigger runs at once. False when nobody fits.
    fn man_post(
        &mut self,
        view: &ClanView,
        goal: &mut Goal,
        d: &Defensive,
        post: &LookoutPost,
        n: u8,
        walk: bool,
    ) -> bool {
        let pool = goal.pool;
        let pooled: Vec<u16> = goal
            .groups
            .get(&pool)
            .map(|p| p.members.iter().copied().collect())
            .unwrap_or_default();
        if usize::from(post.group_size) > pooled.len() {
            return false;
        }
        let fitting: Vec<u16> = pooled
            .into_iter()
            .filter(|&m| self.figure(m).is_some_and(|f| f.unit_id == post.unit))
            .take(usize::from(post.group_size))
            .collect();
        if fitting.is_empty() {
            return false;
        }
        let lookout = Lookout::new(post, d.alarmed_wait, n, walk);
        let id = self.make_group(
            goal,
            LOOKOUT_KIND,
            post.group_size,
            Activity::Lookout(Box::new(lookout)),
        );
        for m in fitting {
            self.group_move(goal, m, pool, id);
        }
        let status = self.group_setup(view, goal, id);
        if let Some(g) = goal.groups.get_mut(&id) {
            g.status = status;
        }
        true
    }

    /// The Defensive decision (0x00773630).
    fn defensive_decision(&mut self, view: &ClanView, clan: &mut Clan) {
        let GoalDetail::Defensive(mut d) =
            std::mem::replace(&mut clan.goal.detail, GoalDetail::Plain)
        else {
            return;
        };
        let now = self.tick;
        let pool = clan.goal.pool;
        let leader = clan.goal.groups.get(&pool).map_or(0, |p| p.leader);
        let alarmed = self
            .figure(leader)
            .is_some_and(|f| valid(f) && f.ai_flags & ai_flags::ALARMED != 0);
        let mut ready_due = false;
        if d.ready_since == 0 {
            let mp = clan.goal.kind == GoalKind::DefensiveMp;
            match self.enemy_ready_stored(clan.enemy, mp, &mut d.enemy_player) {
                None => {
                    clan.goal.detail = GoalDetail::Defensive(d);
                    return;
                }
                Some(true) => d.ready_since = now,
                Some(false) => {}
            }
        } else {
            // The first attack leaves once the enemy has been ready longer than
            // `FirstAttackWaitTime` (0x00773815 compares goal +0xE0).
            ready_due = u64::from(d.first_attack_wait) < now.saturating_sub(d.ready_since);
        }
        // Which posts are manned, and what their watchers saw.
        let mut manned = [false; 256];
        for g in clan.goal.groups.values() {
            if let Activity::Lookout(l) = &g.activity {
                if let Some(m) = manned.get_mut(usize::from(l.number)) {
                    *m = true;
                }
                if l.enemy_at != Cell::default() {
                    d.alarm_at = l.enemy_at;
                }
            }
        }
        let update_due =
            d.last_staffing != 0 && now.saturating_sub(d.last_staffing) > u64::from(d.update_wait);
        if update_due && !alarmed {
            for (n, post) in d.posts.clone().iter().enumerate() {
                if post.unit == 0 || manned.get(n).copied().unwrap_or(true) {
                    continue;
                }
                if !self.man_post(view, &mut clan.goal, &d, post, n as u8, true) {
                    break;
                }
                d.last_staffing = now;
            }
        }
        if alarmed {
            if d.alarm_at != Cell::default() {
                let at = d.alarm_at;
                self.defensive_attack(view, &mut clan.goal, &mut d, at);
                d.alarm_at = Cell::default();
            } else {
                self.defensive_attack(view, &mut clan.goal, &mut d, Cell::default());
            }
        } else if ready_due {
            self.defensive_attack(view, &mut clan.goal, &mut d, Cell::default());
        }
        clan.goal.detail = GoalDetail::Defensive(d);
    }

    /// The Defensive attack (0x00775810): with a target, or once `AttackFrequency` has passed
    /// since the last one, `AttackGroupSize` pool members (all of them when 0; none when the pool
    /// holds fewer) march as an attack group (kind 8) on the target, else on the enemy.
    fn defensive_attack(
        &mut self,
        view: &ClanView,
        goal: &mut Goal,
        d: &mut Defensive,
        target: Cell,
    ) {
        let now = self.tick;
        let due = target != Cell::default()
            || d.last_attack == 0
            || now.saturating_sub(d.last_attack) >= u64::from(d.attack_frequency);
        if !due {
            return;
        }
        let pool_len = goal.groups.get(&goal.pool).map_or(0, |p| p.members.len()) as u32;
        let size = match d.attack_size {
            0 => pool_len,
            s if s <= pool_len => s,
            _ => return,
        };
        let size = size.min(255) as u8;
        if size == 0 {
            return;
        }
        let mut activity = Activity::attack(view.enemy, d.range);
        if let Activity::Attack { preset, .. } = &mut activity {
            *preset = target;
        }
        let id = self.make_group(goal, kind::ATTACK, size, activity);
        self.fill_wave(goal, id, size);
        self.form_wave(goal, id);
        d.last_attack = now;
    }

    /// Idle (0x0076EDA0): the pool is cut into groups of the group size; empty groups go.
    fn idle_decision(&mut self, goal: &mut Goal) {
        let size = goal.group_size.max(1);
        while goal
            .groups
            .get(&goal.pool)
            .is_some_and(|p| !p.members.is_empty())
        {
            let id = self.make_group(goal, kind::IDLE, size, Activity::idle());
            let before = goal.groups.get(&goal.pool).map_or(0, |p| p.members.len());
            self.fill_lowest(goal, id, size);
            let after = goal.groups.get(&goal.pool).map_or(0, |p| p.members.len());
            if after >= before {
                break;
            }
        }
        let count = goal.groups.len();
        for id in 0..count {
            let Ok(id) = u8::try_from(id) else {
                break;
            };
            if id != goal.pool && goal.groups.get(&id).is_some_and(|g| g.members.is_empty()) {
                self.dissolve(goal, id);
            }
        }
    }

    /// Nomadic (0x0076F0E0).
    fn nomadic_decision(&mut self, goal: &mut Goal) {
        let size = goal.group_size.max(1);
        let pool = goal.pool;
        let pool_len = |g: &Goal| g.groups.get(&g.pool).map_or(0, |p| p.members.len());
        if goal.groups.len() == 1 {
            if pool_len(goal) != 0 {
                let id = self.make_group(goal, kind::IDLE, size, Activity::stroll());
                self.fill_near(goal, id, size);
            }
            return;
        }
        let ids: Vec<u8> = goal.groups.keys().copied().collect();
        for &id in &ids {
            if id == pool || goal.groups.get(&id).map_or(0, |g| g.status) != status::TOO_BIG {
                continue;
            }
            while goal
                .groups
                .get(&id)
                .is_some_and(|g| g.members.len() > usize::from(size))
            {
                let Some(&m) = goal.groups.get(&id).and_then(|g| g.members.iter().next()) else {
                    break;
                };
                if !self.group_move(goal, m, id, pool) {
                    if let Some(g) = goal.groups.get_mut(&id) {
                        g.members.remove(&m);
                    }
                }
            }
        }
        for &id in &ids {
            if id == pool || goal.groups.get(&id).map_or(0, |g| g.status) != status::TOO_SMALL {
                continue;
            }
            let pooled: Vec<u16> = goal
                .groups
                .get(&pool)
                .map(|p| p.members.iter().copied().collect())
                .unwrap_or_default();
            for m in pooled {
                let Some(g) = goal.groups.get(&id) else {
                    break;
                };
                if g.members.len() > usize::from(size) {
                    break;
                }
                let (lc, ls) = (g.leader_cell, g.leader_speed);
                if self.near_leader(m, lc, ls, 10) {
                    self.group_move(goal, m, pool, id);
                }
            }
        }
        while pool_len(goal) > 1 {
            let before = pool_len(goal);
            let id = self.make_group(goal, kind::IDLE, size, Activity::stroll());
            self.fill_near(goal, id, size);
            if pool_len(goal) >= before {
                break;
            }
        }
    }

    /// Whether a member may join a group: within `d^2 < limit` of the leader's cell, or of
    /// nearly the leader's walk speed (0x0076D2D0, 0x0076F0E0).
    fn near_leader(&self, index: u16, cell: Cell, speed: u16, limit: i32) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        let (dx, dy) = (
            i32::from(f.cell.x) - i32::from(cell.x),
            i32::from(f.cell.y) - i32::from(cell.y),
        );
        dx * dx + dy * dy < limit
            || (i32::from(speed) - i32::from(f.stats.walk_speed().max())).abs() < 10
    }

    /// The stroll selector (0x0076D2D0).
    fn fill_near(&mut self, goal: &mut Goal, id: u8, size: u8) {
        let pool = goal.pool;
        let pooled: Vec<u16> = goal
            .groups
            .get(&pool)
            .map(|p| p.members.iter().copied().collect())
            .unwrap_or_default();
        for m in pooled {
            let Some(g) = goal.groups.get(&id) else {
                return;
            };
            if g.members.is_empty() {
                self.group_move(goal, m, pool, id);
                continue;
            }
            if g.members.len() >= usize::from(size) {
                return;
            }
            let (lc, ls) = (g.leader_cell, g.leader_speed);
            if self.near_leader(m, lc, ls, 5) {
                self.group_move(goal, m, pool, id);
            }
        }
    }

    /// Whether the enemy is ready to be scouted and attacked (0x007708E0 / 0x00773630 head),
    /// against the goal's stored enemy player slot (`+0xF8` / `+0x104`): an AI clan below 28 is
    /// ready at once; a player team needs the stored slot to be a live player whose
    /// special-object list holds an object other than 0x301 / 0x309. While the stored slot is
    /// not live the decision asks vtable slot 21 again and stores the answer; `None` is that
    /// answer being no live player either (the decision returns at once). Once the slot is live
    /// it is kept even when the player holds nothing - and once ready the callers never ask
    /// again, so a player who loses the last monument stays the target.
    fn enemy_ready_stored(&self, enemy: u8, mp: bool, slot: &mut u16) -> Option<bool> {
        if enemy < PLAYER_CLAN {
            return Some(true);
        }
        if !self.player_slot_live(*slot) {
            *slot = self.resolve_enemy_slot(enemy, mp);
            if !self.player_slot_live(*slot) {
                return None;
            }
        }
        Some(self.player_holds_objects(*slot))
    }

    /// The enemy player a goal's wave acts for: the slot the goal stored (kept even after the
    /// player's objects are gone), or, when no slot is stored (a goal made without its detail,
    /// or a loaded Defensive goal, whose stored word is not in the engine's save image), the
    /// slot 21 answer for the goal's kind.
    pub(crate) fn goal_enemy_player(&self, goal: &Goal, enemy: u8) -> Option<u16> {
        let stored = match &goal.detail {
            GoalDetail::Agressive(a) => a.enemy_player,
            GoalDetail::Defensive(d) => d.enemy_player,
            _ => 0,
        };
        if stored != 0 {
            return Some(stored);
        }
        self.enemy_player(enemy, goal.kind)
    }

    /// The players of team `team`, ascending (the engine walks its player slots in order), by
    /// their team byte (the record's `+0x14E`, MP-02-01): every player the lobby gave one, and
    /// the campaign player at byte 0 when it has none ([trace T-001]: its avatar's clan is
    /// 28 = 0x1C + 0). A computer seat the lobby did not name is in no team here, so a
    /// single-player free game's camps hunt the one human as before teams. The hostility
    /// tests' default (every owner its own clan, [`World::clan_of`]) is a different question
    /// and keeps its own default.
    fn team_players(&self, team: u8) -> Vec<u16> {
        let mut owners: std::collections::BTreeMap<u16, u8> = self.player_clans.clone();
        if !owners.contains_key(&super::CAMPAIGN_PLAYER)
            && self.player_present(super::CAMPAIGN_PLAYER)
        {
            owners.insert(super::CAMPAIGN_PLAYER, 0);
        }
        owners
            .into_iter()
            .filter(|&(o, byte)| o != 0 && byte == team)
            .map(|(o, _)| o)
            .collect()
    }

    /// Whether a player has anything of its own in the world (a figure or an object): the
    /// seat of the campaign player (owner 1, team byte 0) when the lobby table does not name
    /// it. A released campaign player has nothing left (its figures changed owner and its
    /// objects are gone).
    fn player_present(&self, owner: u16) -> bool {
        self.figures()
            .any(|(_, f)| !f.is_free() && f.owner == owner)
            || self.rts.monuments.values().any(|m| m.owner == owner)
    }

    /// Whether a player holds an object the goals count (0x006A27A0's list, less the ignored
    /// kinds - the readiness test of 0x007708E0).
    fn player_holds_objects(&self, owner: u16) -> bool {
        self.rts
            .monuments
            .values()
            .any(|m| m.owner == owner && !IGNORED_OBJECTS.contains(&m.kind))
    }

    /// Whether a player holds any object of its special-object list (the player record's vector
    /// at `+0x151`, 0x006A27A0 / GetMonumentList: the claimed monuments and owned bindstones).
    /// The multiplayer goals' slot 21 (0x00775C80 / 0x00777920) reads only whether that list is
    /// empty - no kind is filtered there, unlike the readiness test (0x007708E0 drops 0x301 and
    /// 0x309).
    fn player_owns_special_object(&self, owner: u16) -> bool {
        self.rts.monuments.values().any(|m| m.owner == owner)
    }

    /// Whether a player slot is a live player for vtable slot 21: the player record's live
    /// byte +10. Ours: a seat of the lobby's table (`player_clans`), or the campaign player
    /// (owner 1, byte 0) while it has anything of its own in the world.
    fn player_slot_live(&self, slot: u16) -> bool {
        if slot == 0 || slot >= 200 {
            return false;
        }
        self.player_clans.contains_key(&slot)
            || slot == super::CAMPAIGN_PLAYER && self.player_present(slot)
    }

    /// Vtable slot 21 of a goal (the player a player-clan enemy names), without the stored
    /// value: clan `0x1C + t` (`Player`, `Player2`, ... of `AiHelper.lua`) walks the player slots
    /// of team byte `t` (`+0x14E`, 0xFF for slot 0) and takes the first live slot. The campaign
    /// goals - Agressive 0x00770BF0, Defensive 0x007739B0 - have **no object test**; the
    /// multiplayer goals - AgressiveMP 0x00775C80, DefensiveMP 0x00777920 - require the
    /// player's special-object list not empty (0x006A27A0, any kind). 0 when none.
    fn resolve_enemy_slot(&self, enemy: u8, mp: bool) -> u16 {
        let Some(team) = enemy.checked_sub(PLAYER_CLAN) else {
            return 0;
        };
        self.team_players(team)
            .into_iter()
            .find(|&p| self.player_slot_live(p) && (!mp || self.player_owns_special_object(p)))
            .unwrap_or(0)
    }

    /// The slot 21 answer for a goal kind: [`Self::resolve_enemy_slot`] with the object test of
    /// the multiplayer goals only. `None` for an AI clan or a team with no such player.
    pub(crate) fn enemy_player(&self, enemy: u8, kind: GoalKind) -> Option<u16> {
        let mp = matches!(kind, GoalKind::AgressiveMp | GoalKind::DefensiveMp);
        let slot = self.resolve_enemy_slot(enemy, mp);
        (slot != 0).then_some(slot)
    }

    /// Agressive (0x007708E0, AI-01-10).
    fn agressive_decision(&mut self, view: &ClanView, clan: &mut Clan) {
        let GoalDetail::Agressive(mut a) =
            std::mem::replace(&mut clan.goal.detail, GoalDetail::Plain)
        else {
            return;
        };
        if !a.ready {
            let mp = clan.goal.kind == GoalKind::AgressiveMp;
            if self.enemy_ready_stored(clan.enemy, mp, &mut a.enemy_player) == Some(true) {
                a.ready = true;
            }
        }
        if a.ready {
            let pool = clan.goal.pool;
            let leader = clan.goal.groups.get(&pool).map_or(0, |p| p.leader);
            let alarmed = self
                .figure(leader)
                .is_some_and(|f| valid(f) && f.ai_flags & ai_flags::ALARMED != 0);
            let scouts = clan
                .goal
                .groups
                .values()
                .filter(|g| g.kind == kind::SCOUTS)
                .count() as u32;
            if alarmed {
                self.attack_wave(view, &mut clan.goal, &mut a);
            } else {
                self.send_scouts(view, &mut clan.goal, &mut a, scouts);
                if a.scouts_since != 0
                    && u64::from(a.attack_wait) < self.tick.saturating_sub(a.scouts_since)
                {
                    if let Some(f) = self.figure_mut(leader) {
                        if valid(f) {
                            f.ai_flags |= ai_flags::ALARMED;
                        }
                    }
                }
            }
        }
        clan.goal.detail = GoalDetail::Agressive(a);
    }

    /// The normal decision: scouts (0x00772CA0).
    fn send_scouts(&mut self, view: &ClanView, goal: &mut Goal, a: &mut Agressive, scouts: u32) {
        if a.scout_size == 0 {
            if a.scouts_since == 0 {
                a.scouts_since = self.tick;
            }
            return;
        }
        let mut held = [false; 4];
        for g in goal.groups.values() {
            if g.kind != kind::SCOUTS {
                continue;
            }
            if let Activity::Scout(s) = &g.activity {
                let q = usize::from(s.quadrant & 3);
                if g.status == status::DONE {
                    if let Some(d) = a.done.get_mut(q) {
                        *d = true;
                    }
                }
                if let Some(h) = held.get_mut(q) {
                    *h = true;
                }
            }
        }
        if scouts == a.max_scouts {
            return;
        }
        for _ in 0..a.max_scouts.saturating_sub(scouts) {
            let q = if scouts < 4 {
                (0..4).find(|&q| {
                    !a.done.get(q).copied().unwrap_or(true) && !held.get(q).copied().unwrap_or(true)
                })
            } else {
                Some(((a.max_scouts - scouts) & 3) as usize)
            };
            let Some(q) = q else {
                continue;
            };
            let need = a.min_crew + if scouts < 3 { 0 } else { a.standby_crew } + a.scout_size;
            let pool_len = goal.groups.get(&goal.pool).map_or(0, |p| p.members.len()) as u32;
            if pool_len < need.min(255) {
                continue;
            }
            let size = a.scout_size.min(255) as u8;
            let scout = Scout::new(
                q as u8,
                a.quadrants.get(q).copied().unwrap_or_default(),
                a.alarmed_wait,
                a.seed,
                view.id,
                a.random != 0,
            );
            let id = self.make_group(goal, kind::SCOUTS, size, Activity::Scout(Box::new(scout)));
            self.fill_most_agile(goal, id, size);
            if let Some(h) = held.get_mut(q) {
                *h = true;
            }
            if a.scouts_since == 0 {
                a.scouts_since = self.tick;
            }
        }
    }

    /// The scout selector (0x0076D5E0): the `size` pool members of highest Agility.
    fn fill_most_agile(&mut self, goal: &mut Goal, id: u8, size: u8) {
        let pool = goal.pool;
        let mut picked: Vec<(u16, u16)> = Vec::new();
        let pooled: Vec<u16> = goal
            .groups
            .get(&pool)
            .map(|p| p.members.iter().copied().collect())
            .unwrap_or_default();
        for m in pooled {
            let Some(f) = self.figure(m).filter(|f| valid(f)) else {
                continue;
            };
            let key = f.stats.agility.max();
            if picked.len() < usize::from(size) {
                picked.push((key, m));
                picked.sort_unstable();
            } else if picked.first().is_some_and(|&(k, _)| key > k) {
                picked.remove(0);
                picked.push((key, m));
                picked.sort_unstable();
            }
        }
        for (_, m) in picked {
            if self.group_move(goal, m, pool, id) {
                if let Some(f) = self.figure_mut(m) {
                    f.ai_flags |= ai_flags::SCOUT;
                }
            }
        }
    }

    /// An attack wave (0x00772AE0).
    fn attack_wave(&mut self, view: &ClanView, goal: &mut Goal, a: &mut Agressive) {
        let pool_len = goal.groups.get(&goal.pool).map_or(0, |p| p.members.len()) as u32;
        if a.last_wave != 0 {
            let crew = pool_len.saturating_sub(a.min_crew);
            let since = self.tick.saturating_sub(a.last_wave);
            let score = u64::from(crew) * 100 / u64::from(a.max_crew.max(1))
                + since * 100 / u64::from(a.attack_frequency.max(1));
            if score < 101 {
                return;
            }
        }
        // 0x00772AE0: with AttackGroupSize 0 the surplus above MinimalHomePointCrew leaves (none
        // when the pool is not above it); with a non-zero size the wave leaves only when the
        // surplus equals it exactly (a smaller surplus returns; a larger one falls past the
        // launch test) - ai225 corrected the "at least" reading.
        let surplus = pool_len.saturating_sub(a.min_crew);
        let size = if a.attack_size == 0 {
            if surplus == 0 {
                return;
            }
            surplus
        } else {
            if surplus != a.attack_size {
                return;
            }
            a.attack_size
        };
        let size = size.min(255) as u8;
        if size == 0 {
            return;
        }
        let id = self.make_group(
            goal,
            kind::ATTACK,
            size,
            Activity::attack(view.enemy, a.area),
        );
        self.fill_wave(goal, id, size);
        self.form_wave(goal, id);
        a.last_wave = self.tick;
    }

    /// The wave's formation (0x0076C700, called by 0x00775810 / 0x00772AE0 after the selector):
    /// a kind-1 formation of the members the selector took. Per member, in the group's ascending
    /// order: an id outside 1..2000, a free slot or a figure flagged dead/reserved is skipped
    /// (0x0A); a member of another formation leaves it (0x00710244) and loses its master and
    /// FOLLOW flag (0x006B6D10 - `Group::move` already dropped them); its current job is left and
    /// a walk job 38 is queued with mode 1 (0x006F0EF0(figure, 0x26, 1, 0, 0)); then it joins
    /// (0x0070A4D6, which clears the queued run flag). The tail walks the new formation to the
    /// cell of its **first member** (0x0070F012, ascending figure id) with mode 0 before any
    /// target exists - the form-up. A one-member wave forms too (AI-01-35 read it in the trace;
    /// its target is that member's own cell).
    fn form_wave(&mut self, goal: &mut Goal, id: u8) {
        let members: Vec<u16> = goal
            .groups
            .get(&id)
            .map(|g| g.members.iter().copied().collect())
            .unwrap_or_default();
        if members.is_empty() {
            return;
        }
        let Some(formation) = self.formations.create(crate::formation::kind::LOOSE) else {
            return;
        };
        for member in members {
            if member == 0 || member >= 2000 {
                continue;
            }
            let Some(f) = self.figure(member).filter(|f| valid(f)) else {
                continue;
            };
            if f.formation == formation {
                continue;
            }
            if f.formation != 0 {
                self.leave_formation(member);
            }
            self.unfollow(member);
            // 0x006F0EF0(figure, 38, 1, 0, 0): leave the current job and queue job 38 with mode
            // 1 and no destination. Ours names the figure's own cell as the walk's goal, so the
            // placeholder never moves it; the formation's member turn orders the slot on the next
            // pass.
            if let Some(f) = self.figure_mut(member) {
                let cell = (f.cell.x, f.cell.y);
                f.next_job = crate::job::JobRecord {
                    id: crate::job::JobId::GOTO,
                    flags: crate::job::job_flags::MANUAL_JOB_CHANGE,
                    pathing_mode: 1,
                    walking_mode: 1,
                    walk_to: cell,
                    ..crate::job::JobRecord::default()
                };
            }
            self.add_to_formation(member, formation);
        }
        if let Some(g) = goal.groups.get_mut(&id) {
            g.formation = formation;
        }
        // The engine's tail reads the new formation's first member and walks it there (the
        // layout has not run yet, so this is the first member's cell, not a mean).
        if let Some(&first) = self
            .formation(formation)
            .and_then(|f| f.members.keys().next())
        {
            if let Some(cell) = self.figure(first).map(|f| f.cell) {
                self.formation_walk(formation, cell, 0);
            }
        }
    }
    /// The attack selector (0x0076CDE0): ascending by the record +86 block's current value,
    /// only those in the first one's sector (draft: the set's order is taken as ascending).
    fn fill_wave(&mut self, goal: &mut Goal, id: u8, size: u8) {
        let pool = goal.pool;
        let mut keyed: Vec<(i32, u16, Cell)> = goal
            .groups
            .get(&pool)
            .map(|p| p.members.iter().copied().collect::<Vec<u16>>())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|m| {
                self.figure(m)
                    .map(|f| (f.stats.stamina.current(), m, f.cell))
            })
            .collect();
        keyed.sort_unstable();
        if keyed.len() > 1 {
            let sector = keyed.first().map(|&(_, _, c)| self.grid.sector(c));
            keyed.retain(|&(_, _, c)| Some(self.grid.sector(c)) == sector);
        }
        for (_, m, _) in keyed.into_iter().take(usize::from(size)) {
            self.group_move(goal, m, pool, id);
        }
    }

    /// The Script goal's trigger (0x00770260).
    pub(crate) fn script_trigger(&mut self, view: &ClanView, clan: &mut Clan) {
        let GoalDetail::Script(mut s) = std::mem::replace(&mut clan.goal.detail, GoalDetail::Plain)
        else {
            return;
        };
        if s.pending {
            if !s.queue.is_empty() {
                let r = s.queue.remove(0);
                let size = r.number.min(255) as u8;
                let id =
                    self.make_group(&mut clan.goal, kind::SCRIPT, size, Activity::goto(r.target));
                self.fill_lowest(&mut clan.goal, id, size);
                self.set_group_activity(&mut clan.goal, id, Activity::goto(r.target));
                let ids: Vec<u8> = clan.goal.groups.keys().copied().collect();
                for g in ids {
                    let st = self.group_trigger(view, &mut clan.goal, g);
                    if let Some(grp) = clan.goal.groups.get_mut(&g) {
                        grp.status = st;
                    }
                }
                s.pending = false;
            }
        } else {
            let ids: Vec<u8> = clan.goal.groups.keys().copied().collect();
            for g in ids {
                self.set_group_activity(&mut clan.goal, g, Activity::None);
                let st = self.group_trigger(view, &mut clan.goal, g);
                if let Some(grp) = clan.goal.groups.get_mut(&g) {
                    grp.status = st;
                }
            }
        }
        clan.goal.detail = GoalDetail::Script(s);
    }
}
