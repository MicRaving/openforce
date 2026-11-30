// SPDX-License-Identifier: GPL-3.0-or-later
//! The free game's computer player (AI-02, `docs/spec/AI-02.md`; lane ai-r38, H14).
//!
//! A [`Skirmish`] plays seats of a world as computer players that **do not cheat**:
//! - a seat sees only its own view ([`observe`]: its stock and figures, and of the rest what its
//!   fog of war shows or showed), built in one place per seat per decision step;
//! - it acts only through the player's commands ([`command`]), applied at the tick boundary
//!   (call [`Skirmish::before_tick`] before every `World::step`);
//! - its difficulty ([`Difficulty`]) sets its reaction time, APM, micro and decision quality,
//!   never a resource or a rule;
//! - its choices vary between matches through the match seed, which seeds the sim's one random
//!   stream; every draw goes through that stream, so a replay of a match repeats it.
//!
//! The campaign's AI (the strategy AI of AI-01; its interim free-game economy is retired) is
//! not used or changed here.

pub mod brain;
pub mod building_roles;
pub mod command;
pub mod difficulty;
pub mod observe;
pub mod profile;
pub mod referee;

use std::collections::VecDeque;

use sf_game::rng::GameRng;
use sf_game::{Cell, World};

pub use brain::{ArmyMode, Brain};
pub use building_roles::{BuildingRole, BuildingRoles};
pub use command::Command;
pub use difficulty::{Defence, Difficulty, Params};
pub use observe::{Knowledge, Memory, Observation, SeatSight};
pub use profile::{AiProfile, AiProfileSet, ArmyWeight};

/// How a seat is set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatSetup {
    pub owner: u16,
    /// The seat's engine race (1 human .. 6 dark elf).
    pub race: u8,
    /// The seat's start cell.
    pub home: Cell,
    pub difficulty: Difficulty,
    /// Whether the seat drives its own avatar. `true` for a free-game seat, whose hero brain
    /// walks, fights, claims and summons. `false` for a seat whose avatar another player (the
    /// campaign walker's planner) orders: the seat still runs its economy, army and hero
    /// summons, but every command that would move or order the avatar is dropped (AI-02-07).
    pub control_avatar: bool,
}

/// What a seat did, for the reports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SeatStats {
    pub steps: u64,
    pub commands: u64,
    pub refused: u64,
    /// Commands dropped by the APM budget.
    pub over_budget: u64,
    pub by_kind: std::collections::BTreeMap<&'static str, u64>,
}

/// One computer seat.
pub struct Seat {
    pub setup: SeatSetup,
    pub sight: SeatSight,
    pub memory: Memory,
    pub brain: Brain,
    pub stats: SeatStats,
    next_step: u64,
    /// The ticks of the commands sent in the last minute.
    sent: VecDeque<u64>,
}

/// Computer players on one world.
pub struct Skirmish {
    pub seed: u64,
    pub seats: Vec<Seat>,
    /// How every seat knows the enemy (owner decision 11-09 night, `Game.AiKnowledge`): fair by
    /// default. `Skirmish::set_knowledge` changes it for a running match (a free game's options
    /// row reads it at the start of a map).
    pub knowledge: Knowledge,
}

/// The race a seat at `home` plays when its label names none: the race of the nearest race
/// monument it can walk to (the free game's player builds the race whose monument he claims).
pub fn home_race(world: &World, home: Cell) -> Option<u8> {
    let near = |c: Cell| {
        sf_game::spells::spiral()
            .iter()
            .take(81)
            .filter_map(|(dx, dy)| {
                let x = u16::try_from(i32::from(c.x) + i32::from(*dx)).ok()?;
                let y = u16::try_from(i32::from(c.y) + i32::from(*dy)).ok()?;
                Some(Cell::new(x, y))
            })
            .find(|c| world.grid.passable(*c))
            .map_or(0, |c| world.grid.sector(c))
    };
    let sector = near(home);
    world
        .rts
        .monuments
        .values()
        .filter(|m| near(m.cell) == sector)
        .filter_map(|m| {
            world
                .monument_slot_race(m)
                .map(|r| (sf_game::buildings::engine_distance(m.cell, home), r))
        })
        .min()
        .map(|(_, r)| r)
}

/// The sim stream a match seed starts (ours: the engine's stream has a fixed start, CORE-01-11;
/// a match seed moves it so two matches differ while each one replays exactly).
pub fn match_stream(seed: u64) -> GameRng {
    let mut rng = GameRng::new_game();
    // Mix the seed into the three words, then run the stream a seed-dependent few draws.
    let w = |s: u32| (seed >> s) as u16;
    let (a, b, c) = rng.words();
    rng = GameRng::from_words(a ^ w(0), b ^ w(16), c ^ w(32) ^ w(48));
    for _ in 0..(seed % 97) {
        rng.draw(u16::MAX);
    }
    rng
}

impl Skirmish {
    pub fn new(seed: u64) -> Skirmish {
        Skirmish {
            seed,
            seats: Vec::new(),
            knowledge: Knowledge::Fair,
        }
    }

    /// The match with the owner's knowledge setting (`Game.AiKnowledge`): `fair` (the seat's own
    /// fog, the default) or `faithful` (the engine's global presence, AI-01-17b).
    pub fn with_knowledge(seed: u64, knowledge: Knowledge) -> Skirmish {
        Skirmish {
            seed,
            seats: Vec::new(),
            knowledge,
        }
    }

    /// Set the knowledge mode of a match already built (a free game's options row takes effect on
    /// the next map, so this runs at the map's start, before its first tick).
    pub fn set_knowledge(&mut self, knowledge: Knowledge) {
        self.knowledge = knowledge;
    }

    /// Add a seat; `enemy_seats` are the map's other start cells (the lobby shows them). The seat
    /// plays the Automatic profile (AI-02-40): its difficulty and its race's data alone.
    pub fn add_seat(&mut self, world: &World, setup: SeatSetup, enemy_seats: Vec<Cell>) {
        self.add_seat_with_profile(world, setup, AiProfile::default(), enemy_seats);
    }

    /// Add a seat whose race carries a profile (AI-02-40; the loader hands it the section's entry
    /// for the seat's engine race, D1). An Automatic profile is exactly [`Skirmish::add_seat`].
    pub fn add_seat_with_profile(
        &mut self,
        world: &World,
        setup: SeatSetup,
        profile: AiProfile,
        enemy_seats: Vec<Cell>,
    ) {
        let difficulty = setup.difficulty;
        // The seats already playing learn the new seat's place as an enemy base to look at.
        for s in &mut self.seats {
            if !s.brain.targets.contains(&setup.home) {
                s.brain.targets.push(setup.home);
            }
        }
        self.seats.push(Seat {
            sight: SeatSight::new(world.grid.size()),
            memory: Memory::default(),
            // The free game's raid constants are the script's (`script/AiFreeGame.lua`, as the
            // engine's goal 7 reads them, AI-04), so a mod's copy reaches this seat.
            brain: Brain::with_raid(
                difficulty,
                profile,
                world.ai.script.free_raid(),
                enemy_seats,
            ),
            stats: SeatStats::default(),
            next_step: world.tick + 1 + u64::from(setup.owner % 3),
            sent: VecDeque::new(),
            setup,
        });
        self.seats.sort_by_key(|s| s.setup.owner);
    }

    /// Start the match: the seed sets the sim's stream, and the world keeps a fog grid for
    /// every seat (FOG-01), which is all a seat sees.
    pub fn start(&self, world: &mut World) {
        world.rng = match_stream(self.seed);
        self.watch(world);
    }

    /// The world keeps a fog grid for every seat (a game already running keeps its stream).
    pub fn watch(&self, world: &mut World) {
        let owners: Vec<u16> = self.seats.iter().map(|s| s.setup.owner).collect();
        let side = world.grid.size();
        world.visibility.enable(&owners, side);
    }

    /// The tick boundary: every seat whose step is due looks, decides and sends its commands,
    /// in ascending owner order.
    pub fn before_tick(&mut self, world: &mut World) {
        let now = world.tick;
        for seat in &mut self.seats {
            if seat.next_step > now {
                continue;
            }
            let owner = seat.setup.owner;
            // The step's dice from the sim's stream.
            let words = [
                world.rng.draw(u16::MAX),
                world.rng.draw(u16::MAX),
                world.rng.draw(u16::MAX),
                world.rng.draw(u16::MAX),
            ];
            let mut dice = brain::Dice::from_words(words);
            let commands = {
                let obs = Observation::build(
                    world,
                    owner,
                    seat.setup.race,
                    seat.setup.home,
                    &mut seat.sight,
                    &mut seat.memory,
                    self.knowledge,
                );
                seat.brain.decide(&obs, &mut dice)
            };
            // A seat whose avatar another player drives keeps its economy, army and hero
            // summons but sends nothing that would order the avatar (AI-02-07): the planner
            // owns the avatar's walks, fights and claims.
            let commands = if seat.setup.control_avatar {
                commands
            } else {
                let avatar = world.avatar_of(owner);
                commands
                    .into_iter()
                    .filter_map(|cmd| cmd.without_avatar(avatar))
                    .collect()
            };
            seat.stats.steps += 1;
            let p = seat.brain.params;
            while seat
                .sent
                .front()
                .is_some_and(|t| now.saturating_sub(*t) >= 600)
            {
                seat.sent.pop_front();
            }
            for cmd in commands {
                if seat.sent.len() >= p.apm as usize {
                    seat.stats.over_budget += 1;
                    continue;
                }
                seat.sent.push_back(now);
                seat.stats.commands += 1;
                *seat.stats.by_kind.entry(cmd.name()).or_default() += 1;
                if command::apply(world, owner, &cmd) {
                    seat.brain.sent(&cmd, now);
                } else {
                    seat.stats.refused += 1;
                    // A refused attack is remembered like a sent one: it has cost the seat's
                    // budget, and the repeat throttle keeps the brain from sending it every step.
                    if matches!(cmd, Command::Attack { .. }) {
                        seat.brain.sent(&cmd, now);
                    }
                    if matches!(
                        cmd,
                        Command::QueueUnit { .. }
                            | Command::Place { .. }
                            | Command::SummonHero { .. }
                    ) && seat.stats.refused < 200
                    {
                        seat.brain
                            .note(now, format!("refused {cmd:?}: {}", command::last_error()));
                    }
                }
            }
            seat.next_step = now + p.period + dice.below(p.jitter + 1);
        }
    }

    pub fn seat(&self, owner: u16) -> Option<&Seat> {
        self.seats.iter().find(|s| s.setup.owner == owner)
    }
}
