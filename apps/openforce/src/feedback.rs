// SPDX-License-Identifier: GPL-3.0-or-later
//! What a fight and a selection look and sound like to the player (M-A L4 feedback):
//! the damage numbers that rise from a struck figure, which figures show a health bar, the
//! cues a swing, a hit and a death hand to the sound system, and the places a group order sends
//! the selected figures to. Everything here reads the world and the events its steps recorded;
//! nothing in it changes the sim (`docs/spec/UI-01.md` UI-01-40, `docs/spec/SOUND-01.md`).

use sf_game::handlers::GameEvent;
use sf_game::{Cell, World};
use std::collections::BTreeMap;

/// How long a damage number lives (ticks, 10 per second; draft).
pub const FLOATER_TICKS: u64 = 14;
/// How long a figure keeps its health bar after it last took part in a fight (ticks; draft).
pub const FIGHT_BAR_TICKS: u64 = 80;
/// The most selected figures (INPUT-01-12: 100).
pub const MAX_SELECTION: usize = 100;

/// The colour of a damage number (draft, muted): soft red for a hurt figure of the player, a soft
/// amber for one of anybody else's, soft green for a heal (`+n`), light grey for a miss or a resist.
pub fn floater_colour(text: &str, own_target: bool) -> [u8; 3] {
    if text.starts_with('+') {
        [120, 205, 130]
    } else if text == "miss" || text == "resisted" {
        [200, 200, 206]
    } else if own_target {
        [222, 104, 96]
    } else {
        [222, 178, 110]
    }
}

/// Whether a struck figure shows its damage numbers, by `Graphic.ShowHitInfo` (the options page's
/// rows: 0 None, 1 Avatar, 2 Avatar and heroes, 3 All; the default is All). `avatar` and `hero`
/// say what the struck figure is. Draft: the engine's own reader is not decoded yet
/// (`docs/spec/UI-01.md`, Settings).
pub fn hit_info_shows(level: i32, avatar: bool, hero: bool) -> bool {
    match level {
        0 => false,
        1 => avatar,
        2 => avatar || hero,
        _ => true,
    }
}

/// A number rising from a figure.
#[derive(Clone, Debug)]
pub struct Floater {
    pub slot: u16,
    pub born: u64,
    pub text: String,
    /// The target belonged to the player.
    pub own_target: bool,
}

/// The colour of a delivery's number, (0.5, 1, 0.5) (0x007D9420).
pub const DELIVERY_COLOUR: [u8; 3] = [128, 255, 128];
/// How far a delivery's number rises in its second of life, world units (0x007D9420: 0.5 a second).
pub const DELIVERY_RISE: f32 = 0.5;
/// Where a delivery's number starts over the worker's feet, world units (0x007D9420).
const DELIVERY_LIFT: f32 = 2.0;
/// The farthest a delivery's number is drawn from the camera, world units (0x007DB170).
const DELIVERY_RANGE: f32 = 90.0;
/// Two deliveries nearer than this across the ground would print over each other all their life
/// (a number rises only [`DELIVERY_RISE`]): the newer one takes the place (ours).
const DELIVERY_SPACING: f32 = 1.0;

/// A load credited to its owner, rising over the worker that brought it (UI-01-360).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Delivery {
    pub at: [f32; 3],
    pub amount: u32,
    born: f64,
    /// The ticks it lives: one second of the player's time, whatever the game speed.
    life: f64,
}

impl Delivery {
    /// `0.0` (just born) to `1.0` (gone) at the drawn time `now`, in ticks.
    pub fn age(&self, now: f64) -> f32 {
        ((now - self.born) / self.life).clamp(0.0, 1.0) as f32
    }
}

/// The deliveries whose numbers are in the air.
#[derive(Clone, Debug, Default)]
pub struct Deliveries(Vec<Delivery>);

impl Deliveries {
    /// A worker standing at `feet` delivered `amount` at tick `born`, while the game runs at
    /// `pace` times its normal speed.
    pub fn add(&mut self, feet: [f32; 3], amount: u32, born: f64, pace: f64) {
        self.0
            .retain(|d| (d.at[0] - feet[0]).hypot(d.at[1] - feet[1]) >= DELIVERY_SPACING);
        self.0.push(Delivery {
            at: [feet[0], feet[1], feet[2] + DELIVERY_LIFT],
            amount,
            born,
            life: f64::from(sf_game::TICKS_PER_SECOND) * pace.max(0.1),
        });
    }

    /// Drop the numbers whose second is over.
    pub fn expire(&mut self, now: f64) {
        self.0.retain(|d| now - d.born < d.life);
    }

    /// The numbers near enough to `eye` to be drawn.
    pub fn shown(&self, now: f64, eye: [f32; 3]) -> impl Iterator<Item = &Delivery> {
        self.0.iter().filter(move |d| {
            let away: f32 = d.at.iter().zip(eye).map(|(a, e)| (a - e) * (a - e)).sum();
            now - d.born < d.life && away <= DELIVERY_RANGE * DELIVERY_RANGE
        })
    }
}

/// One sound a fight asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CueKind {
    /// A weapon landed: the weapon-type hit cue, at the target.
    Hit,
    /// A weapon missed: the weapon-type miss cue, at the attacker.
    Miss,
    /// The war cry of a swing, at the attacker (the strike/punch movie's own `sound` row).
    Attack,
    /// A shot left the bow (job 71's end, the release movie `kGdJobHitTargetRange2`): the cue
    /// that movie's library attaches, which only the hero libraries name (`battle_fire_arrow`);
    /// a library with no row shoots in silence. No war cry rides a shot.
    Shot,
    /// The cry of the struck figure.
    Scream,
    /// The death cry.
    Die,
    /// A spell's cast cue, at the caster.
    Cast,
    /// A spell's impact cue, at the target.
    SpellHit,
    /// A healing spell's impact cue, at the healed figure.
    Heal,
}

/// A sound for the shell to play: what, where (game space x, y and height) and which figure's
/// model names the voice.
#[derive(Clone, Debug, PartialEq)]
pub struct BattleCue {
    pub kind: CueKind,
    pub at: [f32; 3],
    /// The database weapon type of the swing (chunk 2063), for hits and misses.
    pub weapon: u16,
    /// The unit whose voice it is (the shell resolves its model).
    pub slot: u16,
    /// The spell's line handle (chunk 2054 `MeshName`), for cast and impact cues.
    pub line: String,
}

/// The fight state the frame draws from.
#[derive(Clone, Debug, Default)]
pub struct FightFx {
    pub floaters: Vec<Floater>,
    /// The loads delivered in the last second (UI-01-360).
    pub deliveries: Deliveries,
    /// The tick each figure last swung, was swung at or was hurt.
    pub last_fight: BTreeMap<u16, u64>,
    /// Cues recorded since the shell last took them.
    pub cues: Vec<BattleCue>,
    /// Ticks seen, so a number's age is a count of the steps that really ran.
    pub tick: u64,
    /// Figures already in the hit-reaction job (their scream has played).
    pub staggered: std::collections::BTreeSet<u16>,
}

impl FightFx {
    /// Take in the events of one tick. `place` gives a figure's position for a cue;
    /// `at_building` gives a building anchor's position (its record cell).
    pub fn ingest(
        &mut self,
        world: &World,
        hero_owner: u16,
        events: &[GameEvent],
        place: &dyn Fn(u16) -> [f32; 3],
        at_building: &dyn Fn(u16) -> [f32; 3],
    ) {
        self.tick = world.tick;
        let own = |slot: u16| world.figure(slot).is_some_and(|f| f.owner == hero_owner);
        let line_of = |spell: u16| -> String {
            world
                .handlers
                .spells
                .row(spell)
                .and_then(|r| world.handlers.spells.line(r.line))
                .map_or_else(String::new, |l| l.ui_handle.clone())
        };
        for event in events {
            match event {
                GameEvent::Swing {
                    attacker,
                    target,
                    hit,
                    damage,
                    ..
                } => {
                    self.last_fight.insert(*attacker, world.tick);
                    self.last_fight.insert(*target, world.tick);
                    let weapon = world.figure(*attacker).map_or(0, |f| f.melee.kind);
                    self.cues.push(BattleCue {
                        kind: CueKind::Attack,
                        at: place(*attacker),
                        weapon,
                        slot: *attacker,
                        line: String::new(),
                    });
                    if *hit && *damage > 0 {
                        self.cues.push(BattleCue {
                            kind: CueKind::Hit,
                            at: place(*target),
                            weapon,
                            slot: *attacker,
                            line: String::new(),
                        });
                        // No scream here: the cry rides the hit-reaction movie (below).
                        self.floaters.push(Floater {
                            slot: *target,
                            born: world.tick,
                            text: damage.to_string(),
                            own_target: own(*target),
                        });
                    } else {
                        self.cues.push(BattleCue {
                            kind: CueKind::Miss,
                            at: place(*attacker),
                            weapon,
                            slot: *attacker,
                            line: String::new(),
                        });
                        self.floaters.push(Floater {
                            slot: *target,
                            born: world.tick,
                            text: "miss".to_string(),
                            own_target: own(*target),
                        });
                    }
                }
                // A shot leaves the bow: the draw is the attack cue, a miss shows at once, a
                // hit shows its number when the arrow lands (the delivery's SpellDamage).
                GameEvent::Shot {
                    shooter,
                    target,
                    hit,
                    damage,
                    ..
                } => {
                    self.last_fight.insert(*shooter, world.tick);
                    self.last_fight.insert(*target, world.tick);
                    let weapon = world.figure(*shooter).map_or(0, |f| f.ranged.kind);
                    // The release movie's own cue (`kGdJobHitTargetRange2`'s `sound` row,
                    // object_figure_init.lua): the hero libraries name `battle_fire_arrow`, the
                    // other libraries name nothing - a ranged attack's movie carries no `attack`
                    // cue, so a shot plays no war cry (SOUND-01-SCREAM's open row).
                    self.cues.push(BattleCue {
                        kind: CueKind::Shot,
                        at: place(*shooter),
                        weapon,
                        slot: *shooter,
                        line: String::new(),
                    });
                    if !*hit || *damage == 0 {
                        self.cues.push(BattleCue {
                            kind: CueKind::Miss,
                            at: place(*shooter),
                            weapon,
                            slot: *shooter,
                            line: String::new(),
                        });
                        self.floaters.push(Floater {
                            slot: *target,
                            born: world.tick,
                            text: "miss".to_string(),
                            own_target: own(*target),
                        });
                    }
                }
                GameEvent::SpellResolved {
                    caster,
                    target,
                    spell,
                    damage,
                    resisted,
                } => {
                    self.last_fight.insert(*target, world.tick);
                    self.last_fight.insert(*caster, world.tick);
                    self.cues.push(BattleCue {
                        kind: CueKind::SpellHit,
                        at: place(*target),
                        weapon: 0,
                        slot: *caster,
                        line: line_of(*spell),
                    });
                    if *damage > 0 && !*resisted {
                        self.floaters.push(Floater {
                            slot: *target,
                            born: world.tick,
                            text: damage.to_string(),
                            own_target: own(*target),
                        });
                    } else if *resisted {
                        self.floaters.push(Floater {
                            slot: *target,
                            born: world.tick,
                            text: "resisted".to_string(),
                            own_target: own(*target),
                        });
                    }
                }
                // A spell leaving the caster shows both health bars, as a swing does; the cast
                // job begins when the spell enters the table.
                GameEvent::SpellAdded {
                    caster,
                    target,
                    spell,
                    ..
                } => {
                    for slot in [*caster, *target] {
                        if slot != 0 {
                            self.last_fight.insert(slot, world.tick);
                        }
                    }
                    self.cues.push(BattleCue {
                        kind: CueKind::Cast,
                        at: place(*caster),
                        weapon: 0,
                        slot: *caster,
                        line: line_of(*spell),
                    });
                }
                GameEvent::SpellDamage {
                    caster,
                    target,
                    damage,
                } => {
                    self.last_fight.insert(*target, world.tick);
                    self.cues.push(BattleCue {
                        kind: CueKind::SpellHit,
                        at: place(*target),
                        weapon: 0,
                        slot: *caster,
                        line: String::new(),
                    });
                    self.floaters.push(Floater {
                        slot: *target,
                        born: world.tick,
                        text: damage.to_string(),
                        own_target: own(*target),
                    });
                }
                GameEvent::Healed {
                    caster,
                    target,
                    amount,
                } => {
                    self.last_fight.insert(*target, world.tick);
                    self.cues.push(BattleCue {
                        kind: CueKind::Heal,
                        at: place(*target),
                        weapon: 0,
                        slot: *caster,
                        line: String::new(),
                    });
                    if *amount > 0 {
                        self.floaters.push(Floater {
                            slot: *target,
                            born: world.tick,
                            text: format!("+{amount}"),
                            own_target: own(*target),
                        });
                    }
                }
                GameEvent::Died { figure, .. } => {
                    self.last_fight.insert(*figure, world.tick);
                    self.cues.push(BattleCue {
                        kind: CueKind::Die,
                        at: place(*figure),
                        weapon: 0,
                        slot: *figure,
                        line: String::new(),
                    });
                }
                // A blow on a building (COMBAT-01-14): the attacker is fighting (the bar), and the
                // blow's hit cue plays at the building - the script's `BattleData.hits` has no
                // building row of its own, so the weapon-type hit sound is what the original
                // plays there too (DrwSound.lua:863-905, SOUND-01).
                GameEvent::BuildingHit {
                    attacker, building, ..
                } => {
                    self.last_fight.insert(*attacker, world.tick);
                    let weapon = world.figure(*attacker).map_or(0, |f| f.melee.kind);
                    self.cues.push(BattleCue {
                        kind: CueKind::Hit,
                        at: at_building(*building),
                        weapon,
                        slot: *attacker,
                        line: String::new(),
                    });
                }
                _ => {}
            }
        }
        // The scream is the sound of the hit-reaction movie (`kGdJobCriticalHit` carries
        // `battle_*_scream`, object_figure_init.lua), so it plays when a figure ENTERS job 111,
        // i.e. when a damaging blow staggered it (the engine's stagger roll, 0x00717E70), not at
        // every hit. A figure fights only while it is in `last_fight`, so only those can enter.
        let fighting: Vec<u16> = self.last_fight.keys().copied().collect();
        for slot in fighting {
            let in_stagger = world
                .figure(slot)
                .is_some_and(|f| f.job.id == sf_game::JobId::CRITICAL_HIT);
            if !in_stagger {
                self.staggered.remove(&slot);
            } else if self.staggered.insert(slot) {
                self.cues.push(BattleCue {
                    kind: CueKind::Scream,
                    at: place(slot),
                    weapon: 0,
                    slot,
                    line: String::new(),
                });
            }
        }
        let tick = self.tick;
        self.floaters
            .retain(|f| tick.saturating_sub(f.born) <= FLOATER_TICKS);
        self.last_fight
            .retain(|_, t| tick.saturating_sub(*t) <= FIGHT_BAR_TICKS);
        let fight = &self.last_fight;
        self.staggered.retain(|slot| fight.contains_key(slot));
        // A cue nobody takes (no sound system) must not pile up.
        if self.cues.len() > 64 {
            let excess = self.cues.len() - 64;
            self.cues.drain(..excess);
        }
    }

    /// The cues recorded since the last call.
    pub fn take_cues(&mut self) -> Vec<BattleCue> {
        std::mem::take(&mut self.cues)
    }
}

/// `n` distinct passable cells around `centre`, nearest first, with a one-cell gap (ours: the walk
/// up to a chest or a corpse; a group's walk order uses the engine's spiral, `sf_game::formation`).
pub fn spread(world: &World, centre: Cell, n: usize) -> Vec<Cell> {
    let mut out = Vec::with_capacity(n);
    let side = i32::from(world.grid.size());
    let mut ring = 0i32;
    while out.len() < n && ring < 12 {
        let mut layer: Vec<(i32, i32)> = Vec::new();
        for dy in -ring..=ring {
            for dx in -ring..=ring {
                if dx.abs().max(dy.abs()) == ring {
                    layer.push((dx, dy));
                }
            }
        }
        layer.sort_by_key(|(dx, dy)| (dx * dx + dy * dy, *dy, *dx));
        for (dx, dy) in layer {
            let (x, y) = (i32::from(centre.x) + dx, i32::from(centre.y) + dy);
            if x < 0 || y < 0 || x >= side || y >= side {
                continue;
            }
            // Group orders keep a one-cell gap between figures, so they do not queue on a cell.
            let cell = Cell::new(x as u16, y as u16);
            let crowded = out
                .iter()
                .any(|c: &Cell| c.x.abs_diff(cell.x) < 2 && c.y.abs_diff(cell.y) < 2);
            if world.grid.passable(cell) && !crowded {
                out.push(cell);
                if out.len() == n {
                    break;
                }
            }
        }
        ring += 1;
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use sf_game::{Figure, JobTable, MapGrid};

    fn world() -> World {
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        w.insert(
            1,
            Figure {
                owner: 1,
                cell: Cell::new(10, 10),
                ..Figure::default()
            },
        );
        w.insert(
            2,
            Figure {
                owner: 0,
                cell: Cell::new(12, 10),
                unit_id: 7,
                ..Figure::default()
            },
        );
        w
    }

    #[test]
    fn hit_info_levels_pick_which_struck_figures_show_numbers() {
        // None shows nothing; Avatar only the avatar; Avatar and heroes both; All everything.
        assert!(!hit_info_shows(0, true, true));
        assert!(hit_info_shows(1, true, false));
        assert!(!hit_info_shows(1, false, true));
        assert!(hit_info_shows(2, false, true));
        assert!(hit_info_shows(2, true, false));
        assert!(!hit_info_shows(2, false, false));
        assert!(hit_info_shows(3, false, false));
        // The default (All) keeps every number, and an unknown level reads as All.
        assert!(hit_info_shows(9, false, false));
    }

    #[test]
    fn a_deliverys_number_lives_one_second_of_the_players_time_near_the_camera() {
        let mut d = Deliveries::default();
        d.add([10.0, 10.0, 1.0], 10, 100.0, 1.0);
        d.add([40.0, 10.0, 1.0], 20, 100.0, 3.0);
        let eye = [10.0, 10.0, 20.0];
        let now = |d: &Deliveries, at: f64, eye| -> Vec<u32> {
            d.shown(at, eye).map(|d| d.amount).collect()
        };
        assert_eq!(now(&d, 105.0, eye), [10, 20]);
        assert_eq!(d.0[0].at[2], 3.0, "two units over the feet");
        assert!((d.0[0].age(105.0) - 0.5).abs() < 1e-6);
        // Ten ticks are a second at normal speed; at 3x a second is thirty ticks.
        assert_eq!(now(&d, 110.0, eye), [20]);
        d.expire(129.0);
        assert_eq!(now(&d, 129.0, eye), [20]);
        d.expire(130.0);
        assert!(d.0.is_empty());
        // Farther than 90 units from the camera nothing is drawn.
        d.add([10.0, 10.0, 0.0], 10, 200.0, 1.0);
        assert!(now(&d, 200.0, [10.0, 10.0, 92.1]).is_empty());
        assert_eq!(now(&d, 200.0, [10.0, 10.0, 91.9]), [10]);
    }

    #[test]
    fn a_hundred_workers_at_one_door_show_one_number_at_a_time() {
        let mut d = Deliveries::default();
        for i in 0..100u16 {
            let x = 10.0 + f32::from(i % 4) * 0.2;
            d.add([x, 10.0, 0.0], 10, f64::from(i / 10), 3.0);
        }
        assert_eq!(d.0.len(), 1);
        // Workers a cell apart keep their own.
        d.add([10.0 + 1.4 * 2.0, 10.0, 0.0], 20, 10.0, 3.0);
        assert_eq!(d.0.len(), 2);
    }

    #[test]
    fn a_hit_makes_a_number_and_three_cues_and_a_miss_the_word() {
        let w = world();
        let mut fx = FightFx::default();
        let ev = [GameEvent::Swing {
            attacker: 1,
            target: 2,
            chance: 90,
            hit: true,
            raw: 5,
            damage: 4,
        }];
        fx.ingest(&w, 1, &ev, &|_| [0.0; 3], &|_| [0.0; 3]);
        assert_eq!(fx.floaters.len(), 1);
        assert_eq!(fx.floaters[0].text, "4");
        let kinds: Vec<CueKind> = fx.cues.iter().map(|c| c.kind).collect();
        // Retired expectation (AGENTS: rule 7): the old test pinned a scream at every hit; the
        // original's scream is the hit-reaction movie's sound (facechat19, below).
        assert_eq!(kinds, [CueKind::Attack, CueKind::Hit]);
        assert!(fx.last_fight.contains_key(&1) && fx.last_fight.contains_key(&2));
        let ev = [GameEvent::Swing {
            attacker: 2,
            target: 1,
            chance: 10,
            hit: false,
            raw: 0,
            damage: 0,
        }];
        fx.ingest(&w, 1, &ev, &|_| [0.0; 3], &|_| [0.0; 3]);
        assert_eq!(fx.floaters[1].text, "miss");
        assert!(fx.floaters[1].own_target);
    }

    #[test]
    fn the_scream_plays_once_when_a_figure_enters_the_hit_reaction_job_not_at_every_hit() {
        let mut w = world();
        let mut fx = FightFx::default();
        let hit = [GameEvent::Swing {
            attacker: 1,
            target: 2,
            chance: 90,
            hit: true,
            raw: 5,
            damage: 4,
        }];
        // Sixty damaging hits that stagger nobody: not one scream.
        for tick in 1..=60 {
            w.tick = tick;
            fx.ingest(&w, 1, &hit, &|_| [0.0; 3], &|_| [0.0; 3]);
        }
        assert!(fx.cues.iter().all(|c| c.kind != CueKind::Scream));
        // The target staggers (job 111 for three ticks): one scream, at the victim, on entry.
        fx.cues.clear();
        for tick in 61..=63 {
            w.tick = tick;
            w.figure_mut(2).unwrap().job.id = sf_game::JobId::CRITICAL_HIT;
            fx.ingest(&w, 1, &hit, &|_| [0.0; 3], &|_| [0.0; 3]);
        }
        let screams: Vec<u16> = fx
            .cues
            .iter()
            .filter(|c| c.kind == CueKind::Scream)
            .map(|c| c.slot)
            .collect();
        assert_eq!(screams, [2]);
        // Out of the job and staggered again later: a second scream.
        w.tick = 64;
        w.figure_mut(2).unwrap().job.id = sf_game::JobId::WARRIOR_NOTHING;
        fx.ingest(&w, 1, &hit, &|_| [0.0; 3], &|_| [0.0; 3]);
        w.tick = 65;
        w.figure_mut(2).unwrap().job.id = sf_game::JobId::CRITICAL_HIT;
        fx.ingest(&w, 1, &hit, &|_| [0.0; 3], &|_| [0.0; 3]);
        assert_eq!(
            fx.cues.iter().filter(|c| c.kind == CueKind::Scream).count(),
            2
        );
    }

    /// A 60-second duel, one blow a second from each fighter, the engine's own stagger rule
    /// (`effects::staggers`: a blow below a twentieth of the target's life never staggers it, a
    /// tenth or more always does): the cries heard per figure are the war cry of each swing and
    /// the scream of each stagger - not a scream at every hit (the owner's "a voice line about
    /// once per second", 2026-11-24).
    #[test]
    fn a_sixty_second_duel_screams_only_when_a_blow_staggers() {
        use sf_game::effects::staggers;
        let mut w = world();
        let mut fx = FightFx::default();
        let mut seed = 12_345u32;
        let mut next_roll = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) % 100 + 1
        };
        // Life maximum 1000; blows of 20..80 (2 to 8 % of it): the stagger rule's middle band.
        let life_max = 1000u16;
        let mut stagger_left = [0u32; 2];
        let mut entered = [0u32; 2];
        // (war cries, screams) heard per figure.
        let mut heard = [(0u32, 0u32); 2];
        for tick in 1..=600u64 {
            w.tick = tick;
            let mut events = Vec::new();
            for side in 0..2usize {
                let slot = side as u16 + 1;
                if stagger_left[side] > 0 {
                    stagger_left[side] -= 1;
                } else if w
                    .figure(slot)
                    .is_some_and(|f| f.job.id == sf_game::JobId::CRITICAL_HIT)
                {
                    w.figure_mut(slot).unwrap().job.id = sf_game::JobId::WARRIOR_NOTHING;
                }
                // Each fighter swings once a second, on its own tick of the ten.
                if tick % 10 == side as u64 * 5 {
                    let target = 2 - side as u16;
                    let damage = 20 + (next_roll() % 61) as u16;
                    events.push(GameEvent::Swing {
                        attacker: slot,
                        target,
                        chance: 90,
                        hit: true,
                        raw: damage,
                        damage,
                    });
                    let tside = usize::from(target - 1);
                    let roll = next_roll() as u16;
                    if staggers(damage, life_max, roll) && stagger_left[tside] == 0 {
                        w.figure_mut(target).unwrap().job.id = sf_game::JobId::CRITICAL_HIT;
                        stagger_left[tside] = 3;
                        entered[tside] += 1;
                    }
                }
            }
            fx.ingest(&w, 1, &events, &|_| [0.0; 3], &|_| [0.0; 3]);
            for cue in fx.take_cues() {
                let side = usize::from(cue.slot - 1);
                match cue.kind {
                    CueKind::Attack => heard[side].0 += 1,
                    CueKind::Scream => heard[side].1 += 1,
                    _ => {}
                }
            }
        }
        for side in 0..2usize {
            let (attacks, screams) = heard[side];
            assert_eq!(attacks, 60, "one war cry per swing, 60 swings");
            assert_eq!(screams, entered[side], "one scream per stagger");
            assert!(
                screams > 0 && screams < 60,
                "{screams} screams for 60 hits: only the staggering blows scream"
            );
        }
    }
    #[test]
    fn a_blow_on_a_building_plays_the_hit_cue_at_the_building() {
        let w = world();
        let mut fx = FightFx::default();
        let ev = [GameEvent::BuildingHit {
            attacker: 1,
            building: 3,
            damage: 9,
        }];
        let at_building = |b: u16| {
            assert_eq!(b, 3);
            [40.0, 50.0, 1.0]
        };
        fx.ingest(&w, 1, &ev, &|_| [0.0; 3], &at_building);
        assert!(fx.last_fight.contains_key(&1));
        assert_eq!(fx.cues.len(), 1);
        let cue = &fx.cues[0];
        assert_eq!(cue.kind, CueKind::Hit);
        assert_eq!(cue.at, [40.0, 50.0, 1.0]);
        assert_eq!(cue.weapon, w.figure(1).map_or(0, |f| f.melee.kind));
        assert_eq!(cue.slot, 1);
    }

    #[test]
    fn spells_show_health_bars_numbers_and_resists() {
        let w = world();
        let mut fx = FightFx::default();
        let ev = [
            GameEvent::SpellAdded {
                slot: 1,
                spell: 14,
                caster: 1,
                target: 2,
                origin: 0,
            },
            GameEvent::SpellResolved {
                caster: 1,
                target: 2,
                spell: 14,
                resisted: false,
                damage: 10,
            },
            GameEvent::SpellDamage {
                caster: 1,
                target: 2,
                damage: 1,
            },
            GameEvent::SpellResolved {
                caster: 1,
                target: 2,
                spell: 14,
                resisted: true,
                damage: 0,
            },
            GameEvent::Healed {
                caster: 1,
                target: 1,
                amount: 16,
            },
        ];
        fx.ingest(&w, 1, &ev, &|_| [0.0; 3], &|_| [0.0; 3]);
        assert!(fx.last_fight.contains_key(&1) && fx.last_fight.contains_key(&2));
        let texts: Vec<&str> = fx.floaters.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(texts, ["10", "1", "resisted", "+16"]);
    }

    #[test]
    fn numbers_and_fight_marks_fade_with_the_ticks() {
        let mut w = world();
        let mut fx = FightFx::default();
        let ev = [GameEvent::Died {
            figure: 2,
            killer: 1,
        }];
        fx.ingest(&w, 1, &ev, &|_| [0.0; 3], &|_| [0.0; 3]);
        assert!(fx.last_fight.contains_key(&2));
        w.tick += FIGHT_BAR_TICKS + 1;
        fx.ingest(&w, 1, &[], &|_| [0.0; 3], &|_| [0.0; 3]);
        assert!(!fx.last_fight.contains_key(&2));
    }

    #[test]
    fn a_group_order_spreads_over_distinct_cells() {
        let w = world();
        let cells = spread(&w, Cell::new(30, 30), 4);
        assert_eq!(cells.len(), 4);
        let mut sorted = cells.clone();
        sorted.sort_by_key(|c| (c.x, c.y));
        sorted.dedup();
        assert_eq!(sorted.len(), 4);
        assert_eq!(cells[0], Cell::new(30, 30));
    }

    #[test]
    fn a_shot_plays_the_draw_and_only_a_miss_shows_at_once() {
        let w = world();
        let mut fx = FightFx::default();
        let ev = [
            GameEvent::Shot {
                shooter: 1,
                target: 2,
                chance: 50,
                hit: false,
                damage: 0,
                flight: 3,
            },
            GameEvent::Shot {
                shooter: 1,
                target: 2,
                chance: 50,
                hit: true,
                damage: 5,
                flight: 3,
            },
        ];
        fx.ingest(&w, 1, &ev, &|_| [0.0; 3], &|_| [0.0; 3]);
        let kinds: Vec<CueKind> = fx.cues.iter().map(|c| c.kind).collect();
        // The miss: the release and the miss; the hit: the release alone, its number comes with
        // the arrow. No war cry rides a shot (SOUND-01-SCREAM, the ranged movies' sound rows).
        assert_eq!(kinds, [CueKind::Shot, CueKind::Miss, CueKind::Shot]);
        let texts: Vec<&str> = fx.floaters.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(texts, ["miss"]);
    }

    #[test]
    fn a_spell_plays_its_cast_and_impact_cues() {
        let w = world();
        let mut fx = FightFx::default();
        let ev = [
            GameEvent::SpellAdded {
                slot: 1,
                spell: 14,
                caster: 1,
                target: 2,
                origin: 0,
            },
            GameEvent::SpellResolved {
                caster: 1,
                target: 2,
                spell: 14,
                resisted: false,
                damage: 10,
            },
            GameEvent::Healed {
                caster: 1,
                target: 1,
                amount: 6,
            },
        ];
        fx.ingest(&w, 1, &ev, &|_| [0.0; 3], &|_| [0.0; 3]);
        let kinds: Vec<CueKind> = fx.cues.iter().map(|c| c.kind).collect();
        // The cast begins with the spell entering the table; the resolve is its impact; a heal
        // has the healing impact.
        assert_eq!(kinds, [CueKind::Cast, CueKind::SpellHit, CueKind::Heal]);
    }
}
