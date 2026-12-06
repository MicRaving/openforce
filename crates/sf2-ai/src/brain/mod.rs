// SPDX-License-Identifier: GPL-3.0-or-later
//! A clan's decision: the engine's construction step (`+0x1A0`, `SF2-AI-PLANNER`) and its military
//! step (`+0x1A4`, [`military`]) as one [`StepHooks`] implementation. For the construction half: One decision reads a snapshot of the seat's own
//! state, trains ([`production`]), asks the three builders for their next building
//! ([`economy`] the resource one, this module the defence and military ones), places the one the
//! planner takes and puts the workers to work.
//!
//! A [`Brain`] holds one state per player and is shared by every seat; it only answers
//! [`Command`]s.

pub mod economy;
pub mod military;
pub mod production;
pub mod tech;

use std::collections::{BTreeMap, BTreeSet};

use sf2_data::ai::ClanParameter;
use sf2_game::codec::{codec_enum, codec_struct, CodecError, Reader, Writer};
use sf2_game::goods::is_titan;
use sf2_game::{Command, Deposit, EntityClass, EntityId, Population, Rng};

use crate::clan::Clan;
use crate::step::StepHooks;
use crate::view::ClanView;

pub use economy::Job;
pub use military::{MilitaryState, MilitaryStats, Variant};
pub use production::UnitOrder;
pub use tech::{Candidate, Race, Step, TechBook};

use tech::{needs_met, next_branch, WalkState};

/// Clan flag 0: the clan is in a fight.
pub const FLAG_ATTACKED: u8 = 0;
/// Clan flag 1: a figure or building of the clan was lost, or an enemy appeared, where it lives.
pub const FLAG_LOST: u8 = 1;
/// Clan flag 2: a worker of the clan is near the enemy; its things are hit at home.
pub const FLAG_WORKER_THREATENED: u8 = 2;
/// Clan flag 3: the clan builds an army.
pub const FLAG_ARMY: u8 = 3;
/// Clan flag 4: the attack chooser found no enemy anywhere.
pub const FLAG_NO_TARGET: u8 = 4;
/// Clan flag 5: set with flag 4.
pub const FLAG_NO_TARGET_TOO: u8 = 5;
/// Clan flag 6: a worker was lost away from the clan.
pub const FLAG_WORKER_LOST_AWAY: u8 = 6;
/// Clan flag 7: airborne enemies were seen.
pub const FLAG_AIRBORNE_SEEN: u8 = 7;
/// Clan flags 9 and 10, read by the branch walk.
pub const FLAG_NINE: u8 = 9;
/// Clan flag 10.
pub const FLAG_TEN: u8 = 10;

/// The military builder sets the army flag once it holds more than this many buildings
/// (`src: 0x00A639F0 [decomp]`).
pub const ARMY_AT_BUILDINGS: usize = 4;

/// The towers a clan keeps at most (`src: 0x00A6C850 [decomp]`).
pub const TOWER_CAP: usize = 20;

/// The towers after which tower upgrades are asked for (`src: 0x00A6C850 [decomp]`).
pub const TOWERS_BEFORE_UPGRADES: usize = 3;

/// Ticks a building that found no site is not proposed again (`src: 0x00A7DFE0 [decomp]`).
pub const RETRY_TICKS: u64 = 3000;

/// Parameter 3 below this counts as this in the defence roll (`src: 0x00A639F0 [decomp]`).
pub const DEFENCE_FLOOR: u32 = 40;

/// The engine's game mode, which several numbers depend on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GameMode {
    /// Mode 1.
    #[default]
    Campaign,
    /// Mode 2.
    Coop,
    /// Mode 3, player against player.
    Skirmish,
}

/// The one order the planner holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Place a building.
    Building(u16),
    /// Upgrade a building.
    Upgrade {
        /// The building entity.
        building: EntityId,
        /// Its row id.
        kind: u16,
        /// The upgrade id.
        upgrade: u16,
    },
}

/// Counters of one clan's construction side.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BrainStats {
    /// Train orders returned.
    pub trained_orders: u64,
    /// Placement orders returned.
    pub placed_orders: u64,
    /// Upgrade orders returned.
    pub upgrade_orders: u64,
    /// Buildings given up for want of a site.
    pub no_site: u64,
}

/// What the brain remembers for one player.
#[derive(Debug, Clone)]
pub struct BrainState {
    rng: Rng,
    flags: BTreeMap<u8, u32>,
    /// The building order held.
    pub plan: Option<Plan>,
    /// The unit order held.
    pub unit_order: Option<UnitOrder>,
    /// What each worker is doing.
    pub jobs: BTreeMap<u32, Job>,
    blocked: BTreeMap<u16, u64>,
    /// Sites no builder made progress on, with the tick they may be tried again.
    abandoned: BTreeMap<u32, u64>,
    upgrading: BTreeMap<(u32, u16), u64>,
    /// The military strategy 1..3, rolled once.
    pub strategy: Option<u8>,
    /// The candidates of the branch walk (the engine's allow list).
    pub candidates: Vec<Candidate>,
    /// The last branch the walk chose; the world has no research order yet.
    pub research: Option<u32>,
    /// The counters.
    pub stats: BrainStats,
    /// The military side.
    pub military: MilitaryState,
}

impl BrainState {
    fn new(seed: u16, player: &str) -> Self {
        let name = player
            .bytes()
            .fold(0x9DC5u16, |h, b| h.rotate_left(5) ^ u16::from(b));
        Self {
            rng: Rng::from_words(seed, name, 0xB2FD),
            flags: BTreeMap::new(),
            plan: None,
            unit_order: None,
            jobs: BTreeMap::new(),
            blocked: BTreeMap::new(),
            abandoned: BTreeMap::new(),
            upgrading: BTreeMap::new(),
            strategy: None,
            candidates: Vec::new(),
            research: None,
            stats: BrainStats::default(),
            military: MilitaryState::default(),
        }
    }

    /// A clan flag; 0 when never set.
    #[must_use]
    pub fn flag(&self, id: u8) -> u32 {
        self.flags.get(&id).copied().unwrap_or(0)
    }

    /// Set a clan flag (`src: 0x00A52010 [decomp]`).
    pub fn set_flag(&mut self, id: u8, value: u32) {
        self.flags.insert(id, value);
    }

    fn is_blocked(&self, building: u16, now: u64) -> bool {
        self.blocked
            .get(&building)
            .is_some_and(|until| now < *until)
    }
}

/// One building of the seat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OwnBuilding {
    /// The entity.
    pub id: EntityId,
    /// The 9008 id.
    pub kind: u16,
    /// Where, `[x, z]`.
    pub at: [f32; 2],
    /// Whether it is finished.
    pub complete: bool,
    /// The work put into it while it is a site, in milliseconds.
    pub progress: u32,
}

/// The seat's own state at one decision.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// The world tick.
    pub now: u64,
    /// The race, from a headquarters or a worker.
    pub race: Option<Race>,
    /// The seat's buildings.
    pub buildings: Vec<OwnBuilding>,
    /// The ids of its finished building rows.
    pub finished_kinds: BTreeSet<u16>,
    /// The upgrades finished on its buildings.
    pub upgrades: BTreeSet<u16>,
    /// Its workers and where they stand.
    pub workers: BTreeMap<u32, [f32; 2]>,
    /// Living figures per unit id, queued ones included.
    pub units: BTreeMap<u32, u32>,
    /// The queue length of each finished building.
    pub queues: BTreeMap<u32, usize>,
    /// The population counters.
    pub population: Population,
    /// The stock per goods kind.
    pub goods: BTreeMap<u8, i64>,
    /// The map's deposits.
    pub deposits: Vec<Deposit>,
    /// The headquarters, else the first building or worker.
    pub home: [f32; 2],
}

impl Facts {
    /// Read the seat's own state through its view.
    #[must_use]
    pub fn gather(view: &dyn ClanView, player: &str) -> Self {
        let mut facts = Facts {
            now: view.tick(),
            population: view.population(player),
            deposits: view.deposits(),
            ..Facts::default()
        };
        for kind in 1..=5u8 {
            facts.goods.insert(kind, view.goods(player, kind));
        }
        for entity in view.own_entities(player) {
            match entity.class {
                EntityClass::Building => {
                    let Ok(kind) = u16::try_from(entity.kind) else {
                        continue;
                    };
                    facts.buildings.push(OwnBuilding {
                        id: entity.id,
                        kind,
                        at: entity.position,
                        complete: entity.complete,
                        progress: view.construction_progress(entity.id).unwrap_or(0),
                    });
                    if entity.complete {
                        facts.finished_kinds.insert(kind);
                        facts.upgrades.extend(view.upgrades_done(entity.id));
                        let queued = view.queued_units(entity.id);
                        facts.queues.insert(entity.id.0, queued.len());
                        for unit in queued {
                            *facts.units.entry(unit).or_default() += 1;
                        }
                    }
                }
                EntityClass::Figure => {
                    let Some(unit) = entity.unit.filter(|u| u.category == 2) else {
                        continue;
                    };
                    *facts.units.entry(unit.id).or_default() += 1;
                    if sf2_game::goods::is_worker(unit.id) {
                        facts.workers.insert(entity.id.0, entity.position);
                    }
                }
                _ => {}
            }
        }
        let kinds: Vec<u16> = facts.buildings.iter().map(|b| b.kind).collect();
        let workers: Vec<u32> = facts
            .units
            .keys()
            .copied()
            .filter(|u| sf2_game::goods::is_worker(*u))
            .collect();
        facts.race = Race::of(&kinds, &workers);
        let hq = facts
            .race
            .and_then(|r| facts.buildings.iter().find(|b| b.kind == r.headquarters));
        facts.home = hq
            .or_else(|| facts.buildings.first())
            .map(|b| b.at)
            .or_else(|| facts.workers.values().next().copied())
            .unwrap_or([0.0, 0.0]);
        facts
    }

    /// The finished buildings.
    pub fn finished(&self) -> impl Iterator<Item = &OwnBuilding> + '_ {
        self.buildings.iter().filter(|b| b.complete)
    }

    /// How many buildings of a row the seat holds, sites included.
    #[must_use]
    pub fn present(&self, kind: u16) -> usize {
        self.buildings.iter().filter(|b| b.kind == kind).count()
    }

    /// Whether a building of a row is still a site.
    #[must_use]
    pub fn unfinished(&self, kind: u16) -> bool {
        self.buildings.iter().any(|b| b.kind == kind && !b.complete)
    }

    /// The queue length of a building.
    #[must_use]
    pub fn queue(&self, building: EntityId) -> usize {
        self.queues.get(&building.0).copied().unwrap_or(0)
    }

    /// Living and queued figures of a unit.
    #[must_use]
    pub fn count(&self, unit: u32) -> u32 {
        self.units.get(&unit).copied().unwrap_or(0)
    }

    /// The stock of a goods kind.
    #[must_use]
    pub fn stock(&self, kind: u8) -> i64 {
        self.goods.get(&kind).copied().unwrap_or(0)
    }

    /// Whether a titan lives or waits in a queue.
    #[must_use]
    pub fn titan_present(&self) -> bool {
        self.units.iter().any(|(unit, n)| is_titan(*unit) && *n > 0)
    }
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The construction side of every clan.
#[derive(Debug, Clone)]
pub struct Brain {
    /// The rows and AI files.
    pub book: TechBook,
    /// The game mode.
    pub mode: GameMode,
    seed: u16,
    players: BTreeMap<String, BrainState>,
}

impl Brain {
    /// A brain over a book. `seed` starts each player's own random stream (the engine draws from
    /// the shared one; the port keeps the world's stream untouched, `SF2-AI-PLANNER`).
    #[must_use]
    pub fn new(book: TechBook, mode: GameMode, seed: u16) -> Self {
        Self {
            book,
            mode,
            seed,
            players: BTreeMap::new(),
        }
    }

    /// Write the state a load needs (`SF2-SAVE-AI`): the seed, the mode and every player's brain,
    /// random stream and military timers included. The book is rebuilt from the product.
    pub fn put_state(&self, w: &mut Writer) {
        w.put(&self.seed);
        w.put(&self.mode);
        w.put(&self.players);
    }

    /// Read the state [`Self::put_state`] wrote into a brain that already has its book.
    ///
    /// # Errors
    ///
    /// [`CodecError`] when the bytes do not hold it.
    pub fn restore_state(&mut self, r: &mut Reader<'_>) -> Result<(), CodecError> {
        self.seed = r.get()?;
        self.mode = r.get()?;
        self.players = r.get()?;
        Ok(())
    }

    /// The state of a player, created on first use.
    pub fn state_mut(&mut self, player: &str) -> &mut BrainState {
        let seed = self.seed;
        self.players
            .entry(player.to_owned())
            .or_insert_with(|| BrainState::new(seed, player))
    }

    /// The state of a player that has decided at least once.
    #[must_use]
    pub fn state(&self, player: &str) -> Option<&BrainState> {
        self.players.get(player)
    }

    /// One military decision of `clan`, reading its influence maps.
    pub fn military_decide(&mut self, clan: &mut Clan, view: &dyn ClanView) -> Vec<Command> {
        let seed = self.seed;
        let state = self
            .players
            .entry(clan.player.clone())
            .or_insert_with(|| BrainState::new(seed, &clan.player));
        military::step(&self.book, self.mode, state, clan, view)
    }

    /// One construction decision of `clan`.
    pub fn decide(&mut self, clan: &Clan, view: &dyn ClanView) -> Vec<Command> {
        let facts = Facts::gather(view, &clan.player);
        let mode = self.mode;
        let seed = self.seed;
        let book = &self.book;
        let state = self
            .players
            .entry(clan.player.clone())
            .or_insert_with(|| BrainState::new(seed, &clan.player));
        let mut rng = state.rng;
        economy::update(state, &facts);
        state.upgrading.retain(|_, until| facts.now < *until);
        let p3 = clan
            .params
            .parameter(ClanParameter::ConstructionOffensivePercent);
        let military = military_count(book, &facts);
        if military > ARMY_AT_BUILDINGS {
            state.set_flag(FLAG_ARMY, 1);
        }
        let trainable = production::trainable(book, &facts).len();
        if !state.candidates.is_empty() {
            let walk = WalkState {
                construction_offensive: p3,
                trainable,
                flag7: state.flag(FLAG_AIRBORNE_SEEN) != 0,
                flag9_or_10: state.flag(FLAG_NINE) != 0 || state.flag(FLAG_TEN) != 0,
            };
            if let Some(found) = next_branch(&state.candidates, &walk, &mut rng) {
                state.research = Some(found);
            }
        }
        let reserved = reserved(book, state);
        let mut commands = production::step(book, mode, state, &facts, &reserved, &mut rng);
        if state.plan.is_none() {
            state.plan = propose(book, mode, state, &facts, p3, trainable, &mut rng);
        }
        let placed = execute(book, state, &facts, view, &clan.player);
        commands.extend(placed);
        commands.extend(economy::hands(state, &facts));
        state.rng = rng;
        commands
    }
}

impl StepHooks for Brain {
    fn construction(&mut self, clan: &mut Clan, view: &dyn ClanView) -> Vec<Command> {
        // The construction object exists only for activation kind 0 (`src: 0x00A3D760`).
        if clan.params.parameter(ClanParameter::ActivationKind) != 0 {
            return Vec::new();
        }
        self.decide(clan, view)
    }

    fn military(&mut self, clan: &mut Clan, view: &dyn ClanView) -> Vec<Command> {
        self.military_decide(clan, view)
    }
}

/// The buildings the military builder holds: the headquarters and the branch buildings.
fn military_count(book: &TechBook, facts: &Facts) -> usize {
    let Some(race) = facts.race else { return 0 };
    let mut members: BTreeSet<u16> = BTreeSet::from([race.headquarters]);
    for step in book.branches(&race).into_iter().flatten() {
        if let Step::Building(id) = step {
            members.insert(id);
        }
    }
    facts
        .buildings
        .iter()
        .filter(|b| members.contains(&b.kind))
        .count()
}

/// The goods the held building order needs, which the unit side may not spend
/// (`src: 0x00A55800 [decomp]`).
fn reserved(book: &TechBook, state: &BrainState) -> BTreeMap<u8, i64> {
    let costs = match state.plan {
        Some(Plan::Building(id)) => book.buildings.get(&id).map(|d| d.costs.clone()),
        Some(Plan::Upgrade { kind, upgrade, .. }) => book
            .buildings
            .get(&kind)
            .and_then(|d| d.upgrades.iter().find(|u| u.id == upgrade))
            .map(|u| u.costs.clone()),
        None => None,
    };
    sf2_game::goods::totals(&costs.unwrap_or_default())
}

/// The military builder's proposal (`SF2-AI-BRANCHES`): the headquarters first, then the
/// branches in the strategy's order; the first missing step of a branch, or nothing while that
/// step is not allowed.
fn military_proposal(book: &TechBook, state: &BrainState, facts: &Facts) -> Option<Plan> {
    let race = facts.race?;
    let allowed = |id: u16| {
        !state.is_blocked(id, facts.now)
            && !book.blacklist.contains(&id)
            && book
                .buildings
                .get(&id)
                .is_some_and(|d| needs_met(&d.needs, &facts.finished_kinds, &facts.upgrades))
    };
    if facts.present(race.headquarters) == 0 {
        return allowed(race.headquarters).then_some(Plan::Building(race.headquarters));
    }
    let branches = book.branches(&race);
    let count = branches.len();
    if count == 0 {
        return None;
    }
    let first = usize::from(state.strategy.unwrap_or(1).saturating_sub(1)) % count;
    for offset in 0..count {
        let Some(chain) = branches.get((first + offset) % count) else {
            continue;
        };
        for step in chain {
            match *step {
                Step::Upgrade { building, upgrade } => {
                    if facts.upgrades.contains(&upgrade)
                        || state.upgrading.keys().any(|(_, u)| *u == upgrade)
                    {
                        continue;
                    }
                    let hall = facts.finished().find(|b| b.kind == building)?;
                    let def = book.buildings.get(&building)?;
                    let entry = def.upgrades.iter().find(|u| u.id == upgrade)?;
                    return needs_met(&entry.needs, &facts.finished_kinds, &facts.upgrades)
                        .then_some(Plan::Upgrade {
                            building: hall.id,
                            kind: building,
                            upgrade,
                        });
                }
                Step::Building(id) => {
                    if facts.present(id) > 0 {
                        continue;
                    }
                    return allowed(id).then_some(Plan::Building(id));
                }
            }
        }
    }
    None
}

/// The defence builder's proposal (`SF2-AI-DEFENCE`).
fn defence_proposal(book: &TechBook, state: &BrainState, facts: &Facts) -> Option<Plan> {
    let race = facts.race?;
    let towers: Vec<&tech::BuildingDef> = book.towers(&race).collect();
    let held = facts
        .buildings
        .iter()
        .filter(|b| towers.iter().any(|t| t.id == b.kind))
        .count();
    if held >= TOWERS_BEFORE_UPGRADES {
        for building in facts.finished() {
            let Some(def) = towers.iter().find(|t| t.id == building.kind) else {
                continue;
            };
            if state.upgrading.keys().any(|(b, _)| *b == building.id.0)
                || def.upgrades.iter().any(|u| facts.upgrades.contains(&u.id))
            {
                continue;
            }
            if let Some(entry) = def
                .upgrades
                .iter()
                .find(|u| needs_met(&u.needs, &facts.finished_kinds, &facts.upgrades))
            {
                return Some(Plan::Upgrade {
                    building: building.id,
                    kind: def.id,
                    upgrade: entry.id,
                });
            }
        }
    }
    if held >= TOWER_CAP {
        return None;
    }
    towers
        .iter()
        .find(|t| {
            !state.is_blocked(t.id, facts.now)
                && needs_met(&t.needs, &facts.finished_kinds, &facts.upgrades)
        })
        .map(|t| Plan::Building(t.id))
}

/// Which builder wins: resource, else the defence on a roll, else the military
/// (`SF2-AI-PLANNER`, `src: 0x00A639F0 [decomp]`).
#[must_use]
pub fn choose(
    resource: Option<Plan>,
    defence: Option<Plan>,
    military: Option<Plan>,
    construction_offensive: u32,
    military_weak: bool,
    roll: u16,
) -> Option<Plan> {
    if resource.is_some() {
        return resource;
    }
    let defend = construction_offensive != 100
        && !(military_weak && military.is_some())
        && u32::from(roll) >= construction_offensive.max(DEFENCE_FLOOR);
    if defend && defence.is_some() {
        return defence;
    }
    military
}

fn propose(
    book: &TechBook,
    mode: GameMode,
    state: &mut BrainState,
    facts: &Facts,
    construction_offensive: u32,
    trainable: usize,
    rng: &mut Rng,
) -> Option<Plan> {
    facts.race?;
    if state.strategy.is_none() {
        state.strategy = Some(roll_strategy(mode, rng.draw(99)));
    }
    let resource = economy::proposal(book, mode, state, facts);
    let military = military_proposal(book, state, facts);
    let defence = defence_proposal(book, state, facts);
    let weak = if mode == GameMode::Skirmish {
        military_count(book, facts) < 4
    } else {
        trainable < 3
    };
    choose(
        resource,
        defence,
        military,
        construction_offensive,
        weak,
        rng.draw(100),
    )
}

/// The military strategy a clan rolls once (`src: 0x00A6B0F0 [decomp]`): in skirmish 80 in 100
/// pick 1, the rest 2; otherwise half pick 1, a quarter 3 and the rest 2.
#[must_use]
pub fn roll_strategy(mode: GameMode, roll: u16) -> u8 {
    match mode {
        GameMode::Skirmish => {
            if roll < 80 {
                1
            } else {
                2
            }
        }
        _ => {
            if roll < 50 {
                1
            } else if roll < 75 {
                3
            } else {
                2
            }
        }
    }
}

/// The room left between two of the seat's buildings, so builders and workers can pass
/// (stand-in).
pub const SPACING: f32 = 12.0;

/// The first site on rings around `centre` that the view accepts and that keeps [`SPACING`] from
/// the seat's buildings (stand-in: the engine's site chooser was not read).
#[must_use]
pub fn find_site(
    view: &dyn ClanView,
    player: &str,
    centre: [f32; 2],
    footprint: (f32, f32),
    taken: &[OwnBuilding],
) -> Option<[f32; 2]> {
    for ring in 0u16..24 {
        let radius = 8.0 + f32::from(ring) * 4.0;
        for k in 0u16..16 {
            let angle = f32::from(k) * std::f32::consts::TAU / 16.0;
            let at = [
                centre[0] + radius * angle.cos(),
                centre[1] + radius * angle.sin(),
            ];
            if taken.iter().all(|b| distance(b.at, at) >= SPACING)
                && view.site_ok(player, at, footprint)
            {
                return Some(at);
            }
        }
    }
    None
}

/// Try the held building order: wait while it is not affordable, give up on a missing site, else
/// return it.
fn execute(
    book: &TechBook,
    state: &mut BrainState,
    facts: &Facts,
    view: &dyn ClanView,
    player: &str,
) -> Vec<Command> {
    let Some(plan) = state.plan else {
        return Vec::new();
    };
    let costs = reserved(book, state);
    let affordable = costs
        .iter()
        .all(|(kind, amount)| facts.stock(*kind) >= *amount);
    match plan {
        Plan::Building(id) => {
            let Some(def) = book.buildings.get(&id) else {
                state.plan = None;
                return Vec::new();
            };
            if !needs_met(&def.needs, &facts.finished_kinds, &facts.upgrades) {
                state.plan = None;
                return Vec::new();
            }
            if !affordable {
                return Vec::new();
            }
            let centre = near(facts, id);
            let Some(at) = find_site(view, player, centre, def.footprint, &facts.buildings) else {
                state.blocked.insert(id, facts.now + RETRY_TICKS);
                state.stats.no_site += 1;
                state.plan = None;
                return Vec::new();
            };
            let Some(worker) = economy::builder(state, facts, at) else {
                return Vec::new();
            };
            state.jobs.insert(
                worker.0,
                Job::Build {
                    kind: id,
                    site: None,
                    since: facts.now,
                    progress: 0,
                },
            );
            state.plan = None;
            state.stats.placed_orders += 1;
            vec![Command::PlaceBuilding {
                player: player.to_owned(),
                building: id,
                at,
                builder: Some(worker),
            }]
        }
        Plan::Upgrade {
            building,
            kind,
            upgrade,
        } => {
            let entry = book
                .buildings
                .get(&kind)
                .and_then(|d| d.upgrades.iter().find(|u| u.id == upgrade));
            let Some(entry) = entry.filter(|_| facts.finished().any(|b| b.id == building)) else {
                state.plan = None;
                return Vec::new();
            };
            if !affordable {
                return Vec::new();
            }
            let until = facts.now + u64::from(entry.time_ms / 100) + 100;
            state.upgrading.insert((building.0, upgrade), until);
            state.plan = None;
            state.stats.upgrade_orders += 1;
            vec![Command::Upgrade { building, upgrade }]
        }
    }
}

/// Where a new building is looked for: goods buildings beside their nearest deposit, the rest
/// around home.
fn near(facts: &Facts, building: u16) -> [f32; 2] {
    let kind = facts.race.and_then(|race| {
        race.goods
            .iter()
            .find(|(_, b)| *b == Some(building))
            .map(|(kind, _)| *kind)
    });
    kind.and_then(|kind| {
        facts
            .deposits
            .iter()
            .filter(|d| d.goods == kind && d.remaining > 0)
            .min_by(|a, b| distance(a.at, facts.home).total_cmp(&distance(b.at, facts.home)))
            .map(|d| d.at)
    })
    .unwrap_or(facts.home)
}

// The save format's encodings (`SF2-SAVE-AI`): the brain state a load needs, with the random
// stream that makes a reloaded clan decide exactly as the unbroken one would.
codec_enum!(GameMode {
    0 => Campaign {},
    1 => Coop {},
    2 => Skirmish {},
});
codec_enum!(Plan {
    1 => Building { 0: id },
    2 => Upgrade { building: building, kind: kind, upgrade: upgrade },
});
codec_struct!(BrainStats {
    trained_orders,
    placed_orders,
    upgrade_orders,
    no_site
});
codec_struct!(BrainState {
    rng,
    flags,
    plan,
    unit_order,
    jobs,
    blocked,
    abandoned,
    upgrading,
    strategy,
    candidates,
    research,
    stats,
    military
});
