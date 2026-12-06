// SPDX-License-Identifier: GPL-3.0-or-later
//! Projectiles in flight: an arrow leaves a shooter at the end of the draw, homes on its target
//! at a fixed speed and, on arrival, resolves its blow through the damage pipeline
//! (`SF2-RULES-D-PROJECTILE`).
//!
//! The rules are the arrow class's (`CGdProjectileArrow`, `src: 0x008C9C20`, `0x008C9730`,
//! `0x008C9EC0` [decomp]) and its base's (`0x008CD820`, `0x008CD3A0`, `0x008CD400`). The area
//! classes (fire ball, rock bullet, ice comet) are spells and are not built here.

use crate::combat::{compute, AttackEntry, StrikeOptions};
use crate::stats::FigureStats;
use crate::world::{EntityClass, EntityId, World};

/// The speed of an arrow in world units per second: the constant the launcher hands the
/// projectile constructor for a weapon's projectile (`src: 0x008903A0` [decomp]; which of the
/// two constants in that body is the weapon branch is `conf: med`).
pub const ARROW_SPEED: f32 = 20.0;
/// The flight advances this share of the speed each 100 ms tick (`src: 0x008CD820` [decomp]).
pub const TICK_SHARE: f32 = 0.1;
/// A projectile has landed when its horizontal distance to its aim point is under this
/// (`src: 0x008CD3A0` [decomp]).
pub const LANDING_EPSILON: f32 = 0.01;
/// The arc's height at its top is this times the clamped length share (`src: 0x008C9730`
/// [decomp]: the argument 5.0).
pub const ARC_HEIGHT: f32 = 5.0;
/// The length that scales the arc: 50 world units (`src: 0x008C9730` [decomp]: the argument 50.0).
pub const ARC_LENGTH_UNIT: f32 = 50.0;

/// The height of a projectile's drawn position above its straight line, `progress` of the way
/// along a flight of horizontal length `total` (`src: 0x008CD820` [decomp]): a parabola that is 0
/// at both ends and `5 x clamp(total / 50, 0.1, 2)` at the middle. Drawing only: the flight
/// itself, and so its timing, follows the straight line.
#[must_use]
pub fn arc_offset(total: f32, progress: f32) -> f32 {
    if total <= 0.0 || progress >= total {
        return 0.0;
    }
    let t = progress / total * 2.0 - 1.0;
    (1.0 - t * t) * (total / ARC_LENGTH_UNIT).clamp(0.1, 2.0) * ARC_HEIGHT
}

/// One projectile in flight.
#[derive(Debug, Clone, PartialEq)]
pub struct Projectile {
    /// The projectile's number (never reused).
    pub id: u32,
    /// Who shot it.
    pub shooter: EntityId,
    /// Whom it flies at.
    pub target: EntityId,
    /// Where it is, `[x, y, z]` in world units (the straight line, without the arc).
    pub position: [f32; 3],
    /// Where it left the shooter.
    pub origin: [f32; 3],
    /// Where it flies to: the target's position, refreshed every tick while the target lives.
    pub aim: [f32; 3],
    /// World units per second.
    pub speed: f32,
    /// The tick it was launched on.
    pub launched: u64,
    pub(crate) entry: AttackEntry,
    pub(crate) shooter_stats: FigureStats,
}

impl Projectile {
    /// The drawn height above the straight line now (`arc_offset`).
    #[must_use]
    pub fn arc(&self) -> f32 {
        let horizontal = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[2] - b[2]);
        arc_offset(
            horizontal(self.origin, self.aim),
            horizontal(self.origin, self.position),
        )
    }
}

/// What a projectile did that a test or a renderer wants to see.
#[derive(Debug, Clone, PartialEq)]
pub enum ProjectileEvent {
    /// A projectile left its shooter.
    Launched {
        /// The tick.
        tick: u64,
        /// The projectile.
        projectile: u32,
        /// Who shot it.
        shooter: EntityId,
        /// At whom.
        target: EntityId,
    },
    /// A projectile reached its aim point and resolved.
    Landed {
        /// The tick.
        tick: u64,
        /// The projectile.
        projectile: u32,
        /// Who shot it.
        shooter: EntityId,
        /// At whom.
        target: EntityId,
        /// Ticks from the launch to the landing.
        flight_ticks: u64,
        /// Was the target still a living figure to hit? When not, nothing was struck.
        target_valid: bool,
        /// Did the hit roll succeed (false when the target was not valid)?
        hit: bool,
        /// The health taken.
        damage: f32,
        /// Did the target reach 0 health?
        killed: bool,
    },
}

/// All projectiles of a world.
#[derive(Debug, Clone, Default)]
pub struct ProjectileSystem {
    next: u32,
    pub(crate) live: Vec<Projectile>,
    pub(crate) events: Vec<ProjectileEvent>,
}

impl ProjectileSystem {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// A digest of the flights for the world's state hash.
    pub(crate) fn words(&self) -> Vec<u64> {
        let mut out = vec![u64::from(self.next)];
        for p in &self.live {
            out.extend([u64::from(p.id), u64::from(p.target.0), p.launched]);
            for v in p.position.iter().chain(p.aim.iter()) {
                out.push(u64::from(v.to_bits()));
            }
        }
        out
    }
}

fn distance3(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

impl World {
    /// The projectiles in flight, oldest first.
    #[must_use]
    pub fn projectiles(&self) -> &[Projectile] {
        &self.projectiles.live
    }

    /// Everything the projectiles reported since the last call, oldest first.
    pub fn take_projectile_events(&mut self) -> Vec<ProjectileEvent> {
        std::mem::take(&mut self.projectiles.events)
    }

    fn position3(&self, id: EntityId) -> Option<[f32; 3]> {
        self.entity(id).map(|e| e.position)
    }

    /// Launch an arrow from `shooter` at `target` with the shooter's ranged `entry`
    /// (`src: 0x008903A0` [decomp]): it starts at the shooter and flies at [`ARROW_SPEED`].
    /// Returns its number; `None` when either is not in the world.
    pub fn launch_arrow(
        &mut self,
        shooter: EntityId,
        target: EntityId,
        entry: &AttackEntry,
    ) -> Option<u32> {
        let origin = self.position3(shooter)?;
        let aim = self.position3(target)?;
        let shooter_stats = self.entity(shooter)?.stats.clone()?;
        let id = self.projectiles.next;
        self.projectiles.next += 1;
        let tick = self.tick;
        self.projectiles.live.push(Projectile {
            id,
            shooter,
            target,
            position: origin,
            origin,
            aim,
            speed: ARROW_SPEED,
            launched: tick,
            entry: entry.clone(),
            shooter_stats,
        });
        self.projectiles.events.push(ProjectileEvent::Launched {
            tick,
            projectile: id,
            shooter,
            target,
        });
        Some(id)
    }

    /// One tick of every projectile (`src: 0x008CD820`, `0x008CD3A0`, `0x008CD400` [decomp]):
    /// refresh the aim while the target is a living figure, move `speed x 0.1` toward it along
    /// the straight line (never past it), and resolve once the horizontal distance to the aim
    /// point is under [`LANDING_EPSILON`]. A projectile launched this tick first moves next tick
    /// (**OpenForce's own** ordering: the event scheduler's order inside a tick was not read).
    pub(crate) fn step_projectiles(&mut self) {
        let tick = self.tick;
        let flying = std::mem::take(&mut self.projectiles.live);
        let mut keep = Vec::with_capacity(flying.len());
        for mut p in flying {
            if p.launched >= tick {
                keep.push(p);
                continue;
            }
            if let Some(e) = self.entity(p.target) {
                if e.alive && e.class == EntityClass::Figure {
                    p.aim = e.position;
                }
            }
            let step = p.speed * TICK_SHARE;
            let left = distance3(p.position, p.aim);
            if left > 0.0 {
                let go = step.min(left) / left;
                let aim = p.aim;
                for (at, to) in p.position.iter_mut().zip(aim) {
                    *at += (to - *at) * go;
                }
            }
            let horizontal = (p.position[0] - p.aim[0]).hypot(p.position[2] - p.aim[2]);
            if horizontal < LANDING_EPSILON {
                self.land(&p);
            } else {
                keep.push(p);
            }
        }
        keep.append(&mut self.projectiles.live);
        self.projectiles.live = keep;
    }

    /// The arrow arrived (`src: 0x008C9EC0` [decomp]): when the target still is a living figure
    /// with stats the blow resolves through the damage pipeline with the shooter's stats as they
    /// are now (as they were at the launch when the shooter has gone); a target that has died or
    /// left the world is not struck and the projectile is simply gone.
    fn land(&mut self, p: &Projectile) {
        let tick = self.tick;
        if self.building_health(p.target).is_some() {
            self.land_on_building(p);
            return;
        }
        let target_valid = self.is_live_figure(p.target)
            && p.shooter != p.target
            && self.entity(p.target).is_some_and(|e| e.stats.is_some());
        let mut hit = false;
        let mut damage = 0.0;
        let mut killed = false;
        if target_valid {
            let shooter_stats = self
                .entity(p.shooter)
                .filter(|e| e.alive)
                .and_then(|e| e.stats.clone())
                .unwrap_or_else(|| p.shooter_stats.clone());
            let victim_stats = self.entity(p.target).and_then(|e| e.stats.clone());
            if let Some(victim_stats) = victim_stats {
                let names = self.jobs.names.clone();
                let options = StrikeOptions {
                    ignore_hit_chance: false,
                    difficulty: self.jobs.difficulty,
                };
                let result = compute(
                    self.rng_mut(),
                    &shooter_stats,
                    &victim_stats,
                    &p.entry,
                    &names,
                    options,
                );
                if result.hit {
                    if let Some(change) = self.change_health(p.target, -result.total) {
                        damage = -change;
                    }
                    killed = self.entity(p.target).is_some_and(|e| !e.alive);
                }
                hit = result.hit;
            }
        }
        self.projectiles.events.push(ProjectileEvent::Landed {
            tick,
            projectile: p.id,
            shooter: p.shooter,
            target: p.target,
            flight_ticks: tick - p.launched,
            target_valid,
            hit,
            damage,
            killed,
        });
    }
}

impl World {
    /// An arrow on a building (`src: 0x008C9EC0 [decomp]`): no hit roll; the armour less the
    /// shooter's pierce comes off the physical entries, and the building receives them.
    fn land_on_building(&mut self, p: &Projectile) {
        let tick = self.tick;
        let live = self.entity(p.shooter).filter(|e| e.alive);
        let pierce = live
            .and_then(|e| e.stats.as_ref())
            .map_or(p.shooter_stats.armour_pierce, |s| s.armour_pierce);
        let shooter = live.map(|e| e.id);
        let damage = self
            .strike_building(shooter, p.target, &p.entry, pierce)
            .unwrap_or(0.0);
        let killed = self.entity(p.target).is_some_and(|e| !e.alive);
        self.projectiles.events.push(ProjectileEvent::Landed {
            tick,
            projectile: p.id,
            shooter: p.shooter,
            target: p.target,
            flight_ticks: tick - p.launched,
            target_valid: true,
            hit: true,
            damage,
            killed,
        });
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Projectile {
    id,
    shooter,
    target,
    position,
    origin,
    aim,
    speed,
    launched,
    entry,
    shooter_stats,
});
crate::codec::codec_enum!(ProjectileEvent {
    0 => Launched { tick: tick, projectile: projectile, shooter: shooter, target: target },
    1 => Landed {
        tick: tick, projectile: projectile, shooter: shooter, target: target,
        flight_ticks: flight_ticks, target_valid: target_valid, hit: hit, damage: damage,
        killed: killed
    },
});
crate::codec::codec_struct!(ProjectileSystem { next, live, events });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arc_is_zero_at_both_ends_and_highest_in_the_middle() {
        assert_eq!(arc_offset(20.0, 0.0), 0.0);
        assert_eq!(arc_offset(20.0, 20.0), 0.0);
        let mid = arc_offset(20.0, 10.0);
        assert!(mid > arc_offset(20.0, 5.0) && mid > arc_offset(20.0, 15.0));
        // total 20 -> clamp(0.4) x 5 = 2.0 at the top.
        assert!((mid - 2.0).abs() < 1e-5);
    }

    #[test]
    fn the_arc_height_is_clamped_between_a_tenth_and_two() {
        // A very short flight: 0.1 x 5 = 0.5 at the top. A very long one: 2 x 5 = 10.
        assert!((arc_offset(1.0, 0.5) - 0.5).abs() < 1e-5);
        assert!((arc_offset(500.0, 250.0) - 10.0).abs() < 1e-4);
    }
}
