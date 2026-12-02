// SPDX-License-Identifier: GPL-3.0-or-later
//! A seat's decision model (AI-02-04): one step reads the [`Observation`], updates the seat's
//! plans and returns the commands of the step in priority order (the APM budget cuts the tail).
//!
//! The concerns, in the order a step serves them:
//! 1. the avatar's safety and fight ([`hero`]);
//! 2. the army: defence, engagement with focus fire, retreat, attack, regroup and flank
//!    ([`military`]);
//! 3. the economy: monuments, workers, gathering, the build order, producers, units and the army
//!    level ([`economy`]);
//! 4. exploration ([`military::scout`]).

pub mod economy;
pub mod fishing;
pub mod gorges;
pub mod hero;
pub mod military;
pub mod save;

use std::collections::BTreeMap;

use crate::command::Command;
use crate::difficulty::{Difficulty, Params};
use crate::observe::Observation;
use crate::profile::AiProfile;
use sf_game::ai::FreeGameRaid;
use sf_game::buildings::engine_distance;
use sf_game::Cell;

/// The length of one tactical step: how far the army's march orders reach ahead of its middle
/// before it regroups, and how far the avatar's flee and exploring steps go before the seat
/// decides again (ours, AI-02). Not a limit of the sim's walk, which takes any distance
/// (PATH-01-12).
pub(crate) const STEP: u16 = 14;

/// The per-step random source: seeded at every step from the sim's one stream (so a match's
/// seed decides it and a replay repeats it), then a splitmix sequence for the step's draws.
#[derive(Clone, Debug)]
pub struct Dice {
    state: u64,
}

impl Dice {
    pub fn from_words(words: [u16; 4]) -> Dice {
        let state = words
            .iter()
            .fold(0u64, |acc, w| (acc << 16) | u64::from(*w));
        Dice { state }
    }

    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A draw in `0..n` (0 when `n` is 0).
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            return 0;
        }
        self.next() % n
    }

    /// True with `permille` / 1000.
    pub fn chance(&mut self, permille: u16) -> bool {
        self.below(1000) < u64::from(permille)
    }

    /// A draw in `lo..=hi`.
    pub fn range(&mut self, lo: u16, hi: u16) -> u16 {
        let (lo, hi) = (lo.min(hi), lo.max(hi));
        lo + u16::try_from(self.below(u64::from(hi - lo) + 1)).unwrap_or(0)
    }
}

/// The match-long choices a seat draws once (its "style"), so two matches on one map differ.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    /// The army size of the first attack.
    pub first_attack: u16,
    /// How eager the seat is to attack later (multiplies the attack margin).
    pub aggression: f32,
    /// A permutation key for the opening's equal-rank buildings.
    pub opening_key: u64,
    /// A weight per unit of the plan board (higher is preferred).
    pub unit_taste: u64,
    /// Flank from the left (true) or the right.
    pub flank_left: bool,
}

/// What the army is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArmyMode {
    /// Gathering at the rally point.
    Muster,
    /// Marching to a target.
    Attack { target: Cell },
    /// Falling back until the tick.
    Retreat { until: u64 },
    /// The retired whole-army defence march (AI-02-29). No step enters it: the engine has none,
    /// and the home crew and each figure's battle check defend. It stays for the save's mode 3
    /// (`brain::save`), which an old save still carries; the first step after a load musters.
    Defend,
}

/// The spell-ranking seam the SFSF twins' AI handlers sit on (`docs/spec/SFSF-COMPAT.md` 5,
/// `ai.single`/`ai.aoe`/`ai.avoid`): the host installs an implementation, and the brain asks it
/// for each spell it is about to order. A rank of 0 refuses the cast; the highest rank wins
/// among the candidates; `None` (no ranker, or no answer) keeps the brain's own order. The brain
/// runs outside `World::step`, so this ask does not ride the event bus' records.
pub trait SpellRank {
    /// The rank the mod gives the cast (`0` = refuse). `kind` is 0 single-target, 1 area.
    fn rank(&self, kind: u8, caster: u16, spell: u16, line: u16, target: u16) -> Option<u16> {
        let _ = (kind, caster, spell, line, target);
        None
    }
}

// The brain's derived Debug names the ranker; the trait object itself has nothing to show.
impl std::fmt::Debug for dyn SpellRank {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpellRank")
    }
}

/// The brain of one seat.
#[derive(Clone, Debug)]
pub struct Brain {
    pub difficulty: Difficulty,
    /// The difficulty's parameters with the seat race's profile's bounded shifts (AI-02-41).
    pub params: Params,
    /// The race's profile (AI-02-40): the sparse overrides the save freezes with the parameters.
    pub profile: AiProfile,
    pub style: Option<Style>,
    pub mode: ArmyMode,
    /// The army's rally point.
    pub rally: Option<Cell>,
    /// Attacks launched.
    pub waves: u32,
    /// When the pool first held a home crew and a scout group (the moment the engine's first
    /// scout group can leave, AI-01-10; the raid's clock starts here). None until then.
    pub first_pool: Option<u64>,
    /// When the last attack wave left (the engine's `AttackFrequency` gate, AI-01-10).
    pub last_wave: Option<u64>,
    /// The figures of the wave in force (`AttackGroupSize`, AI-01-10): the army's rest stays at
    /// the home point while these march.
    pub wave: Vec<u16>,
    /// The home guard that answers a raid on the base right now (ours, AI-02-38): the figures the
    /// difficulty's [`crate::difficulty::Defence`] preset keeps for the alarm. Empty when no
    /// raider stands inside the alarm and for a Light seat, which keeps no guard.
    pub guard: Vec<u16>,
    /// The body of the army as the last army step saw it, `(figure, cell)`: the walking soldiers
    /// the home guard and the mustering pick choose from. For reports only: not saved, nothing in
    /// the seat reads it.
    pub army_seen: Vec<(u16, Cell)>,
    /// The scout and where it goes.
    pub scout: Option<(u16, Cell)>,
    /// Candidate enemy bases: the map's seats (shown to every player in the lobby) not yet
    /// found empty, and enemy places seen.
    pub targets: Vec<Cell>,
    /// The orders sent per figure with their tick, so a step does not repeat itself.
    pub last: BTreeMap<u16, (Command, u64)>,
    /// When a site was placed (building index -> tick), for re-sending builders.
    pub placed: BTreeMap<u16, u64>,
    /// A plan that failed to find a site, with the tick to try again.
    pub blocked: BTreeMap<u8, u64>,
    /// Since when a plan has found no site, try after try (cleared when it is placed, r68): one
    /// that finds none for long no longer holds the next tier shut.
    pub siteless_since: BTreeMap<u8, u64>,
    /// The host's spell ranker, when a mod registered `ai` handlers (SFSF-COMPAT B stage 3).
    pub ranker: Option<std::rc::Rc<dyn SpellRank>>,
    /// Since when each own worker has stood idle (the huts whose workers all stand idle for
    /// long are dead, see `economy::spent_hut`).
    pub idle_since: BTreeMap<u16, u64>,
    /// Huts that stood idle for long (their deposits are chosen or out of reach): no more worth
    /// than a spent hut.
    pub dead_huts: std::collections::BTreeSet<u16>,
    /// What the seat noted, for the reports.
    pub notes: Vec<(u64, String)>,
    /// The focus target of the army.
    pub focus: Option<u16>,
    /// The flanking group's waypoint, while it walks round.
    pub flank: Option<(Vec<u16>, Cell)>,
    /// The economy needs a deposit it has not seen near home: the avatar looks round.
    pub explore: bool,
    /// Each site's last progress and the tick it changed, to find stalled sites.
    pub site_progress: BTreeMap<u16, (u16, u64)>,
    /// Where the avatar stood and since when (a walk that stands still is stuck), and the
    /// explorer's turn away from a stuck direction.
    pub avatar_still: (Cell, u64),
    pub explore_turn: u64,
    /// A remote deposit the avatar goes to look at (its ground unseen, no site found).
    pub visit: Option<Cell>,
    /// The strength that threw the army's last wave back (what the next one must outweigh).
    pub beaten_by: u32,
    /// Where the marching army's centre stood and since when (a march that stands still
    /// has no way on).
    pub march_still: (Cell, u64),
    /// When the seat's avatar was first seen dead.
    pub dead_since: Option<u64>,
    /// The enemy place the army holds for the avatar's claim, since when.
    pub hold: Option<(Cell, u64)>,
    /// A monster camp on a deposit the economy needs: the army clears it.
    pub clear_camp: Option<Cell>,
    /// Explorer steps that got stuck, not tried again.
    pub explore_avoid: Vec<Cell>,
    /// Places the army reached and found nobody at, with the tick.
    pub cleared: Vec<(Cell, u64)>,
    /// Where the idle army sweeps for the enemy's last figures when no target is known.
    pub sweep: Option<Cell>,
    /// Whether the sweep goal is a place of the enemy visited again (ours).
    pub sweep_revisit: bool,
    /// How many sweep goals were chosen (every other one is a revisit).
    pub sweep_turn: u32,
    /// When the sweep last stood at each enemy place (16-cell squares).
    pub revisited: BTreeMap<(u16, u16), u64>,
    /// Where another player's figure or building was seen last, and when (the fair sweep
    /// searches outwards from it, AI-02-11 round 10).
    pub last_enemy: Option<(Cell, u64)>,
    /// The narrow passes round home (r67), found once from the home monument.
    pub gorges: Option<(Cell, Vec<gorges::Gorge>)>,
    /// When the stages before the second and the third tier first stood (r67).
    pub tier_ready: [Option<u64>; 2],
    /// When the seat last wrote its summary note (r67).
    pub summary_at: Option<u64>,
}

impl Brain {
    pub fn new(difficulty: Difficulty, enemy_seats: Vec<Cell>) -> Brain {
        Brain::with_profile(difficulty, AiProfile::default(), enemy_seats)
    }

    /// A brain whose race carries a profile (AI-02-40): the parameters are the difficulty's with
    /// the profile's bounded shifts, and the profile itself is kept for the build order, the army
    /// weights and the save.
    pub fn with_profile(
        difficulty: Difficulty,
        profile: AiProfile,
        enemy_seats: Vec<Cell>,
    ) -> Brain {
        Brain::with_raid(difficulty, profile, FreeGameRaid::default(), enemy_seats)
    }

    /// [`Brain::with_profile`] with the free game's raid constants (AI-04): the seat reads them
    /// from `script/AiFreeGame.lua`'s `Agressive` table, as the multiplayer goal's
    /// `InitByScript` does (0x00775D70), and the profile's bounded shifts apply on top.
    pub fn with_raid(
        difficulty: Difficulty,
        profile: AiProfile,
        raid: FreeGameRaid,
        enemy_seats: Vec<Cell>,
    ) -> Brain {
        Brain {
            difficulty,
            params: profile.resolve_with_raid(difficulty, raid),
            profile,
            ranker: None,
            style: None,
            mode: ArmyMode::Muster,
            rally: None,
            waves: 0,
            first_pool: None,
            last_wave: None,
            wave: Vec::new(),
            guard: Vec::new(),
            army_seen: Vec::new(),
            scout: None,
            targets: enemy_seats,
            last: BTreeMap::new(),
            placed: BTreeMap::new(),
            blocked: BTreeMap::new(),
            siteless_since: BTreeMap::new(),
            idle_since: BTreeMap::new(),
            dead_huts: std::collections::BTreeSet::new(),
            notes: Vec::new(),
            focus: None,
            flank: None,
            explore: false,
            site_progress: BTreeMap::new(),
            cleared: Vec::new(),
            avatar_still: (Cell::default(), 0),
            explore_turn: 0,
            explore_avoid: Vec::new(),
            clear_camp: None,
            hold: None,
            dead_since: None,
            march_still: (Cell::default(), 0),
            beaten_by: 0,
            visit: None,
            sweep: None,
            sweep_revisit: false,
            sweep_turn: 0,
            revisited: BTreeMap::new(),
            last_enemy: None,
            gorges: None,
            tier_ready: [None; 2],
            summary_at: None,
        }
    }

    pub(crate) fn note(&mut self, tick: u64, text: String) {
        if self.notes.len() < 4000 {
            self.notes.push((tick, text));
        }
    }

    /// Whether `cmd` repeats the figure's last order within `ticks` (a player does not click
    /// the same thing twice; the AI saves its APM).
    pub(crate) fn repeats(&self, figure: u16, cmd: &Command, now: u64, ticks: u64) -> bool {
        self.last
            .get(&figure)
            .is_some_and(|(c, t)| c == cmd && now.saturating_sub(*t) < ticks)
    }

    /// One decision step.
    pub fn decide(&mut self, obs: &Observation, dice: &mut Dice) -> Vec<Command> {
        if self.style.is_none() {
            let (lo, hi) = self.params.first_attack;
            self.style = Some(Style {
                first_attack: dice.range(lo, hi),
                aggression: 0.85 + dice.below(30) as f32 / 100.0,
                opening_key: dice.below(u64::MAX),
                unit_taste: dice.below(u64::MAX),
                flank_left: dice.chance(500),
            });
        }
        // Inattention: an easier seat forgets one concern now and then.
        let forget = if dice.chance(self.params.inattention) {
            dice.below(3)
        } else {
            99
        };
        let mut out = Vec::new();
        if forget != 0 {
            hero::step(self, obs, dice, &mut out);
        }
        if forget != 1 {
            military::step(self, obs, dice, &mut out);
        }
        if forget != 2 {
            economy::step(self, obs, dice, &mut out);
        }
        military::scout(self, obs, dice, &mut out);
        // Drop the repeats, keep the order.
        let now = obs.tick;
        let mut kept = Vec::with_capacity(out.len());
        for mut cmd in out {
            // A walk goes to a cell a figure can stand on.
            if let Command::Walk { to, .. } | Command::GroupWalk { to, .. } = &mut cmd {
                *to = obs.walkable_near(*to);
            }
            let figure = match &cmd {
                Command::Walk { figure, .. }
                | Command::Attack { figure, .. }
                | Command::AttackBuilding { figure, .. }
                | Command::Cast { figure, .. }
                | Command::CastAt { figure, .. } => Some(*figure),
                _ => None,
            };
            if let Some(f) = figure {
                // The same order again restarts the figure's walk or approach: it goes again
                // only to a figure that stopped (and not twice in six seconds).
                let busy = obs.own.iter().any(|u| u.index == f && !u.idle);
                if self.repeats(f, &cmd, now, 60) || (busy && self.repeats(f, &cmd, now, 600)) {
                    continue;
                }
            }
            kept.push(cmd);
        }
        kept
    }

    /// Remember the orders that went out.
    pub fn sent(&mut self, cmd: &Command, now: u64) {
        let figures: Vec<u16> = match cmd {
            Command::Walk { figure, .. }
            | Command::Attack { figure, .. }
            | Command::AttackBuilding { figure, .. }
            | Command::Cast { figure, .. }
            | Command::CastAt { figure, .. } => vec![*figure],
            Command::GroupWalk { figures, .. } => figures.clone(),
            Command::Employ { worker, .. } => vec![*worker],
            Command::Build { workers, .. } => workers.clone(),
            _ => Vec::new(),
        };
        for f in figures {
            self.last.insert(f, (cmd.clone(), now));
        }
    }
}

/// The cell `d` cells from `from` towards `to` (clamped to the map).
pub(crate) fn toward(from: Cell, to: Cell, d: u16, size: u16) -> Cell {
    let dx = f32::from(to.x) - f32::from(from.x);
    let dy = f32::from(to.y) - f32::from(from.y);
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    let step = f32::from(d).min(len);
    clamp_cell(
        f32::from(from.x) + dx / len * step,
        f32::from(from.y) + dy / len * step,
        size,
    )
}

pub(crate) fn clamp_cell(x: f32, y: f32, size: u16) -> Cell {
    let hi = f32::from(size.saturating_sub(2).max(1));
    Cell::new(x.clamp(1.0, hi) as u16, y.clamp(1.0, hi) as u16)
}

/// The middle of a set of cells.
pub(crate) fn centroid(cells: impl Iterator<Item = Cell>) -> Option<Cell> {
    let (mut sx, mut sy, mut n) = (0u64, 0u64, 0u64);
    for c in cells {
        sx += u64::from(c.x);
        sy += u64::from(c.y);
        n += 1;
    }
    (n > 0).then(|| {
        Cell::new(
            u16::try_from(sx / n).unwrap_or(0),
            u16::try_from(sy / n).unwrap_or(0),
        )
    })
}

pub(crate) fn dist(a: Cell, b: Cell) -> u16 {
    engine_distance(a, b)
}

/// Whether `cell` is on the seat's own side of the map: nearer its home than every enemy seat the
/// lobby showed (the pass, tower, muster and building-site rule, AI-02-27/AI-02-30). `home` is
/// the seat's own home (its start point), never the monument it builds at - a monument can stand
/// nearer the enemy, and measuring from it walked sites and the rally past the halfway line
/// (pt-free5 F5-3). A seat that knows no enemy seat (the campaign's clans) keeps every cell.
pub(crate) fn on_own_side(cell: Cell, home: Cell, enemy_seats: &[Cell]) -> bool {
    let ours = dist(cell, home);
    enemy_seats.iter().all(|e| ours < dist(cell, *e))
}
