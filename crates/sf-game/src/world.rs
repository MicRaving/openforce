// SPDX-License-Identifier: GPL-3.0-or-later
//! The world and its per-tick figure pass (FIG-JOB-01, -04, -05, -07, -09).
//!
//! Every tick each figure, in ascending index order, may switch to a pending order, counts down,
//! and when its countdown reaches zero runs its current job's handler. Implemented handlers: idle
//! (42) and walking to a point (38). Other jobs keep their state until their handlers exist.

use std::collections::BTreeMap;

use crate::battle::{BattleOutcome, BattleRules};
use crate::campaign::{BindPoint, MapChange, PendingRespawn, PortalObject};
use crate::collision::{Walked, STEP_ASIDE};
use crate::direction::{Direction, PathCode};
use crate::figure::{figure_flags, Cell, Figure};
use crate::handlers::{Handlers, IdleExit, Switched};
use crate::job::{job_flags, JobId, JobTable};
use crate::map::MapGrid;
use crate::objects::MapObjectTable;
use crate::path::{
    approach_goals, heuristic, ring_goals, Occupant, OneSided, Plan, Search, SearchResult,
};
use crate::quad::QuadTree;

/// Diagnostics (perf2-final): how often the coarse graph was rebuilt after a blocking change and
/// the nanoseconds it took. Not world state; never hashed or saved.
pub static QUAD_REBUILDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static QUAD_REBUILD_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
use crate::rng::GameRng;
use crate::stats::AttributeId;
use crate::walk::{step_timing, StepInput};

/// Plain walking searches the grid directly within this many cells (`(12 * 150 + 50) / 100`,
/// PATH-01-07); farther targets route through the coarse node graph.
pub const NEAR_RADIUS: u32 = 18;

/// The radius inside which a walk searches straight at its target (0x00722180, PATH-01-07):
/// one and a half times 12 cells, rounded; an approach (pathing modes 2 and 3) whose maximum
/// range is above 12 takes that range instead. [`NEAR_RADIUS`] is the value for 12.
fn near_radius(figure: &Figure) -> u32 {
    let range = match figure.job.pathing_mode {
        2 | 3 => u32::from(figure.range_max).max(12),
        _ => 12,
    };
    (range * 150 + 50) / 100
}

/// How far a follower lets its master get before it walks after it (0x006DF040: a route of more
/// than 6 steps).
pub const FOLLOW_SLACK: u32 = 6;

/// Whether an idle follower at `from` walks after its master at `to` (0x006DF040): the route
/// between them (0x006CF558, the search with figures ignored) is more than 6 steps. A route is
/// at least the Chebyshev distance, so only a nearer master needs the search (a detour round a
/// wall or the water); without a route the follower stays. [trace T-001: the messenger 2916 set
/// out 22 times, 21 at 7 cells and once at 4 cells across a detour; the distance estimate
/// alone missed that one.]
pub fn follow_due(grid: &MapGrid, from: Cell, to: Cell) -> bool {
    let chebyshev = u32::from(from.x.abs_diff(to.x).max(from.y.abs_diff(to.y)));
    if chebyshev > FOLLOW_SLACK {
        return true;
    }
    crate::path::Search::new(grid, |_| None)
        .steps(from, to)
        .is_some_and(|n| n > FOLLOW_SLACK)
}

#[path = "sync.rs"]
pub mod sync;

/// How many times a figure may be re-run in one pass (`REDO`) before the engine reports a loop.
const REDO_LIMIT: u32 = 100;

/// Figure job ids that stand still for the search (PATH-01-08 list A).
pub(crate) const STATIONARY_JOBS: [u16; 29] = [
    4, 5, 7, 14, 18, 25, 26, 34, 35, 37, 40, 41, 43, 46, 48, 54, 60, 63, 81, 85, 87, 90, 98, 103,
    105, 113, 115, 120, 138,
];

/// What stands on each cell, as [`World::occupants`] answers it, in a dense table (ours,
/// perf5-r41; `docs/spec/PERF-01.md` J16-11). The search asks it for every cell it expands; the
/// map of a tree per plan (a node allocation per figure, a tree walk per question) was the larger
/// part of a plan's cost. Figures are visited in index order and a later one overwrites an
/// earlier on the same cell, exactly as the map's collect does. The table is kept on the thread
/// and only the cells written are cleared when the `Occupancy` is dropped.
pub struct Occupancy {
    side: usize,
    cells: Vec<u8>,
    written: Vec<usize>,
    /// Figures standing outside the grid (never expected; kept so the answers are the map's).
    outside: BTreeMap<Cell, Occupant>,
}

thread_local! {
    static OCCUPANCY: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Whether a job id stands still for the search ([`STATIONARY_JOBS`] as a table). The indices of
/// the compile-time table are the ids of the const list (all below 256).
#[allow(clippy::indexing_slicing)]
fn stationary_job(id: u16) -> bool {
    const TABLE: [u64; 4] = {
        let mut t = [0u64; 4];
        let mut i = 0;
        while i < STATIONARY_JOBS.len() {
            let id = STATIONARY_JOBS[i] as usize;
            t[id / 64] |= 1 << (id % 64);
            i += 1;
        }
        t
    };
    let id = usize::from(id);
    id < 256 && TABLE.get(id / 64).is_some_and(|w| w >> (id % 64) & 1 == 1)
}

impl Occupancy {
    fn build(world: &World, except: u16) -> Occupancy {
        let side = usize::from(world.grid.size());
        let mut cells = OCCUPANCY.with(|c| std::mem::take(&mut *c.borrow_mut()));
        if cells.len() != side * side {
            cells = vec![0; side * side];
        }
        let mut written = Vec::with_capacity(world.figures.len());
        let mut outside = BTreeMap::new();
        // Ours (owner 2026-11-15, docs/PARITY.md "Avatar and crowds"): the avatar's search does not
        // charge a figure that would give way - an idle one of the swappable jobs that is no enemy -
        // so the avatar keeps its line and the swap (0x006D3117) moves the crowd.
        let avatar = world
            .figures
            .get(&except)
            .filter(|f| f.job.task == crate::figure::KIND_AVATAR);
        for (i, f) in &world.figures {
            if *i == except || f.is_free() || f.has_flag(figure_flags::DEAD) {
                continue;
            }
            if avatar.is_some_and(|me| world.gives_way(f, me)) {
                continue;
            }
            let class = if stationary_job(f.job.id.0) || f.is_immobile() {
                Occupant::Stationary
            } else {
                Occupant::Mobile
            };
            let (x, y) = (usize::from(f.cell.x), usize::from(f.cell.y));
            if x < side && y < side {
                if let Some(slot) = cells.get_mut(y * side + x) {
                    *slot = match class {
                        Occupant::Stationary => 1,
                        Occupant::Mobile => 2,
                    };
                    written.push(y * side + x);
                }
            } else {
                outside.insert(f.cell, class);
            }
        }
        Occupancy {
            side,
            cells,
            written,
            outside,
        }
    }

    /// What stands on `cell`.
    pub fn get(&self, cell: Cell) -> Option<Occupant> {
        let (x, y) = (usize::from(cell.x), usize::from(cell.y));
        if x < self.side && y < self.side {
            match self.cells.get(y * self.side + x) {
                Some(1) => Some(Occupant::Stationary),
                Some(2) => Some(Occupant::Mobile),
                _ => None,
            }
        } else {
            self.outside.get(&cell).copied()
        }
    }

    /// Whether any figure stands on `cell`.
    pub fn holds(&self, cell: Cell) -> bool {
        self.get(cell).is_some()
    }
}

impl Drop for Occupancy {
    fn drop(&mut self) {
        for &i in &self.written {
            if let Some(slot) = self.cells.get_mut(i) {
                *slot = 0;
            }
        }
        let cells = std::mem::take(&mut self.cells);
        OCCUPANCY.with(|c| *c.borrow_mut() = cells);
    }
}

/// Where a walking figure gets a new plan from.
pub trait Planner {
    /// A plan from `from` to `to` for figure `index`, or `None` when this planner cannot plan it.
    fn plan(&mut self, world: &World, index: u16, from: Cell, to: Cell) -> Option<SearchResult>;
}

/// The grid search of PATH-01. A walk to a far target asks it for the way to a waypoint of the
/// coarse node graph (PATH-01-T3) instead of to the target itself.
pub struct GridPlanner;

impl Planner for GridPlanner {
    fn plan(&mut self, world: &World, index: u16, from: Cell, to: Cell) -> Option<SearchResult> {
        let me = world.figure(index)?;
        let occupants = world.occupancy(index);
        let mut search = Search::new(&world.grid, |c| occupants.get(c));
        let (min, max) = (u32::from(me.range_min), u32::from(me.range_max));
        // A figure on the coarse route (0x400) always searches for a point (PATH-01-07).
        let mode = if me.job.flags & job_flags::SUPERIOR_PATHING != 0 {
            1
        } else {
            me.job.pathing_mode
        };
        match mode {
            // Approach within reach (PATH-01-T4): any goal cell around the target, not the target.
            2 if max > 0 => {
                let goals =
                    approach_goals(&world.grid, to, min, max, world.grid.sector(from), |c| {
                        occupants.holds(c)
                    });
                if goals.is_empty() {
                    return Some(SearchResult::NoPath);
                }
                Some(search.run_goals(from, to, &goals, max, OneSided::Approach))
            }
            // Walk up to a ring around the target (talk).
            3 if max > 0 => {
                let goals = ring_goals(&world.grid, to, min, max, |c| occupants.get(c));
                if goals.is_empty() {
                    return Some(SearchResult::NoPath);
                }
                Some(search.run_goals(from, to, &goals, max, OneSided::Ring))
            }
            _ => {
                // Walking to a point needs a walkable target in the walker's own sector
                // (PATH-01-07).
                let ends_ok = world.grid.cell(to).is_some_and(|c| c.path_bits != 0)
                    && world.grid.sector(to) == world.grid.sector(from);
                if !ends_ok {
                    return Some(SearchResult::NoPath);
                }
                Some(search.run(from, to))
            }
        }
    }
}

/// What a walking figure does this step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkPlan {
    /// Take one step; the code is the plan that remains afterwards.
    Step(Direction, PathCode),
    /// Already at the target.
    Arrived,
    /// No way to the target.
    NoWay,
    /// The tick's plan budget is spent: the figure stands this tick and asks again on its turn
    /// ([`World::order_stagger`] on, ours, PERF-01-STAGGER-18).
    Stand,
}

/// How many fresh plans one tick makes while group orders are spread over ticks (ours,
/// PERF-01-STAGGER-18; an option since owner decision 2026-11-24, off by default).
///
/// The engine plans a whole group order in the tick it arrives (PATH-01-T3: no cross-tick
/// budget), so a 150-figure order costs 110-210 ms in that tick - eleven to nineteen frames at
/// 90 fps. The player may ask OpenForce to spread those plans over ticks instead
/// (`Game.OrderStagger`): each figure's plan is the same plan, made on the tick it gets, when the
/// world stands where it stands then (the deliberate deviation, docs/PARITY.md "Group orders plan
/// over ticks"). Off - the shipped default - every plan runs in its order's tick, as the engine's.
///
/// The budget counts **plans**, not time: a time budget would make the tick depend on the
/// machine, and two peers or a replay would desync. Three is the measured value (`army_step
/// --stagger`, release, PERF-01-STAGGER-18, the box shared with other lanes): a plan is 1.5-2 ms
/// on Eloni and 2-5.5 ms on Coop_02_dark (the coarse route search 0x007225C0 dominates; the grid
/// search after it is under 1 ms), and the rest of a tick with 150-300 figures is 0.5-1.5 ms.
/// Three leaves the worst tick of the 150-figure army order at 7.5-8.1 ms on Eloni (from 110 ms)
/// and 11-15 ms on Coop_02_dark (from 206 ms; a single plan there is 3-5.5 ms, which a budget in
/// plans cannot split).
pub const PLAN_BUDGET: u16 = 3;
/// The tick's plan allowance (ours, PERF-01-STAGGER-18). Live only while [`World::step`] runs the
/// figure pass: a tool or a test that plans one figure directly is never held back.
#[derive(Default)]
struct PlanAllowance {
    /// The figures whose plan was deferred last tick, in the order they asked: each is this
    /// tick's turn, so the figures of one order plan in the order they joined the queue.
    admitted: std::collections::BTreeSet<u16>,
    /// Plans left this tick besides the admitted ones - the two together never exceed
    /// [`PLAN_BUDGET`].
    left: u16,
}

/// A monument a player has claimed: its cell and the player (1..=199).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaimedMonument {
    pub cell: Cell,
    pub player: u16,
}

/// The info texts a script put on the player's screen (`SetInfoText`) and what the scripts read
/// of them (`IsInfoTextActive`): the tutorial's whole chain waits on it (n3358.lua), so a save
/// carries it (SAVE-01-T13). The shell shows and times the texts (UI-01-361); the world only
/// keeps the state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InfoText {
    /// The text on screen, for the box a load puts back (empty when none).
    pub shown: InfoLine,
    /// Whether the last text shown ends by itself. The scripts' `IsInfoTextActive` is true while
    /// it does not, so also before the first text (0x00A51A90).
    pub timed: bool,
    /// The tick the shown text has had its time; 0 while no time runs.
    pub shown_until: u64,
    /// The first tick the next waiting text may show.
    pub next_from: u64,
    /// The texts waiting for the one on screen to have its time.
    pub queue: Vec<InfoLine>,
}

/// One text of [`InfoText`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InfoLine {
    /// Names the text and its speech; without one the line clears the box.
    pub tag: String,
    pub text: String,
    /// The script's colour number (`kMnu_cs*`).
    pub colour: u8,
    /// `ClearAfterSpeech`: the text goes when its time is over; else it stays until the next one.
    pub timed: bool,
}

/// The world.
pub struct World {
    pub tick: u64,
    /// The rules this world was created with (round 47): the sim's tunable numbers, resolved from
    /// the mod layers by the application and handed in once ([`World::apply_tuning`]). A test that
    /// builds a world directly gets [`crate::Rules::default`], the shipped values.
    pub rules: crate::rules::Rules,
    /// The mods the world was created with, in load order (a save records them; `docs/MODS.md` 6.2).
    pub mods: Vec<String>,
    /// The stable mod-set hash of those mods: `sf_mod::ModSet::hash`'s value, handed in by the
    /// application beside the mods. The save's tuning record and the run reports carry it, so a
    /// save or a replay names the mods' content (a file edited under the same ids changes it) and
    /// not only their names (`docs/MODS.md` 1, EVENTS-01 4.7). Empty when no mod is loaded.
    pub mods_hash: String,
    pub rng: GameRng,
    /// The random-event timer's last roll (CORE-01-07 stage 9, 0x006AD5D0: `Random(100)` stored at
    /// the scheduler's `+0x1C` every tick): the weather scheduler's roll byte (save chunk `0x2B`).
    pub weather_roll: u8,
    /// The weather scheduler's step words and the map's roulette (RENDER-03-19, chunk `0x2B`):
    /// when the next roll step arrives, [`WeatherScheduler::step`] consumes the roll byte above.
    pub weather: crate::weather::WeatherScheduler,
    /// The scripts' tip box as the player's screen holds it (SAVE-01-T13): a save carries it, so a
    /// loaded game goes on with the tip that was up.
    pub info_text: InfoText,
    pub grid: MapGrid,
    pub jobs: JobTable,
    /// The coarse node graph of the grid, built when the world is (PATH-01-T3).
    pub quads: QuadTree,
    /// The block answers [`QuadTree::build_incremental`] reuses after a change of blocking
    /// (placestutter20). Derived from the grid, never read by the sim's rules.
    quad_cache: crate::quad::UniformCache,
    /// Attack, talk and cast state (random sources, spells, events).
    pub handlers: Handlers,
    /// Factions and relations for the battle check; without it the hook is off (FIG-JOB-T3).
    pub battle: Option<BattleRules>,
    /// Drops, corpses with loot, purses and inventories (LOOT-01).
    pub loot: crate::loot::LootState,
    /// The merchants' goods and the trade rules (ITEM-01).
    pub trade: crate::trade::TradeState,
    /// Experience, levels and the points a level-up grants (FIG-STAT-T6).
    pub xp: crate::experience::XpState,
    /// The per-player counters of the free game's end panel (UI-01-91b).
    pub player_stats: crate::player_stats::PlayerStatsTable,
    /// The building table, as the script conditions read it (SCRIPT-01-T3).
    pub buildings: crate::buildings::Buildings,
    /// The unit table figures created after the load are built from (script spawns,
    /// FIG-STAT-T2); without it a spawned figure is bare.
    pub units: Option<std::sync::Arc<crate::units::UnitCatalog>>,
    /// The monuments a player holds (`IsMonumentInUse`, SCRIPT-01-T4): where each stands and the
    /// player. Nothing in the sim claims one yet (the RTS part is not modelled); tools and the
    /// app add claims here.
    pub claimed_monuments: Vec<ClaimedMonument>,
    /// Monuments, goods, building records and workers (RTS-01).
    pub rts: crate::rts::RtsState,
    /// The visual effect records the drawing side shows (EFFECT-01-12).
    pub visual_effects: crate::effects::VisualEffects,
    /// Per-seat fog of war (FOG-01); off until a seat is enabled, queries then answer visible.
    pub visibility: crate::visibility::Visibility,
    /// Roaming and fleeing of animals and idle monsters (FIG-JOB-T6).
    pub ai: crate::ai::StrategyAi,
    /// Rune boards, hero records and summoned heroes (HERO-01).
    pub heroes: crate::heroes::HeroState,
    /// The formations of groups (FORMATION-01).
    pub formations: crate::formation::Formations,
    /// The formations walking an attack-move (ours, FORMATION-01-11), by formation id.
    pub formation_assaults: std::collections::BTreeMap<u16, crate::formation::assault::Assault>,
    /// "Formations fight on the way" (ours, FORMATION-01-11): [`World::set_formation_fight`].
    pub(crate) formation_fight: bool,
    /// The map's portal objects, chunk `0x23` (CAMPAIGN-01-01).
    pub portals: Vec<PortalObject>,
    /// The map-object table (SCRIPT-02-06): the `0x1D` world objects, the `0x23` portals and the
    /// `0x1E` special objects. A script finds, changes, places and removes them here.
    pub map_objects: MapObjectTable,
    /// The footprint tables the grid's object stamping reads (MAP-01-07): set by the app when
    /// the install is known. `None` — no install — leaves a script's object change a table-only
    /// change, as before.
    pub footprints: Option<std::sync::Arc<crate::footprint::FootprintCatalog>>,
    /// The platform number this map runs as (GameData table 2052; Greyfell 63, Liannon 1). 0
    /// until the caller knows it.
    pub platform: u32,
    /// The avatar's **head** (a chunk-2049 id) as the game keeps it: the hero block's `+0x9F`,
    /// which the engine's figure creation copies into the avatar figure record's head (`+180`).
    /// Read back from a loaded save's avatar record; 0 when unknown (a new game takes the
    /// creation screen's choice).
    pub avatar_head: u16,
    /// The avatar-type word of the player database's hero block (`DB 0x7D0` `+0xD2`, the last
    /// word of the 212-byte block; SAVE-01-63, SAVE-01-81): a campaign start sets 3/4/7 for
    /// slots 0/1/2 (`0x005A1A80`, called by `0x00584FA0`), the add-on's import sets 7
    /// (`0x0058A140`), the predefined-hero path 1 or 5 (`0x005832D0` with the session's
    /// free-game flag `+0x230` set, `0x00583450` with it clear), the LAN versus lobby 2
    /// (`0x005969C0`); a single free game leaves the starter block's 3. Read by the ability
    /// level check (`0x006249A0`: type 5 is exempt from the speed mask; [`World::hero_sheet_valid`]),
    /// by the `0x817` player index page (`crates/sf-gamesave/src/dbpages.rs`) and **as the
    /// group key of the kill reward** (`0x00625CA0` through the group queries `0x00644EF0` /
    /// `0x00644F80`: the group tree maps the type words of the joined hero records to their
    /// member player numbers; group 1 divides the experience base among its members, every
    /// other word pays each member in full - FIG-STAT-T6 rule 2). A lobby game sets 1 (co-op)
    /// or 2 (versus map) on every peer (`apps/openforce/src/shell/loading.rs`). Loaded from
    /// the hero block (`lootsave::read_db`), written into fresh saves (`fresh::db_hero_block`).
    pub avatar_type: i16,
    /// The game's difficulty byte (0x00717860/0x00717070/0x00717BA0, RACE-01-18): 0 = campaign
    /// (the engine's LAN setup refuses any other value outside a free game), 1 = the player's base
    /// hit chance rises to 90, 2 = an owner-0 attacker's strength term rises 30 % and spell resist
    /// drops. Set by [`World::set_difficulty`]; the app passes a free game's lobby level (as the
    /// engine byte, RACE-01-18) and the save keeps it in the AI economy section.
    pub difficulty: u8,
    /// The players' team bytes (MP-02-01): the engine's clan byte per player record
    /// (`+0x14E`, read by `0x00678D30`). An owner not in the map is its own clan - the shape
    /// every rule had before teams. The lobby and the session set them at the game's build;
    /// the save carries them and the world hash covers them.
    pub player_clans: std::collections::BTreeMap<u16, u8>,
    /// What the avatar and the heroes start on their own (ours, owner 2026-11-15, docs/PARITY.md
    /// "Auto-attack"); the default is the original's.
    pub auto_attack: crate::battle::AutoAttack,
    /// Whether the idle avatar walks at an enemy that shot it from out of reach (ours, owner
    /// 2026-11-20, PARITY "Auto-attack"). **Off by default: a fresh world is the engine's**, whose
    /// avatar stands down there (0x0075BB20 -> 0x007607A7, COMBAT-01-33); the app turns it on
    /// from its AvatarAutoAttack setting. It needs the avatar's mode to be 1 or 2.
    pub avatar_chase: bool,
    /// The cell the idle avatar stood on when a shooter first drew it into a chase (ours, with
    /// [`World::avatar_chase`]): the chase limit is measured from here, not from where the avatar
    /// has got to, so a chain of shooters cannot lead it across the map, and it walks back here
    /// when the fight is over (as a fighter of the engine goes back to its base point, 0x006FA35B).
    /// `None` while it is not chasing. Neither saved nor hashed: a transient of the setting.
    pub avatar_chase_base: Option<Cell>,
    /// The figure whose chase set [`World::avatar_chase_base`] (ours): an order to that figure
    /// empties the base, an order to another avatar (a computer seat's, kind 10) does not.
    /// Neither saved nor hashed, as the base.
    pub avatar_chase_owner: Option<u16>,
    /// The cell a standing player figure other than the avatar (a rune hero) was on when its own
    /// battle check first sent it after an enemy (ours, O5-27, the avatar's rule for every such
    /// figure): it walks back here when the fight is over, unless the player ordered it
    /// meanwhile. A follower is not in the map (its idle goes back to its master). Neither saved
    /// nor hashed: a transient of the fight.
    pub hunt_origin: std::collections::BTreeMap<u16, Cell>,
    /// The save player's bind points (`DB` chunk `0x815` v4, CAMPAIGN-01-13) in acquisition
    /// order; the active bind point is separate ([`World::active_bind_point`]). The other clans'
    /// lists are [`World::foreign_bind_points`].
    pub bind_points: Vec<BindPoint>,
    /// The bind points of the players other than the save's ([`crate::avatar::HERO_OWNER`]):
    /// the engine keeps a list on every player record (CAMPAIGN-01-13), the save's chunk is the
    /// save player's; these ride in our extras image.
    pub foreign_bind_points: BTreeMap<u16, Vec<BindPoint>>,
    /// Each player's active bind point (the player record's `+0x71` point, saved as the hero
    /// block's `+0x5D` triplet for the save player, CAMPAIGN-01-13): set by the Bind button, by a
    /// bind travel to another platform and at the game start, never by claiming a stone. A point
    /// already in the player's list becomes active without changing the list's order. Missing ->
    /// the list's last entry (retail saves).
    pub active_bind_points: BTreeMap<u16, BindPoint>,
    /// The map's first start point (chunk `0x37`, CAMPAIGN-01-04): where a player with no bind
    /// point on this map comes back after death (CAMPAIGN-01-16).
    pub map_start: Option<Cell>,
    /// The player database's hero name (the engine's hero block name, SAVE-01-T17): it crosses a
    /// map change with the player carry, so the typed name cannot fall back to the shell's
    /// placeholder on the next map (pt-bow3 Y6). Empty when the shell resolved none yet.
    pub player_name: String,
    /// The platform's default arrival cell (GameData table 2053's `IsDefault` row, set by the
    /// loader that knows the tables): where a new add-on campaign puts the avatar when the map
    /// has no start monument ([`World::campaign_start_place`], SCRIPT-01-60).
    pub default_arrival: Option<Cell>,
    /// The pending player-respawn entries (the engine's scheduled event id 7, CAMPAIGN-01-16).
    pub(crate) respawns: Vec<PendingRespawn>,
    /// The tick each dead player's avatar fell (the stamp of the engine's event 7): the wait at
    /// the bindstone counts from it (CAMPAIGN-01-16c). Empty while every avatar stands.
    pub(crate) avatar_fell: BTreeMap<u16, u64>,
    /// The respawn notices raised since the app last read them (the engine's `0x1F94`).
    pub(crate) respawn_notices: Vec<u16>,
    /// The placements made since the app last read them: `(player, cell)`.
    pub(crate) respawned: Vec<(u16, Cell)>,
    /// Deaths whose active bind point lies on another platform (CAMPAIGN-01-16b): the app changes
    /// the map to the point instead of placing the avatar here. `(player, point)`.
    pub(crate) respawn_map_changes: Vec<(u16, BindPoint)>,
    /// The change-map request a portal arrival raised (CAMPAIGN-01-05), read by the app once.
    pub(crate) map_change: Option<MapChange>,
    figures: BTreeMap<u16, Figure>,
    /// Each walking figure's stored route: the quad nodes still ahead (record +0x1AF vector).
    routes: BTreeMap<u16, Vec<u32>>,
    /// The figures waiting for their fresh plan, in the order they asked for it (ours,
    /// PERF-01-STAGGER-18, only while [`World::order_stagger`] is on): the first
    /// [`PLAN_BUDGET`] of them plan on the next tick. Saved and hashed, so a save taken
    /// mid-order finishes as the run that was never saved, and two peers agree on whose turn it
    /// is.
    plan_queue: std::collections::VecDeque<u16>,
    /// The tick's plan allowance, `None` outside the figure pass of [`World::step`] and whenever
    /// [`World::order_stagger`] is off.
    plan_allowance: Option<PlanAllowance>,
    /// How many plans the last finished figure pass made (ours, PERF-01-STAGGER-18): the budget
    /// in use, for tests and the measurement rigs. Derived from the allowance; neither saved nor
    /// hashed. 0 while [`World::order_stagger`] is off.
    plans_this_tick: u16,
    /// Whether a group order's start-of-walk plans may be spread over ticks (ours, owner decision
    /// 2026-11-24; `Game.OrderStagger`). Off is the engine's rule (PATH-01-T3): every figure's
    /// plan is made in the tick of its order. On is the measured deviation of PERF-01-STAGGER-18:
    /// one tick makes at most [`PLAN_BUDGET`] plans and the other figures stand in their walk
    /// jobs until a tick has a turn for them (PATH-01-T7).
    ///
    /// This is world state, not a global the sim reads: the app sets it once at the game's start
    /// or load from the player's setting (a session uses the host's value, MP-01), the save
    /// carries it (extras image version 19) and the world hash folds it while it is on, so two
    /// peers agree on whose plan lands on which tick.
    order_stagger: bool,
    /// The healing food fractions (0x006A1B50's counters at player `+0xAB`): per owner, per race
    /// side, in 16.16 units. The engine saves them in chunk `0x15`; ours ride in the world extras
    /// image (SAVE-01-T16).
    regen_food: BTreeMap<u16, [u32; 2]>,
    /// The bindstone's option word (0x006FEBA0, the state block's `+0x14`; CORE-01-05): whether
    /// the bullets fire (WORLD-01-6). The engine's only writer is `CAppSession::StartPlatform`
    /// (0x005BB650 -> 0x006AD540), which writes 0 for the single-player loopback net mode and 1
    /// for a LAN or THQNO game; a single-player world therefore keeps it 0. The session hands it
    /// in with [`World::set_monument_bullets`]; a save carries it in chunk 9, as the engine's
    /// does (CORE-01-14).
    pub(crate) monument_bullets_on: bool,
    /// The bindstone shots in flight (0x006DC880's records of kind `0x21`), landed by
    /// [`crate::monument_bullet`] at `start + FLIGHT < tick`. Empty unless the option word is on.
    pub(crate) monument_shots: Vec<crate::monument_bullet::Shot>,
    /// The delayed-event queue (0x006E0120's vector at session +0x2A8, FIG-JOB-01): six-byte
    /// records serviced at the head of the figure pass. The attack cycle arms one at 60 % of
    /// the cycle (0x006E2740); the save carries it in chunk `0x27`.
    pub(crate) delayed: Vec<DelayedEvent>,
}

/// One delayed-event record (FIG-JOB-01): the countdown ticks to the blow, the figure it
/// strokes, the record kind byte and the cell byte the engine packs beside it. Only kind 0
/// counts down and fires; the engine's compact pass drops the rest unserved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DelayedEvent {
    pub ticks: u16,
    pub figure: u16,
    pub kind: u8,
    pub cell: u8,
}

impl World {
    /// The healing-food fractions, for a save (SAVE-01-T16: the engine keeps them in the player
    /// record, `+0xAB`; OpenForce's own world keeps them here).
    pub fn regen_food(&self) -> &BTreeMap<u16, [u32; 2]> {
        &self.regen_food
    }

    /// The delayed-event queue (see the `delayed` field): the records in queue order.
    pub fn delayed_events(&self) -> &[DelayedEvent] {
        &self.delayed
    }

    /// Replace the delayed-event queue with a loaded save's records (chunk `0x27`).
    pub fn set_delayed_events(&mut self, records: Vec<DelayedEvent>) {
        self.delayed = records;
    }

    /// Put a save's healing-food fractions back.
    pub fn set_regen_food(&mut self, fractions: BTreeMap<u16, [u32; 2]>) {
        self.regen_food = fractions;
    }
    pub fn new(grid: MapGrid, jobs: JobTable) -> Self {
        World {
            tick: 0,
            rules: crate::rules::Rules::default(),
            mods: Vec::new(),
            mods_hash: String::new(),
            rng: GameRng::new_game(),
            weather_roll: 0,
            weather: crate::weather::WeatherScheduler::new(),
            info_text: InfoText::default(),
            quads: QuadTree::build(&grid),
            quad_cache: crate::quad::UniformCache::default(),
            grid,
            jobs,
            handlers: Handlers::default(),
            battle: None,
            loot: crate::loot::LootState::default(),
            trade: crate::trade::TradeState::default(),
            xp: crate::experience::XpState::default(),
            player_stats: crate::player_stats::PlayerStatsTable::default(),
            buildings: crate::buildings::Buildings::new(),
            units: None,
            claimed_monuments: Vec::new(),
            rts: crate::rts::RtsState::default(),
            visual_effects: crate::effects::VisualEffects::default(),
            visibility: crate::visibility::Visibility::default(),
            ai: crate::ai::StrategyAi::default(),
            heroes: crate::heroes::HeroState::default(),
            formations: crate::formation::Formations::default(),
            formation_assaults: Default::default(),
            formation_fight: false,
            portals: Vec::new(),
            map_objects: MapObjectTable::default(),
            footprints: None,
            platform: 0,
            avatar_head: 0,
            avatar_type: 3,
            difficulty: crate::combat::CAMPAIGN_DIFFICULTY,
            player_clans: std::collections::BTreeMap::new(),
            auto_attack: crate::battle::AutoAttack::default(),
            avatar_chase: false,
            avatar_chase_base: None,
            avatar_chase_owner: None,
            hunt_origin: std::collections::BTreeMap::new(),
            bind_points: Vec::new(),
            foreign_bind_points: BTreeMap::new(),
            active_bind_points: BTreeMap::new(),
            map_start: None,
            player_name: String::new(),
            default_arrival: None,
            respawns: Vec::new(),
            avatar_fell: BTreeMap::new(),
            respawn_notices: Vec::new(),
            respawned: Vec::new(),
            respawn_map_changes: Vec::new(),
            map_change: None,
            figures: BTreeMap::new(),
            routes: BTreeMap::new(),
            plan_queue: std::collections::VecDeque::new(),
            plan_allowance: None,
            plans_this_tick: 0,
            order_stagger: false,
            regen_food: BTreeMap::new(),
            monument_bullets_on: false,
            monument_shots: Vec::new(),
            delayed: Vec::new(),
        }
    }

    /// Put a new figure into slot `index`. A unit figure gets the spells of its unit at the level
    /// and race it comes in with (the creation finaliser 0x00700C45, `give_unit_spells`); nothing
    /// of the slot's former figure's spell book is left.
    pub fn insert(&mut self, index: u16, figure: Figure) {
        // The raise mark rides the figure (`Figure::raised`, record byte 505 bit 2) and the spell
        // table's set; a new figure in a reused slot starts unmarked, clearing a stale entry the
        // way the engine's figure reset does (0x006AE4B0).
        if figure.raised {
            self.handlers.spell_table.raised.insert(index);
        } else {
            self.handlers.spell_table.raised.remove(&index);
        }
        self.figures.insert(index, figure);
        self.give_unit_spells(index);
    }

    /// Hand the world its rules, the mods they came from and the mod-set hash (round 47; the hash
    /// round 51). **At creation**: the application resolves the mod layers once, builds a
    /// [`crate::rules::Rules`] and calls this before the first tick. A save records the three, so a
    /// world resumed under other mods or other rule values is reported (see `sf-gamesave`'s tuning
    /// record).
    pub fn apply_tuning(
        &mut self,
        rules: crate::rules::Rules,
        mods: Vec<String>,
        mods_hash: String,
    ) {
        self.rules = rules;
        self.mods = mods;
        self.mods_hash = mods_hash;
    }

    /// The rules this world runs (never read from a global; `docs/MODS.md` 6.2).
    pub fn rules(&self) -> &crate::rules::Rules {
        &self.rules
    }

    /// Set the game's difficulty byte (RACE-01-18): 0 = campaign, 1 = the player's base hit
    /// chance rises to 90, 2 = an owner-0 attacker's strength term rises 30 % and spell resist
    /// drops. The free game's lobby level (0..3) is the caller's to pass; the campaign is 0.
    pub fn set_auto_attack(&mut self, avatar: u8, hero: u8) {
        self.auto_attack = crate::battle::AutoAttack::new(avatar, hero);
    }

    /// Let the idle avatar chase a shooter out of its reach (see [World::avatar_chase]).
    pub fn set_avatar_chase(&mut self, on: bool) {
        self.avatar_chase = on;
        self.avatar_chase_base = None;
        self.avatar_chase_owner = None;
    }

    /// Remember where `index`'s chase began, unless a chase base is already held
    /// ([`World::avatar_chase_base`]); the first chaser owns it.
    pub(crate) fn mark_avatar_chase_base(&mut self, index: u16, cell: Cell) {
        if self.avatar_chase_base.is_none() {
            self.avatar_chase_base = Some(cell);
            self.avatar_chase_owner = Some(index);
        }
    }

    pub fn set_difficulty(&mut self, difficulty: u8) {
        self.difficulty = difficulty;
    }

    /// A script sets the weather (`Atmosphere:WeatherActivate`, 0x00879330, WORLD-01-03): the
    /// scheduler's kind changes, and with it what every player of the game sees.
    pub fn activate_weather(&mut self, kind: u32, transition: i32, rearm: bool) {
        let (tick, roll) = (self.tick as u32, self.weather_roll);
        self.weather.activate(kind, transition, rearm, tick, roll);
    }

    /// Set the map's weather roulette (chunk `0x2C` weights, RENDER-03-19): the scheduler consumes
    /// its roll byte against these weights. The app reads them from the map document; a map without
    /// the chunk leaves it empty and the pick settles on slot 0.
    pub fn set_weather_roulette(&mut self, weights: Vec<u8>) {
        self.weather.roulette = weights;
    }

    /// The hit-chance context of `attacker` (0x00717860): the difficulty, the current daylight and
    /// the two spell-line tests the engine makes with `0x006FE4EA` — a spell of line 0x0A with
    /// `HAS_SPELLS`, and one of the six difficulty ability lines on a charmed figure.
    pub fn hit_context(&self, attacker: u16) -> crate::combat::HitContext {
        use crate::combat::{DIFFICULTY_ABILITY_LINES, HALVE_SPELL_LINE, ILLUMINATE_LINE};
        let Some(f) = self.figure(attacker) else {
            return crate::combat::HitContext {
                difficulty: self.difficulty,
                daylight: self.daylight(),
                ..crate::combat::HitContext::default()
            };
        };
        // 0x006FE38A: a figure under Illuminate (spell line 0x0B) reads the light as full day, so
        // the race-1 daylight scale of the hit chance does not apply its night penalty.
        let daylight = if self.has_spell_line(attacker, ILLUMINATE_LINE) {
            256
        } else {
            self.daylight()
        };
        crate::combat::HitContext {
            difficulty: self.difficulty,
            daylight,
            halve_for_spell_line: f.has_flag(crate::spells::HAS_SPELLS)
                && self.has_spell_line(attacker, HALVE_SPELL_LINE),
            charmed_ability: f.master != 0
                && DIFFICULTY_ABILITY_LINES
                    .iter()
                    .any(|line| self.has_spell_line(attacker, *line)),
        }
    }

    /// The difficulty-2 arm of the physical damage formula (0x00717070, RACE-01-18): true when the
    /// game is at difficulty 2 and the attacker is on the owner-0 (NPC) side, so its strength term
    /// grows 30 %. Only the melee and ranged action types carry it (not a spell).
    pub fn monster_damage_bonus(&self, attacker: &Figure) -> bool {
        self.difficulty == 2 && attacker.owner == 0
    }

    /// Take the figure in `index` out of the table (a map change moves the avatar to the next
    /// world, CAMPAIGN-01-12).
    pub(crate) fn take_figure(&mut self, index: u16) -> Option<Figure> {
        self.figures.remove(&index)
    }

    /// Empty the figure table and the stored routes. A map's platform dump replaces the
    /// population the `.map` placed (CAMPAIGN-01-09): the overlay inserts the dump's figures after
    /// clearing. The RTS per-figure maps (`rts.workers`, the reservations) are a fresh world's
    /// own to reset; a just-built map has them empty.
    pub fn clear_figures(&mut self) {
        self.figures.clear();
        self.routes.clear();
    }

    pub fn figure(&self, index: u16) -> Option<&Figure> {
        self.figures.get(&index)
    }

    /// The player's race: the avatar's, else the first figure the player owns (0 when the world
    /// has none). The RTS caps are read by race and side (RTS-01-05).
    pub fn player_race(&self, player: u16) -> Option<u8> {
        let avatar = self.avatar().and_then(|i| self.figure(i));
        avatar
            .filter(|f| f.owner == player && f.race != 0)
            .or_else(|| {
                self.figures()
                    .find(|(_, f)| !f.is_free() && f.owner == player && f.race != 0)
                    .map(|(_, f)| f)
            })
            .map(|f| f.race)
    }

    /// The player's goods stock on `side` (`0` light, `1` dark, 0x006ACB70).
    pub fn stock_amount(&self, player: u16, side: usize, good: u8) -> u32 {
        self.rts.stocks.get(player).amount(side, good)
    }

    /// Add or take a good from a player's stock; the amount actually moved.
    pub fn transfer_good(
        &mut self,
        player: u16,
        side: usize,
        good: u8,
        amount: u32,
        give: bool,
    ) -> u32 {
        let stock = self.rts.stocks.get_mut(player);
        if give {
            stock.add(side, good, amount);
            amount
        } else {
            stock.take(side, good, amount)
        }
    }

    /// Whether the player's hero has the ability `skill`/`spec` at `level` or higher
    /// (`PlayerHasSkill`, test 0x008E9960: ten slots of `{skill, spec, level}`).
    pub fn has_skill(&self, player: u16, skill: u8, spec: u8, level: u8) -> bool {
        self.xp.abilities(player).is_some_and(|slots| {
            slots
                .iter()
                .any(|s| s[0] == skill && s[1] == spec && s[2] >= level && s[0] != 0xFF)
        })
    }

    /// The player's unit limit: `mode` 0 is the army cap of his goods side (`0x00727C50` ->
    /// `0x0066EB10`), mode 1 the worker cap from his complete headquarters (`0x00727880`,
    /// RTS-01-05). 0 when the player has no race in the world.
    pub fn unit_limit(&self, player: u16, mode: u8) -> u16 {
        let Some(race) = self.player_race(player) else {
            return 0;
        };
        let side = crate::rts::goods::side_of_race(race);
        match mode {
            0 => self.army_cap_of(player, side),
            1 => self.worker_cap_of(player, race),
            _ => 0,
        }
    }

    /// How many complete (or, with `only_complete` off, any) buildings of `kind` the player owns:
    /// the building table and the construction records, each counted once (`0x006D72C0`).
    ///
    /// The engine's list test (`0x006D72C0`) skips a slot whose type word is -1 (a free slot) **and**
    /// a slot whose life word at +0x11 is 0 (a ruin that waits for its teardown, a record a save
    /// carried mid-fall, `0x006C85E0` sets it). Our records carry that word as
    /// [`BuildingRecord::health`]; a map building without a record has no life the world models
    /// and counts.
    ///
    /// This is `PlayerHasBuiltBuilding`'s rule only. The regeneration food gate is a different
    /// engine query and does **not** read the life word - see [`World::has_complete_building`].
    pub fn count_player_buildings(&self, player: u16, kind: u8, only_complete: bool) -> u32 {
        let mut count = 0u32;
        for (index, b) in self.buildings.iter() {
            if b.owner != player || b.kind != kind {
                continue;
            }
            let record = self.rts.records.get(&index);
            let alive = record.is_none_or(|r| r.health != 0);
            let complete = record.is_none_or(crate::rts::construction::BuildingRecord::is_complete);
            if alive && (!only_complete || complete) {
                count += 1;
            }
        }
        for (index, record) in &self.rts.records {
            if record.owner != player || record.kind != kind || record.health == 0 {
                continue;
            }
            if !self.buildings.get(*index).is_some() && (!only_complete || record.is_complete()) {
                count += 1;
            }
        }
        count
    }

    /// Whether the owner holds a **completed** building of `kind`: the regeneration food gate
    /// (`0x00728080` -> the owner's building list of the kind, `0x006A2130`; the record's byte
    /// +0xC bit 1 as soon as one entry has it, `0x006A1B50` then pays the pulse).
    ///
    /// The gate reads the complete bit only - **not** the life word at +0x11: a store that still
    /// stands in the owner's list feeds, even while its record waits for the teardown. That is the
    /// difference from [`World::count_player_buildings`] (`PlayerHasBuiltBuilding`, `0x006D72C0`,
    /// which skips a zero-life slot, SCRIPT-02-38). A map building without a record stands as the
    /// map placed it, so it is completed.
    pub fn has_complete_building(&self, player: u16, kind: u8) -> bool {
        self.buildings.iter().any(|(index, b)| {
            b.owner == player
                && b.kind == kind
                && self
                    .rts
                    .records
                    .get(&index)
                    .is_none_or(crate::rts::construction::BuildingRecord::is_complete)
        }) || self.rts.records.iter().any(|(index, record)| {
            record.owner == player
                && record.kind == kind
                && record.is_complete()
                && self.buildings.get(*index).is_none()
        })
    }

    /// `ChangeBuildingOwner{X, Y}`: the building anchored on the cell goes to the player. An
    /// exact-cell match (the script names the editor object's rotation point).
    pub fn change_building_owner(&mut self, cell: Cell, player: u16) -> bool {
        let Some(index) = self
            .buildings
            .iter()
            .find(|(_, b)| b.cell == cell)
            .map(|(i, _)| i)
            .or_else(|| {
                self.rts
                    .records
                    .iter()
                    .find(|(_, r)| r.cell == cell)
                    .map(|(i, _)| *i)
            })
        else {
            return false;
        };
        // The handler refuses a building whose owner word is -1 or whose life word (+0x11) is 0
        // (0x006D8B00). A fallen building keeps its record until the teardown, so without these
        // tests a script naming a ruin in that window hands the ruin over (the old behaviour).
        if let Some(record) = self.rts.records.get(&index) {
            if record.owner == crate::buildings::NO_OWNER || record.health == 0 {
                return false;
            }
        } else if self
            .buildings
            .get(index)
            .is_none_or(|b| b.owner == crate::buildings::NO_OWNER)
        {
            return false;
        }
        if let Some(b) = self.buildings.get_mut(index) {
            b.owner = player;
        }
        if let Some(r) = self.rts.records.get_mut(&index) {
            r.owner = player;
        }
        // The command's handler (0x006D8B00, SCRIPT-01-62) then walks the building's figure list
        // for the tower's shooter (flag 0x20000) and gives that one figure the new owner
        // (0x006B6D80, figure record +0x1C); the walk stops at the first one, and no other worker
        // or village figure of the building changes hands (SCRIPT-01-71).
        let archer = self
            .figures()
            .find(|(_, f)| f.building == index && f.has_flag(crate::figure::figure_flags::TOWER))
            .map(|(i, _)| i);
        if let Some(f) = archer.and_then(|i| self.figure_mut(i)) {
            f.owner = player;
        }
        true
    }

    /// `BuildingChangeRace{X, Y, Race}`: the building's construction record changes race (its
    /// meshes and produced units follow it).
    pub fn change_building_race(&mut self, cell: Cell, race: u8) -> bool {
        let Some(record) = self.rts.records.values_mut().find(|r| r.cell == cell) else {
            return false;
        };
        record.race = race;
        true
    }

    /// Every figure slot in ascending index order (the order the tick pass visits them).
    pub fn figures(&self) -> impl Iterator<Item = (u16, &Figure)> {
        self.figures.iter().map(|(i, f)| (*i, f))
    }

    /// A 64-bit digest of the observable state: the tick, the random stream's position and, per
    /// live figure in index order, its cell, owner, current job and life. Two equal worlds hash
    /// equal; the digest is for tools and captures, not a rule of the engine.
    pub fn state_hash(&self) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut feed = |value: u64| {
            for byte in value.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        feed(self.tick);
        for (index, f) in self.figures.iter().filter(|(_, f)| !f.is_free()) {
            feed(u64::from(*index));
            feed(u64::from(f.cell.x));
            feed(u64::from(f.cell.y));
            feed(u64::from(f.owner));
            feed(u64::from(f.job.id.0));
            feed(u64::from(f.flags));
        }
        feed(self.delayed.len() as u64);
        for e in &self.delayed {
            feed(u64::from(e.ticks));
            feed(u64::from(e.figure));
            feed(u64::from(e.kind));
            feed(u64::from(e.cell));
        }
        hash
    }

    /// Every figure, mutably, in index order.
    pub(crate) fn figures_mut(&mut self) -> impl Iterator<Item = &mut Figure> {
        self.figures.values_mut()
    }

    /// Every figure with its slot, mutably, in index order.
    pub(crate) fn figures_mut_indexed(&mut self) -> impl Iterator<Item = (u16, &mut Figure)> {
        self.figures.iter_mut().map(|(i, f)| (*i, f))
    }

    pub fn figure_mut(&mut self, index: u16) -> Option<&mut Figure> {
        self.figures.get_mut(&index)
    }

    /// Order a figure to walk to a cell: the command writes the pending (next) job record
    /// (FIG-JOB-04 step 1). An order of its own drops whatever was queued behind it
    /// (INPUT-01-21).
    pub fn order_walk(&mut self, index: u16, to: Cell, run: bool) {
        let _ = self.issue(
            index,
            crate::orders::Order::Walk { to, run },
            crate::orders::OrderMode::Now,
        );
    }

    /// The walk an automatic step writes into the figure's **current** job record (0x006E3660):
    /// job 38 toward `to` with the walking mode, pathing mode 1, `START_WALK`, the run choice, and
    /// its route, stored plan, wish, wait and step carries cleared (0x006AE920, 0x006AE8D0 with
    /// 0x400, 0x006C5570 with 0x10, 0x006B6DA0, 0x006B7160, 0x006B7210, 0x006B6F80).
    ///
    /// This is **not an order**: no next record is written and no `MANUAL_JOB_CHANGE` is set, so
    /// the step's swap test (0x006D3117, "the figure has no pending order") lets two figures whose
    /// goals are each other's cells swap. A player's or a script's order keeps going through the
    /// next record ([`World::order_walk`], FIG-JOB-04). The engine calls it from its formation
    /// member turn (0x00711CB9) at every step and from the walk-list leg (FIG-JOB-16) and the
    /// step aside (0x006E3A90).
    pub(crate) fn reenter_walk(&mut self, index: u16, to: Cell, walking_mode: u8, run: bool) {
        self.clear_route(index);
        {
            let Some(f) = self.figures.get_mut(&index) else {
                return;
            };
            f.job.id = JobId::GOTO;
            f.job.pathing_mode = 1;
            f.job.walk_to = (to.x, to.y);
            f.job.walking_mode = walking_mode;
            // The job-38 entry (0x006E2180): the old job's WAR/CHECK_BATTLE/... bits go, a walk
            // in mode 0 or 2 checks battle, and the walk itself starts.
            enter_job_flags(f, JobId::GOTO);
            f.job.flags |= job_flags::START_WALK;
            f.flags &= !figure_flags::NO_WAY_TO_TARGET;
            f.path_direction = Direction::default();
            f.path_wish = 0;
            f.path_code = PathCode::default();
            f.path_wait = 0;
            f.countdown_carry = 0;
            f.anim_carry = 0;
        }
        self.set_run(index, run);
    }

    /// Set or clear the run bit of the figure's **current** job record (0x006B6F80: `or`/`and`
    /// word 0x20 of the record the job sits on). The pending-walk arm of 0x006E2A50 shows it:
    /// it clears the next record with 0x006C4E70 and then applies the run bit it had saved from
    /// it, so the bit cannot be meant for the next record. A formation clears it on joining and
    /// sets it on release (0x0070A4D6, 0x00710244).
    pub(crate) fn set_run(&mut self, index: u16, run: bool) {
        if let Some(f) = self.figures.get_mut(&index) {
            if run {
                f.job.flags |= job_flags::RUN_MODE;
            } else {
                f.job.flags &= !job_flags::RUN_MODE;
            }
        }
    }

    /// What stands where, for the search: every live figure except `except`.
    pub fn occupants(&self, except: u16) -> BTreeMap<Cell, Occupant> {
        self.figures
            .iter()
            .filter(|(i, f)| **i != except && !f.is_free() && !f.has_flag(figure_flags::DEAD))
            .map(|(_, f)| {
                let class = if STATIONARY_JOBS.contains(&f.job.id.0) || f.is_immobile() {
                    Occupant::Stationary
                } else {
                    Occupant::Mobile
                };
                (f.cell, class)
            })
            .collect()
    }

    /// [`World::occupants`] as a dense per-cell table (ours, perf5-r41): the same answers for
    /// every cell, built without a tree and without allocating after the first use.
    pub fn occupancy(&self, except: u16) -> Occupancy {
        Occupancy::build(self, except)
    }

    /// One tick: every figure in index order (FIG-JOB-01).
    pub fn step(&mut self, planner: &mut dyn Planner) {
        // The read families of the script layer see the world for the whole step (the pointer
        // is only read; the world is pinned for the call).
        let _step_world = crate::script_events::set_step_world(self);
        use crate::probe::{span, Stage};
        self.tick += 1;
        // The strategy pass (CORE-01-06 stage 1) comes before everything else.
        {
            let _s = span(Stage::Creatures);
            self.creature_pass();
        }
        // The formations' trigger is stage 2 (CORE-01-06).
        {
            let _s = span(Stage::Formations);
            self.step_formations();
        }
        // The battle AI's sight pass runs before the figure jobs (CORE-01-06 stage 3).
        {
            let _s = span(Stage::Sight);
            self.sight_pass();
        }
        {
            let _s = span(Stage::Figures);
            if self.order_stagger {
                // The tick's plan allowance (ours, PERF-01-STAGGER-18): this tick's turn belongs
                // to the figures whose plan was deferred last tick, then to whoever asks, up to
                // the budget. It covers the figure pass only.
                self.begin_plans();
            } else {
                // The engine's rule (PATH-01-T3): a tick plans what its orders ask for, and the
                // queue of a run that had the option on carries nothing into this one.
                self.plan_queue.clear();
                self.plans_this_tick = 0;
            }
            // The delayed-event queue is serviced at the head of the figure pass
            // (0x006E0120, FIG-JOB-01), before any figure's turn.
            self.service_delayed();
            let indices: Vec<u16> = self.figures.keys().copied().collect();
            for index in indices {
                self.step_figure(index, planner);
            }
            self.plan_allowance = None;
        }
        // The fog of war refreshes after the figures have moved (FOG-01).
        self.fog_pass();
        // The spell timers run after the figure jobs (CORE-01-06 stage 5, SPELL-01-10).
        {
            let _s = span(Stage::Spells);
            self.step_spells();
            self.run_scheduled();
        }
        {
            let _s = span(Stage::Regen);
            self.forest_spirit_pass();
            self.regen_pass();
        }
        // The effects stage (7): spell projectiles land, effect records run out.
        {
            let _s = span(Stage::Projectiles);
            self.step_projectiles();
        }
        let _s = span(Stage::Rest);
        // A hero that died this tick has left its player's hero slot (HERO-01-07: the death
        // clean-up 0x006FF4DA runs inside the figure pass).
        self.hero_pass();
        // The object tool box (stage 8): the monuments' production (RTS-01-05).
        self.monument_pass();
        // The random-event timer (stage 9, 0x006AD5D0) draws one `Random(100)` every tick, whatever
        // the weather does: part of the stream's parity with the original's (CORE-01-07).
        self.weather_roll = self.rng.draw(100) as u8;
        // The weather scheduler (RENDER-03-19, 0x006ACCF0): at or after the next roll step the
        // roll byte just drawn is consumed against the map's roulette and the next step is set.
        if let Some(residue) = self.weather.step(self.tick as u32, self.weather_roll) {
            self.weather_roll = residue;
        }
        // A fallen building's teardown runs at its due tick (RTS-01-32).
        self.building_pass();
        // A building's entry claims whose figure left are cleared (0x006DA9C0; ours once a tick).
        self.entry_claims_pass();
        // The construction top-up (ours): under-crewed sites pull idle workers.
        self.construction_top_up();
        // The buildings' upgrade countdowns (stage 8, 0x006daef0's second map, RTS-01-37).
        self.upgrades_pass();
        self.step_visual_effects();
        self.loot_step();
        // The player death/respawn pass (CAMPAIGN-01-16) runs after the figures, like the
        // engine's scheduled-event runner (0x00758FA0) after the command pump.
        self.respawn_pass();
    }

    /// Regeneration (FIG-STAT-09, the figure subsystem's trigger, CORE-01-06 stage 6): the live
    /// figures whose index is the tick modulo 64 heal one pulse of life and mana. Who heals is
    /// [`regen::visit`]: unowned figures, the avatar and rune heroes free; a player's worker or
    /// soldier of a player race only while a completed food store of its race stands, paying food
    /// per pulse (0x0070116A).
    fn regen_pass(&mut self) {
        use crate::regen::Visit;
        let phase = self.tick % 64;
        let visits: Vec<(u16, Visit)> = self
            .figures
            .iter()
            .filter(|(index, f)| {
                !f.is_free()
                    && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                    && u64::from(**index) % 64 == phase
            })
            .map(|(index, f)| {
                let master = self.figures.get(&f.master).filter(|_| f.master != 0);
                (
                    *index,
                    crate::regen::visit(f, master, &|r| self.engine_race(r)),
                )
            })
            .collect();
        for (index, v) in visits {
            match v {
                Visit::Free => {
                    if let Some(f) = self.figures.get_mut(&index) {
                        crate::regen::apply_regen(f);
                    }
                }
                Visit::Food {
                    owner,
                    race,
                    race_side,
                } => {
                    // The store gate (0x00728080): a completed food store of the race. It reads the
                    // owner's building list and the record's complete bit (+0xC bit 1) only - a
                    // fallen store that still stands in the list feeds while its teardown waits,
                    // so the life word is not part of this gate (unlike `PlayerHasBuiltBuilding`,
                    // `count_player_buildings`, SCRIPT-02-38).
                    let fed =
                        crate::regen::food_store_kind(self.engine_race(race)).is_some_and(|kind| {
                            self.has_complete_building(owner, self.faction_building(race, kind))
                        });
                    if fed {
                        self.food_regen(index, owner, race_side);
                    }
                }
            }
        }
        // The midnight list's return pass (WORLD-01-5): the trigger's first extra block, before
        // the bindstone's bullets.
        self.midnight_pass();
        // The bindstone's bullets (WORLD-01-6): the trigger's second extra block, at the end of
        // the regeneration phase.
        self.monument_bullet_pass();
    }

    /// One food-gated pulse (0x0070116A): life, then mana, each healed only while its food is paid.
    fn food_regen(&mut self, index: u16, owner: u16, race_side: usize) {
        let wants_life = self.figure(index).is_some_and(|f| f.stats.life.used > 0);
        let wants_mana = self.figure(index).is_some_and(|f| f.stats.mana.used > 0);
        if wants_life && self.pay_regen_food(owner, race_side) {
            if let Some(f) = self.figures.get_mut(&index) {
                let amount = crate::regen::life_regen(f).min(f.stats.life.used);
                f.stats.life.used -= amount;
            }
        }
        if wants_mana && self.pay_regen_food(owner, race_side) {
            if let Some(f) = self.figures.get_mut(&index) {
                let amount = crate::regen::mana_regen(f).min(f.stats.mana.used);
                f.stats.mana.used -= amount;
            }
        }
    }

    /// One food payment (0x006A1B50): the pulse's `sim.food_per_pulse` comes out of the per-owner
    /// fraction counter; when it runs short, one whole unit of the race side's food stock is
    /// converted into it. `false` when even that leaves too little: the pulse heals nothing.
    fn pay_regen_food(&mut self, owner: u16, race_side: usize) -> bool {
        let food_per_pulse = self.rules.food_per_pulse;
        use crate::rts::goods::good;
        let mut fraction = self
            .regen_food
            .get(&owner)
            .and_then(|a| a.get(race_side))
            .copied()
            .unwrap_or(0);
        if fraction < food_per_pulse
            && self
                .rts
                .stocks
                .get_mut(owner)
                .take(race_side, good::FOOD, 1)
                == 1
        {
            fraction = fraction.saturating_add(0x1_0000);
        }
        if fraction < food_per_pulse {
            return false;
        }
        fraction -= food_per_pulse;
        if let Some(a) = self.regen_food.entry(owner).or_default().get_mut(race_side) {
            *a = fraction;
        }
        true
    }

    /// One figure's turn in the pass.
    pub fn step_figure(&mut self, index: u16, planner: &mut dyn Planner) {
        // The battle hook fires once per turn of a figure, not again on a REDO round (FIG-JOB-01).
        let mut hooked = false;
        for _ in 0..REDO_LIMIT {
            let Some(f) = self.figures.get_mut(&index) else {
                return;
            };
            if f.is_free() || f.has_flag(figure_flags::RESERVED_ONLY) {
                return;
            }
            let switch = f.next_job.flags & job_flags::MANUAL_JOB_CHANGE != 0
                && !f.has_flag(figure_flags::DEAD)
                && may_switch(f);
            if switch {
                match self.switch_pending(index) {
                    // A walking order starts walking in this pass (T-001: 42 -> 125 steps at once).
                    Switched::Walk => {
                        if let Some(f) = self.figures.get_mut(&index) {
                            f.countdown = 0;
                        }
                        // The walk an order just started takes the tick's plan allowance when the
                        // option is on (ours, PERF-01-STAGGER-18).
                        if self.order_stagger {
                            self.walk_started(index);
                        }
                    }
                    // Any other job keeps the countdown it found and waits (T-001: 42 -> 103).
                    Switched::Other => return,
                    Switched::No => {}
                }
            }
            // A tower's shooter never walks: whatever order or job reached it goes back to its
            // routine job here (RTS-01-13, `Figure::is_immobile`).
            if self.hold_immobile(index) {
                return;
            }
            self.before_count(index);
            let Some(f) = self.figures.get_mut(&index) else {
                return;
            };
            if !f.has_flag(figure_flags::REDO) {
                f.countdown = f.countdown.saturating_sub(1);
                if f.countdown != 0 {
                    return;
                }
            }
            if f.has_flag(figure_flags::FREEZED) {
                return;
            }
            f.flags &= !figure_flags::REDO;
            // A member of a formation is steered to its slot first; while that walk is given the
            // battle check waits (0x006F14B0 calls 0x00711CB9 before it).
            // On a march that fights (ours, FORMATION-01-11) a busy member is not steered.
            let steered = f.formation != 0
                && !(self.formation_fight && self.formation_assault_turn(index))
                && self.formation_member_turn(index);
            let Some(f) = self.figures.get_mut(&index) else {
                return;
            };
            if !steered && f.route.is_some() {
                self.route_turn(index);
            }
            let Some(f) = self.figures.get_mut(&index) else {
                return;
            };
            if !hooked
                && !steered
                && f.job.flags & job_flags::CHECK_BATTLE != 0
                && self.battle.is_some()
            {
                hooked = true;
                let _s = crate::probe::span(crate::probe::Stage::Battle);
                // A retreat the hook decides starts job 38 with REDO (the flag the critical-hit
                // stagger's retreat needs, whose own pass ended before the walk); here the new
                // job's handler runs in this very pass, so no second round may follow it
                // (FIG-JOB-T12).
                if matches!(self.battle_check(index), BattleOutcome::Retreat) {
                    if let Some(f) = self.figures.get_mut(&index) {
                        f.flags &= !figure_flags::REDO;
                    }
                }
                // The battle may have chased or walked it (a hunt, a cast out of reach, the walk
                // home): the shooter keeps its tower.
                if self.hold_immobile(index) {
                    return;
                }
            }
            let Some(f) = self.figures.get_mut(&index) else {
                return;
            };
            if f.job.flags & job_flags::SKIP_ONCE == 0 {
                self.run_handler(index, planner);
            }
            let Some(f) = self.figures.get_mut(&index) else {
                return;
            };
            f.job.flags &= !job_flags::SKIP_ONCE;
            if !f.has_flag(figure_flags::REDO) {
                return;
            }
        }
    }

    fn run_handler(&mut self, index: u16, planner: &mut dyn Planner) {
        let Some(job) = self.figures.get(&index).map(|f| f.job.id) else {
            return;
        };
        if self.rts_job(index, planner) {
            return;
        }
        match job {
            JobId::WARRIOR_NOTHING => self.idle(index),
            JobId::GOTO | STEP_ASIDE => self.walk(index, planner),
            JobId::WALK_TO_BASE_POINT => self.walk(index, planner),
            JobId::WALK_TO_MASTER => self.walk(index, planner),
            JobId::MANUAL_WALK_TO_TARGET => self.manual_walk_turn(index, planner),
            JobId::WALK_TO_ATTACK_BUILDING => {
                if self.attack_building_pre(index) {
                    self.walk(index, planner);
                }
            }
            JobId::WALK_TO_ATTACK_MONUMENT => {
                if self.attack_monument_pre(index) {
                    self.walk(index, planner);
                }
            }
            JobId::HUNT_TARGET => self.hunt_turn(index, planner),
            crate::campaign::WALK_TO_PORTAL => self.walk_to_portal(index, planner),
            JobId::WALK_TO_NPC => {
                if self.walk_to_npc_pre(index) {
                    self.walk(index, planner);
                }
            }
            JobId::HIT_TARGET => self.hit_target(index),
            crate::ranged::AIM => self.aim_done(index),
            crate::ranged::RECOVER => self.recover_done(index),
            JobId::CRITICAL_HIT => self.critical_hit(index),
            JobId::PRE_CAST => self.pre_cast(index),
            JobId::CAST => self.cast_done(index),
            JobId::CAST_RESOLVE => self.cast_pre_resolve(index),
            JobId::CAST_POST_RESOLVE => self.cast_post_resolve(index),
            JobId::DIE => self.die_done(index),
            // Job 81 switches the figure to idle (FIG-JOB, the dispatch's inline case).
            JobId::MELEE_ABILITY => self.set_idle(index, crate::handlers::IdleExit::Finished),
            // Jobs 108 AnimalIdle and 140 CheckBattleSleep only re-arm their wait from the job
            // table (FIG-JOB-52, 0x006E3FD0 / 0x006E7C80).
            JobId::ANIMAL_IDLE | JobId::CHECK_BATTLE_SLEEP => self.rearm_job(index),
            JobId::PET_IDLE => self.pet_idle(index),
            crate::loot::CORPSE_ROT | crate::loot::CORPSE_ROT_WITH_LOOT => self.rot_done(index),
            crate::loot::RELEASE_DELAY => self.release_done(index),
            _ => {}
        }
    }

    /// Idle (FIG-JOB-09): a follower checks on its master; anyone else re-arms for the job's
    /// dwell plus a random 0 or 1 tick.
    fn idle(&mut self, index: u16) {
        // A tower's shooter idles in 42 only between a shot and the dispatch that takes it back
        // to 142 [trace T-001 tick 11143: 138 -> 42 -> 142].
        if self.figures.get(&index).is_some_and(Figure::is_immobile) {
            self.dispatch_routine(index);
            return;
        }
        if self
            .figures
            .get(&index)
            .is_some_and(|f| f.master != 0 && !f.hold)
        {
            self.follow_master(index);
            return;
        }
        // A continuous goto a fight called off is taken up again (0x006EEEB0 -> 0x006ECD60).
        if self.resume_previous_goto(index) {
            return;
        }
        let dwell = self.jobs.dwell(JobId::WARRIOR_NOTHING);
        let extra = self.rng.draw(u16::MAX) & 1;
        if let Some(f) = self.figures.get_mut(&index) {
            f.countdown = dwell + extra;
            f.anim_length = f.countdown;
            f.countdown_carry = 0;
            f.anim_carry = 0;
        }
        // A figure without an owner turns to the nearest figure it hates (FIG-JOB-53).
        self.masterless_facing_tail(index);
    }

    /// Pet idle (job 106, the summon's routine job: the dispatcher gives a kind-12 figure 106
    /// where a warrior gets 42): it keeps by its master like a follower does, and re-arms at its
    /// own dwell.
    fn pet_idle(&mut self, index: u16) {
        if self
            .figures
            .get(&index)
            .is_some_and(|f| f.master != 0 && !f.hold)
        {
            self.follow_master(index);
            return;
        }
        let dwell = self.jobs.dwell(JobId::PET_IDLE);
        let extra = self.rng.draw(u16::MAX) & 1;
        if let Some(f) = self.figures.get_mut(&index) {
            f.countdown = dwell + extra;
            f.anim_length = f.countdown;
            f.countdown_carry = 0;
            f.anim_carry = 0;
        }
    }

    /// The idle turn of a follower (0x006DF040, SCRIPT-01-T4): a master in another sector of
    /// the grid ends the following; a master more than [`FOLLOW_SLACK`] away (distance estimate)
    /// starts job 139 WalkToMaster, an approach (mode 2, reach 1..4) to the master where it
    /// stands; otherwise the follower stays idle without re-arming, so it looks again next tick.
    /// Draft: the engine measures the walking distance, not the estimate; a free master slot also
    /// ends the following. A pet (kind 12) does not stop following: it dies (0x006DF040's
    /// sector-mismatch arm reads the kind byte and deals 0x7FFF).
    pub(crate) fn follow_master(&mut self, index: u16) {
        let Some(f) = self.figures.get(&index) else {
            return;
        };
        let (from, master) = (f.cell, f.master);
        // An avatar that waits inside its bindstone stands nowhere (CAMPAIGN-01-16c); its
        // companions look again when it is out (ours: the avatar keeps its figure through a
        // death, so the follow is not ended as it is for a freed master).
        if self
            .figures
            .get(&master)
            .is_some_and(|m| m.has_flag(figure_flags::RESERVED_ONLY))
        {
            return;
        }
        let pet = f.job.task == crate::figure::KIND_PET;
        let target = self
            .figures
            .get(&master)
            .filter(|t| !t.is_free())
            .map(|t| t.cell);
        let Some(to) = target.filter(|&to| self.grid.sector(to) == self.grid.sector(from)) else {
            if pet {
                if self.figures.get(&index).is_some_and(crate::spells::alive) {
                    self.deal_damage(0, index, crate::spells::UNSUMMON_DAMAGE);
                }
            } else if let Some(f) = self.figures.get_mut(&index) {
                f.master = 0;
                f.flags &= !figure_flags::FOLLOW;
            }
            return;
        };
        if !follow_due(&self.grid, from, to) {
            return;
        }
        let dwell = self.jobs.dwell(JobId::WALK_TO_MASTER);
        if let Some(f) = self.figures.get_mut(&index) {
            f.job.id = JobId::WALK_TO_MASTER;
            enter_job_flags(f, JobId::WALK_TO_MASTER);
            f.job.pathing_mode = 2;
            f.job.target = crate::job::JobTarget {
                kind: 1,
                index: master,
                x: to.x,
                y: to.y,
            };
            f.job.walk_to = (to.x, to.y);
            f.range_min = 1;
            f.range_max = 4;
            f.path_code = PathCode::default();
            f.countdown = dwell;
            f.anim_length = dwell;
        }
    }

    /// Walking to a point (FIG-JOB-07): arrive, or take one step (or wait, or swap with the
    /// figure in the way, [`crate::collision`]) and wait its time.
    fn walk(&mut self, index: u16, planner: &mut dyn Planner) {
        match self.walk_step(index, planner) {
            Walked::Moving => {}
            Walked::Arrived => {
                let job = self.figures.get(&index).map(|f| f.job.id);
                // Back at its base point a figure forgets it (FIG-JOB-T5, T-001: 6 -> 42 with
                // the point cleared).
                if let Some(f) = self.figures.get_mut(&index) {
                    if f.job.id == JobId::WALK_TO_BASE_POINT {
                        f.destination = Cell::default();
                    }
                    // The goto is over: nothing to resume.
                    if f.job.id == JobId::GOTO {
                        f.previous_job = crate::job::JobRecord::default();
                    }
                }
                // Back from the fight at its base point the figure walks on at once, without the
                // idle between (0x006EEC90).
                if job == Some(JobId::WALK_TO_BASE_POINT) && self.resume_previous_goto(index) {
                    return;
                }
                if job == Some(STEP_ASIDE) {
                    self.end_step_aside(index);
                } else {
                    self.enter_idle(index);
                }
            }
            Walked::NoWay => self.walk_failed(index),
        }
    }

    /// A walk with no way on (no route, a closed target or an unreachable goal): the engine sets
    /// the no-way flag, cancels the walk and dispatches (0x007693A0 -> 0x006F0EF0 with job 3);
    /// with no queued order the figure falls idle (FIG-JOB-56: the `3` is no job id - the entry
    /// runs the base dispatch 0x006DF980, which gives a fighter job 42). It must not stay in the
    /// walk job, where every later tick would fail again and it would freeze.
    /// The dispatcher's per-job arms run first (FIG-JOB-58): a worker leaves its building
    /// ([`World::end_worker_job`]), a building's or monument's attacker ends in a goto to its own
    /// cell ([`World::end_building_attack`]).
    ///
    /// A chase ends here like any other walk: **nothing is scored and no fight starts on the
    /// failure tick**. Job 42 carries `CHECK_BATTLE`, so the ordinary battle check re-picks when its
    /// countdown runs out (FIG-JOB-56), with the check's own score over every candidate.
    pub(crate) fn walk_failed(&mut self, index: u16) {
        if let Some(f) = self.figures.get_mut(&index) {
            f.path_wish = 0;
            f.path_wait = 0;
            f.path_direction = Direction::default();
        }
        self.clear_route(index);
        if self
            .figures
            .get(&index)
            .is_some_and(|f| crate::rts::is_civilian(f.job.task))
        {
            self.idle_worker(index);
        } else if self.end_building_attack(index) {
            return;
        } else {
            self.set_idle(index, IdleExit::Finished);
        }
        // A queued order may have started instead; only a figure that stays idle keeps the
        // failure flag (PATH-01-T6 with no queued order left).
        if let Some(f) = self
            .figures
            .get_mut(&index)
            .filter(|f| matches!(f.job.id, JobId::NOTHING | JobId::WARRIOR_NOTHING))
        {
            f.flags |= figure_flags::NO_WAY_TO_TARGET;
        }
    }

    /// Decide a walking figure's next step (0x00722180 and the planner behind it): the stored plan
    /// if it has one, else a fresh plan, toward the target within [`NEAR_RADIUS`] and toward the
    /// next waypoint of the node route beyond it. Updates the route and the figure's stored plan
    /// but does not move the figure.
    ///
    /// A fresh plan needs the tick's allowance while [`World::order_stagger`] is on (ours,
    /// PERF-01-STAGGER-18): when the tick has made [`PLAN_BUDGET`] plans already, the figure
    /// stands ([`WalkPlan::Stand`]) and waits in [`World::plan_queue`] for a later tick. Outside
    /// [`World::step`] there is no budget, and with the option off every plan runs at once.
    pub fn plan_walk(&mut self, index: u16, planner: &mut dyn Planner) -> WalkPlan {
        // A plan is the whole step's path work: the coarse route to the waypoint (and its nudge)
        // and the grid search to it. Both are measured here so the stage names every path search.
        let _s = crate::probe::span(crate::probe::Stage::Path);
        let Some(f) = self.figures.get(&index) else {
            return WalkPlan::NoWay;
        };
        let stored = Cell::new(f.job.walk_to.0, f.job.walk_to.1);
        let from = f.cell;
        let mode = f.job.pathing_mode;
        let radius = near_radius(f);
        let approach_mode = matches!(mode, 2 | 3);
        // 0x00722180's target decision (0x006D2484) for modes 2 and 3: the target action's
        // position, with a sector-0 target cell nudged to a standing place in the walker's
        // sector (rings 1..5 for an object, 1..15 for a map position; PATH-01-T4).
        let resolved = if approach_mode {
            self.walk_target_cell(index, false)
        } else {
            stored
        };
        let near = heuristic(from, resolved) <= radius;
        // 0x00722180 calls 0x006D2484 again inside the direct radius for mode 3 with param 1:
        // an object target keeps its raw cell there (map positions still nudge inside it).
        let goal = if mode == 3 && near {
            self.walk_target_cell(index, true)
        } else {
            resolved
        };
        if from == goal {
            return WalkPlan::Arrived;
        }
        // Walking to a point needs the target in the walker's own sector (PATH-01-07); an
        // approach (modes 2 and 3) only needs goal cells in it.
        let approach =
            approach_mode && f.range_max > 0 && f.job.flags & job_flags::SUPERIOR_PATHING == 0;
        if !approach && self.grid.sector(resolved) != self.grid.sector(from) {
            return WalkPlan::NoWay;
        }
        // A figure whose walk an order has just started takes the tick's plan allowance while
        // the option is on (ours, PERF-01-STAGGER-18): it waits in `plan_queue` until a tick has
        // a turn for it and stands meanwhile. A walk already under way - a mid-walk replan, a
        // waypoint change, a wait - is the engine's own plan and runs at once, so a lone walker
        // keeps today's timing beside a group order.
        if self.order_stagger && self.plan_queue.contains(&index) && !self.admit_plan(index) {
            return WalkPlan::Stand;
        }
        // Within the direct-search radius the coarse route is dropped; beyond it the route
        // names the waypoint to search for (PATH-01-12, -T3).
        let target = if near {
            self.leave_route(index);
            Some(goal)
        } else {
            self.steer(index, from, resolved)
        };
        let Some(target) = target else {
            return WalkPlan::NoWay;
        };
        let Some(f) = self.figures.get(&index) else {
            return WalkPlan::NoWay;
        };
        // A walker waiting for a figure to clear its way tries the same step again without
        // planning (0x006D1C01: the wish `d + 8`).
        if f.path_wish & 8 != 0 {
            return WalkPlan::Step(Direction::new(f.path_wish), f.path_code);
        }
        if !f.path_code.is_empty() {
            let (direction, code) = f.path_code.next(f.path_direction);
            return WalkPlan::Step(direction, code);
        }
        // The route reached its next node above (`waypoint` dropped the code) and stores the
        // shortened route: that plan is a walk's continuation and runs here.
        let mut result = planner.plan(self, index, from, target);
        if matches!(result, Some(SearchResult::AlreadyThere)) && target != goal {
            // Standing on the waypoint: carry on toward the target itself.
            result = planner.plan(self, index, from, goal);
        }
        match result {
            Some(SearchResult::Plan(Plan { first, code })) => WalkPlan::Step(first, code),
            Some(SearchResult::AlreadyThere) => WalkPlan::Arrived,
            _ => WalkPlan::NoWay,
        }
    }

    /// The walk an order just started asks for its first plan (ours, PERF-01-STAGGER-18, only
    /// while [`World::order_stagger`] is on): the figure waits in [`World::plan_queue`] until a
    /// tick's allowance has a turn for it.
    fn walk_started(&mut self, index: u16) {
        if !self.plan_queue.contains(&index) {
            self.plan_queue.push_back(index);
        }
    }

    /// Whether a group order's start-of-walk plans are spread over ticks (ours, owner decision
    /// 2026-11-24; `Game.OrderStagger`, off by default). The world reads this flag, never a
    /// global: the app sets it at the game's start or load ([`World::set_order_stagger`]).
    pub fn order_stagger(&self) -> bool {
        self.order_stagger
    }

    /// Set whether a group order's start-of-walk plans are spread over ticks (ours,
    /// [`World::order_stagger`]). Turning it off while figures wait leaves them in the walk jobs
    /// they hold; [`World::step`] drops the queue on the next tick and they plan at once, as the
    /// engine's figures do.
    pub fn set_order_stagger(&mut self, on: bool) {
        self.order_stagger = on;
    }

    /// The figures waiting for their fresh plan, in the order they asked (ours,
    /// PERF-01-STAGGER-18): the first [`PLAN_BUDGET`] plan on the next tick. Saved and hashed
    /// while [`World::order_stagger`] is on; empty otherwise.
    pub fn plan_queue(&self) -> Vec<u16> {
        self.plan_queue.iter().copied().collect()
    }

    /// Put a save's waiting figures back ([`World::plan_queue`]).
    pub fn set_plan_queue(&mut self, waiting: Vec<u16>) {
        self.plan_queue = waiting.into();
    }

    /// The tick's plan allowance for `index` (ours, PERF-01-STAGGER-18): `true` when the figure
    /// may plan now, `false` when it must stand and ask again. A figure whose plan was deferred
    /// last tick has its turn first; after those, whoever asks takes what is left of the budget.
    fn admit_plan(&mut self, index: u16) -> bool {
        let Some(allowance) = self.plan_allowance.as_mut() else {
            // Outside the figure pass (a tool, a trace replay, a test that plans one figure):
            // no budget, as before the budget existed.
            self.forget_waiting(index);
            return true;
        };
        let admitted = if allowance.admitted.remove(&index) {
            true
        } else if allowance.left == 0 {
            false
        } else {
            allowance.left -= 1;
            true
        };
        if !admitted {
            return false;
        }
        self.forget_waiting(index);
        self.plans_this_tick = self.plans_this_tick.saturating_add(1);
        true
    }

    /// Stop waiting for a first plan (ours, PERF-01-STAGGER-18).
    fn forget_waiting(&mut self, index: u16) {
        if let Some(at) = self.plan_queue.iter().position(|slot| *slot == index) {
            self.plan_queue.remove(at);
        }
    }

    /// Open this tick's plan allowance (ours, PERF-01-STAGGER-18; only called while
    /// [`World::order_stagger`] is on): the deferred figures at the front of
    /// [`World::plan_queue`] take their turn, `PLAN_BUDGET` of them at most, and the rest of the
    /// budget is open to whoever asks in the figure pass.
    fn begin_plans(&mut self) {
        let mut admitted = std::collections::BTreeSet::new();
        while (admitted.len() as u16) < PLAN_BUDGET {
            let Some(slot) = self.plan_queue.pop_front() else {
                break;
            };
            // A figure that is gone, dead, or no longer waiting for a plan leaves the queue.
            let waits = self.figures.get(&slot).is_some_and(|f| {
                !f.is_free()
                    && !f.has_flag(figure_flags::DEAD)
                    && f.path_code.is_empty()
                    && f.path_wish & 8 == 0
            });
            if waits {
                admitted.insert(slot);
            }
        }
        let left = PLAN_BUDGET - admitted.len() as u16;
        self.plans_this_tick = 0;
        self.plan_allowance = Some(PlanAllowance { admitted, left });
    }

    /// How many plans the figure pass of the last tick made (ours, PERF-01-STAGGER-18): never
    /// more than [`PLAN_BUDGET`], and 0 while [`World::order_stagger`] is off. For tests and the
    /// measurement rigs; not world state.
    pub fn plans_this_tick(&self) -> u16 {
        self.plans_this_tick
    }

    /// The stored route of a figure: the quad nodes still ahead of it.
    pub fn route(&self, index: u16) -> &[u32] {
        self.routes.get(&index).map_or(&[], Vec::as_slice)
    }

    /// Restore a figure's stored route (a save's list A, SAVE-01-11). An empty route clears it.
    pub fn set_route(&mut self, index: u16, route: Vec<u32>) {
        if route.is_empty() {
            self.routes.remove(&index);
        } else {
            self.routes.insert(index, route);
        }
    }

    /// Plan the node route of a walk from `from` to `goal` as its first step would, without taking
    /// the step and leaving the stored plan as it is. For replays that join a walk after its
    /// first step.
    pub fn seed_route(&mut self, index: u16, from: Cell, goal: Cell) {
        let Some(saved) = self.figures.get(&index).map(|f| f.path_code) else {
            return;
        };
        self.clear_route(index);
        if let Some(f) = self.figures.get_mut(&index) {
            f.path_code = PathCode::default();
        }
        if heuristic(from, goal) > NEAR_RADIUS {
            let _ = self.steer(index, from, goal);
        }
        if let Some(f) = self.figures.get_mut(&index) {
            f.path_code = saved;
        }
    }

    /// Cells from `lo` to `hi` were blocked or freed after the load (a building placed, an object
    /// grown or taken away): the path bits and sectors around them are brought up to date
    /// ([`MapGrid::refresh_region_changed`]); when the way changed, the coarse node graph is
    /// updated **in place** over the cells that differ (0x00720340, PATH-01-13) and every stored
    /// route, which names nodes of the old graph, is dropped. Walkers whose stored plan now runs
    /// into a closed cell drop it at that step (PATH-01-08).
    pub fn blocking_changed(&mut self, lo: Cell, hi: Cell) {
        let last = self.grid.size().saturating_sub(1);
        // The ring [`MapGrid::refresh_region_changed`] recomputes the path bits of.
        let ring = (
            Cell::new(lo.x.saturating_sub(1), lo.y.saturating_sub(1)),
            Cell::new(
                hi.x.saturating_add(1).min(last),
                hi.y.saturating_add(1).min(last),
            ),
        );
        let Some(relabelled) = self.grid.refresh_region_changed(lo, hi) else {
            // The grid changed without a rebuild before this call (a save's cells, an object):
            // the cache's answers for that rectangle are stale even when the paths did not change.
            self.quad_cache.invalidate_region(self.grid.size(), ring);
            return;
        };
        // A sector split or merge relabels a whole connected region, far outside the footprint:
        // those cells' blocks have new answers too, and their leaves must be re-tested.
        let changed = (
            Cell::new(ring.0.x.min(relabelled.0.x), ring.0.y.min(relabelled.0.y)),
            Cell::new(ring.1.x.max(relabelled.1.x), ring.1.y.max(relabelled.1.y)),
        );
        // A cell that is blocked now has no sector: the split routine of the block
        // (0x0074D480 -> 0x0074E250) writes 0 into the blocked cell's own id before it
        // relabels the neighbours, the state a blocked cell has from the load on (RTS-01-65).
        // Kept as it was, the cell stayed a live one-cell leaf of the coarse graph inside a
        // finished building's footprint: routes ran through it and their waypoint had no
        // standing place.
        let last = self.grid.size().saturating_sub(1);
        for y in lo.y.saturating_sub(1)..=hi.y.saturating_add(1).min(last) {
            for x in lo.x.saturating_sub(1)..=hi.x.saturating_add(1).min(last) {
                let at = Cell::new(x, y);
                if let Some(c) = self.grid.cell(at).copied() {
                    if c.sector != 0 && !self.grid.passable(at) {
                        self.grid.set_dynamic(at, c.flags, 0, c.path_bits);
                    }
                }
            }
        }
        // determinism: allow diagnostics only (the rebuild counters feed the slow-frame log line and are never read by the sim)
        let started = std::time::Instant::now();
        // Only the leaves the changed rectangle covers are tested and split or merged; the rest
        // of the tree, and the block answers kept from the load, are untouched (path26).
        self.quads.update(
            &self.grid,
            changed,
            &mut self.quad_cache,
            u32::try_from(self.tick).unwrap_or(u32::MAX),
        );
        QUAD_REBUILDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        QUAD_REBUILD_NS.fetch_add(
            started.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        let walkers: Vec<u16> = self.routes.keys().copied().collect();
        for index in walkers {
            self.clear_route(index);
        }
    }

    /// Rebuild the coarse node graph from the grid as it now stands. A save's cell array
    /// (`0x1A/s0`) replaces the grid's blocking flags, sectors and path bits wholesale, so the
    /// graph `World::new` built from the map's stamping is stale after it (PP-1a: an object a
    /// script changed before the save is open in the cells but closed in the old graph).
    pub fn rebuild_quads(&mut self) {
        // A save's cells replace the grid wholesale: the kept block answers are dropped.
        self.quads = QuadTree::build_cached(&self.grid, &mut self.quad_cache);
    }

    /// A script's `ChangeObject{X, Y, Object, Angle}` (SCRIPT-02-06) with the object manager's
    /// footprint bookkeeping (CAMPAIGN-MAPS §6.2): the old shape's cells are freed, the new
    /// kind's stamped, and the path bits, sectors and the coarse graph follow over the region
    /// both shapes touch — a gate that opened is walkable at once. `false`: the table refused
    /// the change; without the footprint tables only the table changes.
    pub fn change_map_object(&mut self, cell: Cell, kind: u16, angle: Option<u16>) -> bool {
        let before = self.map_objects.at(cell).map(|o| (o.kind, o.angle));
        if !self.map_objects.change(cell, kind, angle) {
            return false;
        }
        let after = self.map_objects.at(cell).map(|o| (o.kind, o.angle));
        self.restamp_object(cell, before, after);
        true
    }

    /// A script's `SetObject`/`RemoveObject`/`PlaceObject` with the same footprint bookkeeping
    /// as [`World::change_map_object`].
    pub fn set_map_object(
        &mut self,
        cell: Cell,
        kind: u16,
        angle: u16,
        delete: bool,
        destroy_npc: bool,
    ) -> bool {
        let before = self.map_objects.at(cell).map(|o| (o.kind, o.angle));
        if !self.map_objects.set(cell, kind, angle, delete, destroy_npc) {
            return false;
        }
        let after = self.map_objects.at(cell).map(|o| (o.kind, o.angle));
        self.restamp_object(cell, before, after);
        true
    }

    /// Bring the grid's object footprints from the placement it painted at load (`placed`) to the
    /// object table the world holds now (r63, item 12). A loaded save's table is the current
    /// state - a gate a script opened, an object it removed or one it placed - so the object bits
    /// and their blocking must follow it, and an animated object's blocking agrees with the state
    /// the table carries. The caller passes the anchors the grid was stamped from (for a load, the
    /// map-derived table before it is replaced).
    pub fn resync_object_blocking(&mut self, placed: &[(Cell, u16, u16)]) {
        let mut after: BTreeMap<Cell, (u16, u16)> = self
            .map_objects
            .iter()
            .map(|o| (o.cell, (o.kind, o.angle)))
            .collect();
        for (cell, kind, angle) in placed {
            let now = after.remove(cell);
            self.restamp_object(*cell, Some((*kind, *angle)), now);
        }
        // An object the table has and the grid never painted (a script placed it before the save).
        for (cell, (kind, angle)) in after {
            self.restamp_object(cell, None, Some((kind, angle)));
        }
    }

    /// Bring the grid's building footprints from the records the world holds (the map's
    /// placement after a fresh build) to `keep`, the records a save carries (r63, item 12): a
    /// building the save lost leaves no blocked cell behind, and one the save has that the map
    /// never placed gets its footprint, so a reload's walkable ground is the save's.
    pub fn restamp_buildings(
        &mut self,
        keep: &BTreeMap<u16, crate::rts::construction::BuildingRecord>,
    ) {
        let lives: Vec<(Cell, u8, u16)> = keep
            .values()
            .filter(|r| r.owner != crate::buildings::NO_OWNER)
            .map(|r| (r.cell, r.kind, r.angle))
            .collect();
        let kept: std::collections::BTreeSet<Cell> = lives.iter().map(|(c, _, _)| *c).collect();
        let gone: Vec<(Cell, u8, u16)> = self
            .rts
            .records
            .values()
            .filter(|r| r.owner != crate::buildings::NO_OWNER && !kept.contains(&r.cell))
            .map(|r| (r.cell, r.kind, r.angle))
            .collect();
        let had: std::collections::BTreeSet<Cell> = self
            .rts
            .records
            .values()
            .filter(|r| r.owner != crate::buildings::NO_OWNER)
            .map(|r| r.cell)
            .collect();
        for (cell, kind, angle) in gone {
            let cells: Vec<Cell> = self
                .building_cells(kind, angle)
                .into_iter()
                .filter_map(|(dx, dy, _)| {
                    Some(Cell::new(
                        u16::try_from(i32::from(cell.x) + dx).ok()?,
                        u16::try_from(i32::from(cell.y) + dy).ok()?,
                    ))
                })
                .collect();
            crate::footprint::remove_building(&mut self.grid, cell, &cells);
            self.blocking_changed(cell, cell);
        }
        let Some(catalog) = self.footprints.clone() else {
            return;
        };
        for (cell, kind, angle) in lives {
            if had.contains(&cell) {
                continue;
            }
            crate::footprint::add_building(&mut self.grid, &catalog, cell, kind, angle);
            self.blocking_changed(cell, cell);
        }
    }

    /// Bring the grid's footprints from `before` to `after` at `anchor` and refresh what walks.
    fn restamp_object(
        &mut self,
        anchor: Cell,
        before: Option<(u16, u16)>,
        after: Option<(u16, u16)>,
    ) {
        if before.is_none() && after.is_none() {
            return;
        }
        let region = {
            let Some(catalog) = self.footprints.as_deref() else {
                return;
            };
            // The cells the table's other objects still cover: a footprint cell two objects
            // share keeps its bits when one of them goes.
            let mut covered = std::collections::BTreeSet::new();
            for o in self.map_objects.iter() {
                if o.cell == anchor {
                    continue;
                }
                for (cell, _) in
                    crate::footprint::covered_cells(&self.grid, catalog, o.cell, o.kind, o.angle)
                {
                    covered.insert(cell);
                }
            }
            let (mut lo, mut hi) = (anchor, anchor);
            {
                let grid = &mut self.grid;
                if let Some((kind, angle)) = before {
                    for (cell, _) in
                        crate::footprint::covered_cells(grid, catalog, anchor, kind, angle)
                    {
                        lo.x = lo.x.min(cell.x);
                        lo.y = lo.y.min(cell.y);
                        hi.x = hi.x.max(cell.x);
                        hi.y = hi.y.max(cell.y);
                    }
                    crate::footprint::remove_object(grid, catalog, anchor, kind, angle, &covered);
                }
                if let Some((kind, angle)) = after {
                    crate::footprint::add_object(grid, catalog, anchor, kind, angle);
                    for (cell, _) in
                        crate::footprint::covered_cells(grid, catalog, anchor, kind, angle)
                    {
                        lo.x = lo.x.min(cell.x);
                        lo.y = lo.y.min(cell.y);
                        hi.x = hi.x.max(cell.x);
                        hi.y = hi.y.max(cell.y);
                    }
                }
            }
            (lo, hi)
        };
        self.blocking_changed(region.0, region.1);
    }

    /// Drop the stored route and the superior-pathing flag (0x006AE920, 0x006AE8D0).
    pub fn clear_route(&mut self, index: u16) {
        self.routes.remove(&index);
        if let Some(f) = self.figures.get_mut(&index) {
            f.job.flags &= !job_flags::SUPERIOR_PATHING;
        }
    }

    /// Back within the direct-search radius: a figure in superior-pathing mode drops its route and
    /// its stored plan, once (0x00722180).
    fn leave_route(&mut self, index: u16) {
        let flagged = self
            .figures
            .get(&index)
            .is_some_and(|f| f.job.flags & job_flags::SUPERIOR_PATHING != 0);
        if flagged {
            self.clear_route(index);
            if let Some(f) = self.figures.get_mut(&index) {
                f.path_code = PathCode::default();
            }
        }
    }

    /// The walk step toward a far target (0x00722180): keep the node route up to date and name the
    /// cell the grid search should walk to, `None` when there is no way.
    fn steer(&mut self, index: u16, from: Cell, goal: Cell) -> Option<Cell> {
        for _ in 0..2 {
            let code_empty = self.figures.get(&index)?.path_code.is_empty();
            let route = self.routes.get(&index).cloned().unwrap_or_default();
            let here = self.quads.leaf_at(from);
            if route.is_empty() {
                if code_empty && here.is_some() && here != self.quads.leaf_at(goal) {
                    if let Some(found) = self.quads.route(from, goal) {
                        if let Some(f) = self.figures.get_mut(&index) {
                            f.job.flags |= job_flags::SUPERIOR_PATHING;
                        }
                        return self.waypoint(index, found, goal);
                    }
                }
                return Some(goal);
            }
            let (first, second) = (route.first().copied(), route.get(1).copied());
            if here.is_some() && here == first {
                if code_empty {
                    return self.waypoint(index, route, goal);
                }
                return Some(goal);
            }
            if here.is_some() && here == second {
                let mut rest = route;
                rest.remove(0);
                return self.waypoint(index, rest, goal);
            }
            if !code_empty {
                return Some(goal);
            }
            // Off the route with no plan in hand: start over from here.
            self.clear_route(index);
        }
        Some(goal)
    }

    /// The cell to search for while on `route` (0x00721A20): the centre of the node two ahead.
    /// Drops the stored plan so the search runs again; a route shorter than four nodes is
    /// dropped and the target itself is the destination.
    fn waypoint(&mut self, index: u16, route: Vec<u32>, goal: Cell) -> Option<Cell> {
        if let Some(f) = self.figures.get_mut(&index) {
            f.path_code = PathCode::default();
        }
        if route.len() < 4 {
            self.clear_route(index);
            return Some(goal);
        }
        let node = route.get(2).and_then(|&n| self.quads.node(n))?;
        let (size, centre) = (node.size, Cell::new(node.x, node.y));
        let usable = self
            .grid
            .cell(centre)
            .is_some_and(|c| c.path_bits != 0 && c.sector != 0);
        let target = if usable {
            centre
        } else {
            self.nudge(index, centre, size)
        };
        if target == Cell::new(0, 0) {
            self.clear_route(index);
            return None;
        }
        self.routes.insert(index, route);
        Some(target)
    }

    /// The nearest standing place to an unusable waypoint (0x0074EAE0): the first cell in the
    /// order of the engine's offset table ([`crate::spells::spiral`], 0x006C1BA0), up to the
    /// table's index `4 r (r + 1)`, that is walkable, has no work mark, lies in the walker's
    /// sector and is not held by a figure that stays put. `(0, 0)` when none.
    pub(crate) fn nudge(&self, index: u16, centre: Cell, radius: u16) -> Cell {
        let Some(own) = self.figures.get(&index).map(|f| f.cell) else {
            return Cell::new(0, 0);
        };
        self.nudge_in_sector(self.grid.sector(own), centre, radius)
    }

    /// The target cell of a mode-2/3 walk (0x006D2484): target kind 1 the figure's current cell
    /// (the live target of PATH-01-T4), kind 3 the map object's cell, kinds 4/5 the target words
    /// (the cast's aimed cell). A cell in sector 0 is replaced by the first standing place of the
    /// engine's offset-table nudge (0x0074EAE0, lenient) in the walker's sector: rings 1..=5 for
    /// an object only when `param1` is false (mode 3's near-radius call passes true and keeps
    /// the raw object cell), rings 1..=15 for a map position always (the kind 4/5 arm does not
    /// test the parameter). No standing place keeps the raw cell. The cell is the walk's target
    /// only: the order's target words, and so the spell's landing cell, are not changed.
    fn walk_target_cell(&self, index: u16, param1: bool) -> Cell {
        let Some(f) = self.figures.get(&index) else {
            return Cell::default();
        };
        let stored = Cell::new(f.job.walk_to.0, f.job.walk_to.1);
        let (raw, rings, nudge) = match f.job.target.kind {
            1 => {
                let live = self
                    .figures
                    .get(&f.job.target.index)
                    .filter(|t| !t.is_free())
                    .map(|t| t.cell);
                (live.unwrap_or(stored), 0u16, false)
            }
            3 => {
                let at = self
                    .map_objects
                    .object(f.job.target.index)
                    .map_or(stored, |o| o.cell);
                (at, 5u16, !param1)
            }
            4 | 5 => (Cell::new(f.job.target.x, f.job.target.y), 15u16, true),
            _ => (stored, 0u16, false),
        };
        if !nudge || self.grid.sector(raw) != 0 {
            return raw;
        }
        let sector = self.grid.sector(f.cell);
        self.nudge_rings(sector, raw, rings, true).unwrap_or(raw)
    }

    /// [`World::nudge`] for a walker that is no figure: a formation's leader cell names the
    /// sector (0x0074EAE0 is called with figure 0 for a formation).
    pub(crate) fn nudge_in_sector(&self, sector: u16, centre: Cell, radius: u16) -> Cell {
        self.nudge_rings(sector, centre, radius, false)
            .unwrap_or(Cell::new(0, 0))
    }

    /// The offset-table standing-place search (0x0074EAE0) in `sector`: spiral indices from 0
    /// (or from 1 when `skip_centre` is set, the rings 1..lo call) up to `4 r (r + 1)`, the
    /// first cell in the map with path bits, no work mark, in the sector and not held by a
    /// figure that stays put (lenient: a mobile figure's cell is allowed).
    fn nudge_rings(
        &self,
        sector: u16,
        centre: Cell,
        radius: u16,
        skip_centre: bool,
    ) -> Option<Cell> {
        let occupants = self.occupants(0);
        let size = i32::from(self.grid.size());
        let r = usize::from(radius);
        let last = 4usize.saturating_mul(r).saturating_mul(r + 1);
        let start = usize::from(skip_centre);
        let count = last.saturating_add(1).saturating_sub(start);
        for &(dx, dy) in crate::spells::spiral().iter().skip(start).take(count) {
            let (x, y) = (
                i32::from(centre.x) + i32::from(dx),
                i32::from(centre.y) + i32::from(dy),
            );
            if x < 0 || y < 0 || x >= size || y >= size {
                continue;
            }
            let cell = Cell::new(x as u16, y as u16);
            let Some(c) = self.grid.cell(cell) else {
                continue;
            };
            if c.path_bits == 0 || c.flags & 0x0100 != 0 || c.sector != sector {
                continue;
            }
            if occupants.get(&cell) == Some(&Occupant::Stationary) {
                continue;
            }
            return Some(cell);
        }
        None
    }

    pub(crate) fn take_step(&mut self, index: u16, direction: Direction, code: PathCode) {
        // A rooted figure does not step; its walk handler tries again next tick (0x007693A0:
        // flag 0x20 and Roots, Roots Area or Feet of Clay on it; `spells/nature.rs`).
        if self.rooted(index) {
            return;
        }
        let Some(f) = self.figures.get(&index) else {
            return;
        };
        // A tower's shooter never steps (RTS-01-13, `Figure::is_immobile`).
        if f.is_immobile() {
            return;
        }
        let Some(to) = f.cell.step(direction) else {
            return;
        };
        let Some(f) = self.figures.get_mut(&index) else {
            return;
        };
        f.job.flags &= !job_flags::START_WALK;
        f.last_direction = f.direction;
        f.direction = direction;
        // A used-up plan leaves no step in progress either (T-000 tick 1423, T-001).
        f.path_direction = if code.is_empty() {
            Direction::default()
        } else {
            direction
        };
        f.path_code = code;
        f.cell = to;
        self.arm_step(index);
    }

    /// Arm the time of the step a figure has just taken in its facing direction (0x006F09B0 with
    /// the cost of FIG-JOB-08): countdown, step length and the carries. The terrain term is the
    /// tile table's walk cost (byte 10) of the cell left and the cell entered (WORLD-01-02,
    /// 0x006F7F68 reads both through GetBlockValue, 0x00678DD0).
    pub(crate) fn arm_step(&mut self, index: u16) {
        let Some(cell) = self.figures.get(&index).map(|f| f.cell) else {
            return;
        };
        let direction = self
            .figures
            .get(&index)
            .map(|f| f.direction)
            .unwrap_or_default();
        let (dx, dy) = direction.delta();
        let (bx, by) = (i32::from(cell.x) - dx, i32::from(cell.y) - dy);
        let cost_to = self.grid.walk_cost(cell);
        // The cell behind (0x006F7F68 reads the current cell and the one its opposite direction
        // leads to); off the map the engine's wrapped array read finds a type-0 cell, cost 0.
        let cost_from = if bx < 0 || by < 0 {
            0
        } else {
            self.grid.walk_cost(Cell::new(bx as u16, by as u16))
        };
        let Some(row) = self.figures.get(&index).map(|f| self.jobs.row(f.job.id)) else {
            return;
        };
        let job_row = row;
        let Some(f) = self.figures.get_mut(&index) else {
            return;
        };
        let stamina = *f.stats.get(AttributeId::Stamina);
        let life = *f.stats.get(AttributeId::Life);
        let timing = step_timing(&StepInput {
            cost_from,
            cost_to,
            job_row,
            direction: f.direction,
            last_direction: f.last_direction,
            stamina_current: stamina.current(),
            stamina_max: i32::from(stamina.max()),
            stamina_percent_left: stamina.percent_left(),
            life_current: life.current(),
            life_max: i32::from(life.max()),
            walk_speed: f.stats.walk_speed().max(),
            carry: f.countdown_carry,
            formation_modifier: f.formation_walk_modifier,
            running: f.job.flags & job_flags::RUN_MODE != 0,
            half_time: f.has_flag(figure_flags::HALF_STEP_TIME),
        });
        f.countdown = timing.ticks;
        f.anim_length = timing.ticks;
        f.countdown_carry = timing.carry;
        f.anim_carry = timing.anim_carry;
    }

    /// Arrival: enter idle with the job table's dwell (FIG-JOB-05). The idle handler itself (its
    /// random extra tick, the carry reset) first runs when that dwell has passed (T-001). A
    /// queued order starts instead of idling (INPUT-01-21).
    pub(crate) fn enter_idle(&mut self, index: u16) {
        if self.advance_queued_order(index) {
            return;
        }
        // A civilian idles in job 1 [trace T-001: workers 38 -> 1 with 0xA0].
        if self
            .figures
            .get(&index)
            .is_some_and(|f| crate::rts::is_civilian(f.job.task))
        {
            self.civilian_idle(index);
            return;
        }
        // A pet idles in its own routine job (the dispatcher's kind rule: 12 -> 106).
        if self
            .figures
            .get(&index)
            .is_some_and(|f| f.job.task == crate::figure::KIND_PET)
        {
            self.set_idle(index, crate::handlers::IdleExit::Finished);
            return;
        }
        let dwell = self.jobs.dwell(JobId::WARRIOR_NOTHING);
        if let Some(f) = self.figures.get_mut(&index) {
            f.job.id = JobId::WARRIOR_NOTHING;
            enter_job_flags(f, JobId::WARRIOR_NOTHING);
            // The empty-order reset (0x006AE940, FIG-JOB-07): arriving empties the order
            // record — the target, the action pair and the walk goal go with the job that
            // ended, so no stale order word survives into the idle.
            f.job.target = crate::job::JobTarget::default();
            f.job.action_type = 0;
            f.job.action_sub = 0;
            f.job.walk_to = (f.cell.x, f.cell.y);
            f.job.walking_mode = 0;
            f.countdown = dwell;
            f.anim_length = dwell;
            f.path_code = PathCode::default();
        }
    }
}

/// Whether a pending order may replace the figure's current job now — the gate at the head of
/// the switch `0x006E2A50` (FIG-JOB-04), read against its two predicates:
///
/// - countdown below 2: jobs 0x44 (68) and 0x45 (69) are refused outright; the rest switch
///   unless the trigger test `0x006E0770` (jobs 7, 0x2B, 0x67, 0x8A, or 39 with a figure target)
///   or job 0x0E asks `0x006E3A40`, whose refusal list (7, 0x8A, 0x4A, 0x44, 0x45, 0x51, 0x0E)
///   nets out to refusing {7, 14, 68, 69, 138} below 2 — 14 included, whatever summary said:
///   the `0x0E` clause asks `0x006E3A40(0x0E)`, which answers 0. Every other job switches at
///   once, whatever its countdown.
/// - countdown 2 or more: `0x006E39E0` decides — refuse when `0x006E3DE0` names the job (the
///   fifty ids in [`interrupt_refused`]) or it is one of 7, 0x8A, 0x28, 0x47, 0x4A, 0x44, 0x45,
///   0x51, 0x0E. (T-001: walking 38/125 and fighting 40 switch only below 2 — 38 and 125 are
///   `0x006E3DE0` jobs, 40 is in the nine.)
///
/// The idle jobs 1 and 42 are in neither refusal set, so they switch at any countdown, as
/// before. The stop validator `0x006F91AD` (INPUT-01-09) is the other half of the stop order:
/// the job half of it is [`stop_job_allowed`] (`0x006E3A40`); its owner half belongs to the
/// command's issuing player, which the world does not see.
fn may_switch(f: &Figure) -> bool {
    if f.countdown < 2 {
        !matches!(f.job.id.0, 7 | 0x0E | 0x44 | 0x45 | 0x8A)
    } else {
        !interrupt_refused(f.job.id.0)
    }
}

/// `0x006E39E0`: from countdown 2, the jobs that may not be interrupted — the `0x006E3DE0`
/// list (fifty ids: walks, work and door jobs among them) and the nine 7, 0x0E, 0x28, 0x44,
/// 0x45, 0x47, 0x4A, 0x51, 0x8A.
fn interrupt_refused(id: u16) -> bool {
    matches!(
        id,
        7 | 0x0E | 0x28 | 0x44 | 0x45 | 0x47 | 0x4A | 0x51 | 0x8A
    ) || walk_or_work(id)
}

/// Whether a hit may throw a figure out of job `id` (0x006F4A57): the job may stop (0x006E3A40)
/// and is not on 0x006E3DE0's list.
pub(crate) fn stagger_allowed(id: JobId) -> bool {
    stop_job_allowed(id) && !walk_or_work(id.0)
}

/// `0x006E3DE0`: the fifty walk, work and door jobs.
fn walk_or_work(id: u16) -> bool {
    matches!(
        id,
        2 | 6
            | 8
            | 9
            | 0x0D
            | 0x0F
            | 0x10
            | 0x11
            | 0x16
            | 0x18
            | 0x1B
            | 0x1D
            | 0x21
            | 0x24
            | 0x26
            | 0x27
            | 0x2D
            | 0x31
            | 0x35
            | 0x37
            | 0x3A
            | 0x3D
            | 0x42
            | 0x48
            | 0x49
            | 0x4D
            | 0x4F
            | 0x50
            | 0x54
            | 0x56
            | 0x58
            | 0x59
            | 0x5B
            | 0x5D
            | 0x60
            | 0x66
            | 0x6B
            | 0x6E
            | 0x7D
            | 0x7F
            | 0x81
            | 0x84
            | 0x85
            | 0x8B
            | 0x8D
            | 0x90
            | 0x91
            | 0x92
            | 99
            | 100
    )
}

/// The job half of the stop validator `0x006F91AD` — `0x006E3A40` verbatim: a stop order is
/// refused (the figure keeps its job) for jobs 7, 0x0E, 0x44, 0x45, 0x4A, 0x51 and 0x8A.
pub(crate) fn stop_job_allowed(id: JobId) -> bool {
    !matches!(id.0, 7 | 0x0E | 0x44 | 0x45 | 0x4A | 0x51 | 0x8A)
}

/// FIG-JOB-05: the flag changes on entering a job (the subset for idle, walking and fighting).
pub(crate) fn enter_job_flags(f: &mut Figure, id: JobId) {
    f.flags &= !figure_flags::NO_WAY_TO_TARGET;
    f.job.flags &= !(job_flags::WAR | job_flags::CHECK_BATTLE | job_flags::BLOW_MARKS);
    let mode_checks_battle = matches!(f.job.walking_mode, 0 | 2);
    match id {
        JobId::NOTHING | JobId::WARRIOR_NOTHING | JobId::HIT_TARGET => {
            f.job.flags |= job_flags::CHECK_BATTLE;
        }
        // FIG-JOB-05: 106 and 142 join 1/42/140 in the CHECK_BATTLE list.
        JobId::PET_IDLE | JobId::WAR_TOWER_IDLE => f.job.flags |= job_flags::CHECK_BATTLE,
        JobId::GOTO | JobId::WALK_TO_NPC if mode_checks_battle => {
            f.job.flags |= job_flags::CHECK_BATTLE;
        }
        JobId::HUNT_TARGET => {
            if mode_checks_battle {
                f.job.flags |= job_flags::CHECK_BATTLE;
            }
            f.job.flags |= job_flags::WAR | job_flags::RUN_MODE;
        }
        // FIG-JOB-05: jobs 8 and 141 take WAR + CHECK_BATTLE and run.
        JobId::WALK_TO_ATTACK_BUILDING | JobId::WALK_TO_ATTACK_MONUMENT => {
            f.job.flags |= job_flags::WAR | job_flags::CHECK_BATTLE | job_flags::RUN_MODE;
        }
        JobId::MANUAL_WALK_TO_TARGET => f.job.flags |= job_flags::RUN_MODE,
        _ => {}
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::{GridPlanner, JobTable, MapGrid};

    /// FIG-JOB-04 (0x006E2A50 gate, 0x006E39E0/0x006E3A40): below countdown 2 only
    /// {7, 14, 68, 69, 138} refuse; from 2 up the `0x006E39E0` lists refuse (38 and 125 by
    /// `0x006E3DE0`, 40 among the nine). The stop validator's job half (`0x006E3A40`) refuses
    /// {7, 14, 68, 69, 74, 81, 138} at any countdown.
    #[test]
    fn the_switch_gate_refuses_the_named_jobs() {
        let figure = |id: u16, countdown: u16| {
            let mut f = Figure::default();
            f.job.id = JobId(id);
            f.countdown = countdown;
            f
        };
        // Below 2: the five refused, the rest — 74 and 81 included — switch at once.
        for id in [7u16, 14, 68, 69, 138] {
            assert!(!may_switch(&figure(id, 0)), "job {id} below 2 refuses");
            assert!(!may_switch(&figure(id, 1)), "job {id} at 1 refuses");
        }
        assert!(may_switch(&figure(74, 0)));
        assert!(may_switch(&figure(81, 1)));
        assert!(may_switch(&figure(38, 1)));
        assert!(may_switch(&figure(40, 0)));
        // From 2 up: 38/125 (the 0x006E3DE0 list), 40/74/81 (the nine) refuse; 39, 103 and
        // the idles switch.
        assert!(!may_switch(&figure(38, 5)));
        assert!(!may_switch(&figure(125, 2)));
        assert!(!may_switch(&figure(40, 3)));
        assert!(!may_switch(&figure(74, 5)));
        assert!(!may_switch(&figure(81, 5)));
        assert!(!may_switch(&figure(39, 5)), "39 is a 0x006E3DE0 job");
        assert!(may_switch(&figure(103, 3)));
        assert!(may_switch(&figure(JobId::NOTHING.0, 9)));
        assert!(may_switch(&figure(JobId::WARRIOR_NOTHING.0, 9)));
        // The stop validator's job list (0x006E3A40).
        for id in [7u16, 14, 68, 69, 74, 81, 138] {
            assert!(!stop_job_allowed(JobId(id)), "stop refused in job {id}");
        }
        assert!(stop_job_allowed(JobId(38)));
        assert!(stop_job_allowed(JobId::WARRIOR_NOTHING));
    }

    /// INPUT-01-09 (0x006F91AD): a stop order to a figure in a refused job (68 here) does not
    /// take; in an ordinary walk job (38) it writes the pending idle.
    #[test]
    #[allow(clippy::expect_used)]
    fn a_stop_order_is_refused_in_a_refused_job() {
        use crate::orders::{Order, OrderMode};

        let mut w = World::new(MapGrid::flat(48), JobTable::from_millis(&[]));
        let mut door = Figure {
            owner: 1,
            cell: Cell::new(20, 20),
            ..Figure::default()
        };
        door.job.id = JobId(68);
        door.countdown = 5;
        w.insert(9, door);
        assert!(
            !w.issue(9, Order::Stop, OrderMode::Now),
            "no stop while entering a building"
        );
        assert_eq!(
            w.figure(9).map(|f| f.next_job.id),
            Some(JobId::default()),
            "nothing was pended"
        );

        let mut walker = Figure {
            owner: 1,
            cell: Cell::new(21, 20),
            ..Figure::default()
        };
        walker.job.id = JobId(38);
        walker.countdown = 5;
        w.insert(10, walker);
        assert!(w.issue(10, Order::Stop, OrderMode::Now));
        assert_eq!(
            w.figure(10).map(|f| f.next_job.id),
            Some(JobId::WARRIOR_NOTHING)
        );
    }

    /// FIG-JOB-07 (0x006AE940): entering the warrior idle on arrival empties the order
    /// record — target, action pair, walk goal and walking mode do not survive the job.
    #[test]
    #[allow(clippy::expect_used)]
    fn entering_idle_empties_the_order_record() {
        let mut w = World::new(MapGrid::flat(48), JobTable::from_millis(&[]));
        let mut soldier = Figure {
            owner: 1,
            cell: Cell::new(10, 10),
            race: 1,
            ..Figure::default()
        };
        soldier.job.task = 11;
        soldier.job.id = JobId::GOTO;
        soldier.job.target = crate::job::JobTarget {
            kind: 1,
            index: 9,
            x: 5,
            y: 6,
        };
        soldier.job.action_type = 10_000;
        soldier.job.action_sub = 77;
        soldier.job.walk_to = (3, 4);
        soldier.job.walking_mode = 1;
        w.insert(9, soldier);

        w.enter_idle(9);

        let f = w.figure(9).expect("the soldier");
        assert_eq!(f.job.id, JobId::WARRIOR_NOTHING);
        assert_eq!(f.job.target, crate::job::JobTarget::default());
        assert_eq!(f.job.action_type, 0);
        assert_eq!(f.job.action_sub, 0);
        assert_eq!(f.job.walk_to, (10, 10));
        assert_eq!(f.job.walking_mode, 0);
    }

    /// The dense table answers exactly what the tree of [`World::occupants`] does: later figures
    /// overwrite earlier ones on a shared cell, the excluded, dead and free ones are left out,
    /// and a second table built after the first was dropped starts clean.
    #[test]
    fn the_occupancy_table_answers_like_the_occupants_tree() {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        let jobs = [0u16, 4, 5, 7, 14, 99, 138, 139, 255, 300, 1000];
        for i in 0..40u16 {
            let mut f = Figure {
                cell: Cell::new((i * 7) % 12 + 3, (i * 5) % 9 + 4),
                owner: 1,
                ..Figure::default()
            };
            f.job.id = JobId(jobs[usize::from(i) % jobs.len()]);
            if i % 11 == 5 {
                f.flags |= figure_flags::DEAD;
            }
            if i % 13 == 7 {
                f.owner = 0xFFFF;
            }
            w.figures.insert(i, f);
        }
        for pass in 0..2 {
            for except in [u16::MAX, 3, 17] {
                let tree = w.occupants(except);
                let table = w.occupancy(except);
                for y in 0..32u16 {
                    for x in 0..32u16 {
                        let cell = Cell::new(x, y);
                        assert_eq!(table.get(cell), tree.get(&cell).copied(), "pass {pass}");
                        assert_eq!(table.holds(cell), tree.contains_key(&cell));
                    }
                }
            }
        }
        for id in 0..2000u16 {
            assert_eq!(
                stationary_job(id),
                STATIONARY_JOBS.contains(&id),
                "job {id}"
            );
        }
    }

    /// 0x006FE38A: a figure under Illuminate (spell line 0x0B) reads the hit-chance daylight as
    /// full day, so a race-1 attacker keeps its hit chance at night (COMBAT-01-02).
    #[test]
    fn an_illuminated_attacker_reads_full_daylight() {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        w.tick = 10_200; // midnight: no light
        let mut f = Figure {
            owner: 1,
            race: 1,
            ..Figure::default()
        };
        f.job.id = JobId::WARRIOR_NOTHING;
        w.insert(1, f);
        assert_eq!(w.hit_context(1).daylight, 0, "midnight");
        w.handlers.spells.insert_row(crate::spells::SpellRow {
            id: 0x111,
            line: crate::combat::ILLUMINATE_LINE,
            ..crate::spells::SpellRow::default()
        });
        w.add_spell(
            0x111,
            crate::spells::SpellTarget::figure(1),
            crate::spells::SpellTarget::figure(1),
        )
        .unwrap();
        assert_eq!(w.hit_context(1).daylight, 256, "Illuminate reads full day");
    }

    /// CORE-01-07 stage 9: an empty world's tick still draws one `Random(100)`, the last draw of
    /// the tick, and keeps it as the weather roll (T-001 ticks 3 and 4: one draw each).
    #[test]
    fn a_quiet_tick_draws_the_random_event_timers_roll() {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        w.rng = GameRng::from_words(27, 41618, 46634);
        w.tick = 2;
        let mut expect = w.rng;
        for traced in [(8, 32023, 11358), (32, 27185, 54458)] {
            w.step(&mut GridPlanner);
            let roll = expect.draw(100);
            assert_eq!(w.rng, expect);
            assert_eq!(w.rng.words(), traced);
            assert_eq!(u16::from(w.weather_roll), roll);
        }
    }
}

#[cfg(test)]
mod near_radius_tests {
    use super::*;

    /// PATH-01-12 (0x00722180): 18 cells, wider only for an approach whose range is above 12.
    #[test]
    fn an_approach_with_a_long_range_searches_straight_from_farther_off() {
        let mut figure = Figure {
            range_max: 20,
            ..Figure::default()
        };
        for (mode, radius) in [(1, NEAR_RADIUS), (2, 30), (3, 30)] {
            figure.job.pathing_mode = mode;
            assert_eq!(near_radius(&figure), radius, "mode {mode}");
        }
        figure.range_max = 5;
        figure.job.pathing_mode = 2;
        assert_eq!(near_radius(&figure), NEAR_RADIUS);
        figure.range_max = 15;
        assert_eq!(near_radius(&figure), 23, "22.5, rounded");
    }
}

#[cfg(test)]
mod nudge_tests {
    use super::*;

    /// PATH-01-12 (0x0074EAE0): the standing place is taken in the order of the engine's offset
    /// table - the centre, the four straight neighbours (+x, +y, -x, -y), the four diagonals,
    /// then the turns of (2, 0) - and not ring row by ring row, which would take (-1, -1) first.
    #[test]
    fn the_standing_place_is_taken_in_the_offset_tables_order() {
        let mut world = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        let centre = Cell::new(16, 16);
        let sector = world.grid.sector(centre);
        let order = [
            (0, 0),
            (1, 0),
            (0, 1),
            (-1, 0),
            (0, -1),
            (1, 1),
            (-1, 1),
            (-1, -1),
            (1, -1),
            (2, 0),
            (0, 2),
            (-2, 0),
            (0, -2),
        ];
        for (n, (dx, dy)) in order.into_iter().enumerate() {
            let at = Cell::new((16 + dx) as u16, (16 + dy) as u16);
            assert_eq!(world.nudge_in_sector(sector, centre, 2), at, "step {n}");
            if n == 9 {
                // Radius 1 ends at index 8: with the 3 x 3 square taken it finds nothing.
                assert_eq!(world.nudge_in_sector(sector, centre, 1), Cell::new(0, 0));
            }
            // Take the cell away: no path bits.
            let state = world.grid.cell(at).copied().unwrap_or_default();
            world.grid.set_dynamic(at, state.flags, state.sector, 0);
        }
    }
}
