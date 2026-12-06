// SPDX-License-Identifier: GPL-3.0-or-later
//! The projectile family: `CGdSpellFireBall` launches a fire ball that flies to its target and, on
//! landing, splits an area budget over the figures around the impact point (`SF2-SPELLS-AREA`).
//!
//! Rules (`SF2-RULES-E-FIREBALL`):
//! - the spell object creates the projectile when the target is a ground point or a figure that can
//!   be attacked (`src: 0x008A6D50` [decomp]); the speed handed to the projectile constructor is
//!   the literal 12.0 (`src: 0x008A6D50`, `conf: low`: which argument is the speed was not
//!   settled);
//! - the flight is the arrow's (`SF2-RULES-D-PROJECTILE`): `speed x 0.1` per tick toward the aim
//!   point, the aim refreshed while the target lives, landed when the horizontal distance is under
//!   0.01 (`src: 0x008CD820`, `0x008CD3A0`);
//! - the impact collects the living figures within parameter 10 of the aim point, on the other side
//!   of the caster (`src: 0x008CB130`, `0x008CAB60` [decomp]); when the projectile has no figure
//!   target a figure within 1.0 of the aim point takes the primary's place (`0x008CB284..0x008CB375`);
//! - at most `round(17)` figures are hit; `share = 8 / limit` when more were found, otherwise
//!   `min(8 / found, 2)` (`0x008CB3DA..0x008CB434`); each takes one damage entry of type 4 through
//!   the damage pipeline (`0x008CB491`), the primary first;
//! - before the shares, the record named by parameter 19 is started on the primary figure by the same
//!   dispatch that starts any spell (`src: 0x008CB130` [decomp]: a call of `0x0085BF60`), here the
//!   over-time record of `dot.rs`.

use crate::projectile::{LANDING_EPSILON, TICK_SHARE};
use crate::spellmem::SpellRecord;
use crate::spells::{CastTarget, SpellEvent};
use crate::world::{EntityClass, EntityId, World};

/// The projectile's speed in world units per second (`src: 0x008A6D50`, `conf: low`).
pub const FIREBALL_SPEED: f32 = 12.0;
/// The damage type byte of an impact entry (`src: 0x008CB130` [decomp]).
pub const IMPACT_TYPE: u8 = 4;
/// Parameter id of the radius of the area.
pub const PARAM_RADIUS: u32 = 10;
/// Parameter id of the most figures hit.
pub const PARAM_MAX_TARGETS: u32 = 17;
/// Parameter id of the area budget.
pub const PARAM_BUDGET: u32 = 8;
/// Parameter id of the cap of one figure's share.
pub const PARAM_CAP: u32 = 2;
/// Parameter id of the follow-up record.
pub const PARAM_FOLLOW_UP: u32 = 19;
/// A figure this close to the aim point may stand in for a missing primary target
/// (`src: 0x008CB284..0x008CB375`).
pub const PRIMARY_RADIUS: f32 = 1.0;

/// One fire ball in flight.
#[derive(Debug, Clone, PartialEq)]
pub struct Flight {
    /// The flight's number (never reused).
    pub id: u32,
    /// Who cast it.
    pub caster: EntityId,
    /// The spell record's id.
    pub spell: u32,
    /// The record, for the impact.
    pub record: SpellRecord,
    /// The power the cast was made with.
    pub power: f32,
    /// The figure it flies at, if any.
    pub target: Option<EntityId>,
    /// Where it is, `[x, y, z]`.
    pub position: [f32; 3],
    /// Where it flies to.
    pub aim: [f32; 3],
    /// World units per second.
    pub speed: f32,
    /// The tick it was launched on.
    pub launched: u64,
}

fn distance3(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn horizontal(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[2] - b[2])
}

/// Launch the fire ball from the caster at the cast's target.
pub(crate) fn start(
    world: &mut World,
    caster: EntityId,
    record: &SpellRecord,
    power: f32,
    target: CastTarget,
) {
    let Some(origin) = world.entity(caster).map(|e| e.position) else {
        return;
    };
    let (aim, figure) = match target {
        CastTarget::Figure(t) if world.is_live_figure(t) => {
            let Some(at) = world.entity(t).map(|e| e.position) else {
                return;
            };
            (at, Some(t))
        }
        CastTarget::Ground(p) => {
            let y = world.height_at(p[0], p[1]).unwrap_or(origin[1]);
            ([p[0], y, p[1]], None)
        }
        _ => return,
    };
    let id = world.spells.next_flight;
    world.spells.next_flight += 1;
    let tick = world.tick;
    world.spells.flights.push(Flight {
        id,
        caster,
        spell: record.id,
        record: record.clone(),
        power,
        target: figure,
        position: origin,
        aim,
        speed: FIREBALL_SPEED,
        launched: tick,
    });
    world.spells.events.push(SpellEvent::Launched {
        tick,
        flight: id,
        caster,
        spell: record.id,
    });
}

/// One tick of every flight; a flight launched this tick first moves next tick (**OpenForce's
/// own** ordering, as for arrows).
pub(crate) fn step(world: &mut World) {
    let tick = world.tick;
    let flying = std::mem::take(&mut world.spells.flights);
    let mut keep = Vec::with_capacity(flying.len());
    for mut f in flying {
        if f.launched >= tick {
            keep.push(f);
            continue;
        }
        if let Some(e) = f.target.and_then(|t| world.entity(t)) {
            if e.alive && e.class == EntityClass::Figure {
                f.aim = e.position;
            }
        }
        let step = f.speed * TICK_SHARE;
        let left = distance3(f.position, f.aim);
        if left > 0.0 {
            let go = step.min(left) / left;
            let aim = f.aim;
            for (at, to) in f.position.iter_mut().zip(aim) {
                *at += (to - *at) * go;
            }
        }
        if horizontal(f.position, f.aim) < LANDING_EPSILON {
            land(world, &f);
        } else {
            keep.push(f);
        }
    }
    keep.append(&mut world.spells.flights);
    world.spells.flights = keep;
}

/// The fire ball arrives: follow-up on the primary, then the shares.
fn land(world: &mut World, f: &Flight) {
    let tick = world.tick;
    let rec = &f.record;
    let radius = rec.eval(PARAM_RADIUS, f.power, 0);
    let limit = rec.eval(PARAM_MAX_TARGETS, f.power, 0).round().max(0.0) as usize;
    let budget = rec.eval(PARAM_BUDGET, f.power, 0);
    let cap = rec.eval(PARAM_CAP, f.power, 0);

    // The living, hostile figures in the area, nearest first.
    let primary_target = f
        .target
        .filter(|t| world.is_live_figure(*t) && world.is_hostile(f.caster, *t));
    let mut found: Vec<(f32, EntityId)> = world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure && e.alive && e.stats.is_some())
        .filter(|e| e.id != f.caster && world.is_hostile(f.caster, e.id))
        .map(|e| (horizontal(f.aim, e.position), e.id))
        .filter(|(d, _)| *d <= radius)
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let primary = primary_target.or_else(|| {
        found
            .first()
            .filter(|(d, _)| *d < PRIMARY_RADIUS)
            .map(|(_, id)| *id)
    });
    if let Some(p) = primary {
        found.sort_by_key(|(_, id)| u8::from(*id != p));
        // The sort above is stable: the primary moves to the front, the rest keep their order.
    }
    let count = found.len();
    if count == 0 {
        return;
    }
    let share = if count > limit {
        if limit == 0 {
            0.0
        } else {
            budget / limit as f32
        }
    } else {
        (budget / count as f32).min(cap)
    };
    world.spells.events.push(SpellEvent::Impact {
        tick,
        flight: f.id,
        caster: f.caster,
        spell: f.spell,
        found: count,
        share,
    });
    let follow = rec.eval(PARAM_FOLLOW_UP, f.power, 0).round().max(0.0) as u32;
    if let (Some(p), true) = (primary, follow > 0) {
        world.start_effect(f.caster, follow, f.power, CastTarget::Figure(p));
    }
    for (_, victim) in found.into_iter().take(limit) {
        let Some((taken, killed)) =
            world.spell_damage_checked(f.caster, f.spell, victim, IMPACT_TYPE, share)
        else {
            continue;
        };
        world.spells.events.push(SpellEvent::Damaged {
            tick,
            caster: f.caster,
            spell: f.spell,
            target: victim,
            amount: taken,
            killed,
        });
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Flight {
    id,
    caster,
    spell,
    record,
    power,
    target,
    position,
    aim,
    speed,
    launched,
});
