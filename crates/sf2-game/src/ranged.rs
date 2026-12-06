// SPDX-License-Identifier: GPL-3.0-or-later
//! The ranged attack: the range an attack entry carries, the range test, the two ranged jobs'
//! lengths and the world's side of the chain (`SF2-RULES-D-RANGED`).
//!
//! The chain itself (walk into range, draw, launch, follow through) is run by `jobs.rs`; the
//! projectile it launches is `projectile.rs`.

use sf2_data::{Record, Value};

use crate::combat::AttackEntry;
use crate::world::{EntityId, World};

/// The kinds of an attack entry that shoot: 3, 4 and 10 (`SF2-RULES-A-ATTACK`; the hate weights
/// give them `RankFactorRanged`, `src: 0x007FE970 [decomp]`).
pub const RANGED_KINDS: [u8; 3] = [3, 4, 10];

/// The id of the job whose table duration is the follow-through after the launch
/// (`CGdJobHitTargetRanged2`, `src: 0x0088FDC0`, `0x00891B40`, `0x008900F0` [decomp]).
pub const FOLLOW_THROUGH_JOB: u32 = 7;

/// Is `kind` one of the ranged attack kinds?
#[must_use]
pub fn is_ranged_kind(kind: u8) -> bool {
    RANGED_KINDS.contains(&kind)
}

/// A ranged attack entry with the range it carries. The entry's two words at memory `+0x08` and
/// `+0x0c` are floats: the least and the greatest distance, centre to centre, the figure shoots
/// from (`src: 0x0086BA50` hands them to the range follower, `0x008420D0` tests them;
/// `[data]` Orc Archer 291: 0 and 14).
#[derive(Debug, Clone, PartialEq)]
pub struct RangedAttack {
    /// The attack entry: duration, kind and damage list, as for a melee blow.
    pub entry: AttackEntry,
    /// The least distance a shot may be fired from (0 in every shipped entry but a few).
    pub min_range: f32,
    /// The greatest distance, before the body allowance of [`RangedAttack::in_range`].
    pub max_range: f32,
}

/// The body allowance added to the sum of the two radii to give the follower's greatest range
/// (`src: 0x008891F0 [decomp]`: `max(maxRange, targetRadius + ownRadius + 0.5)`).
pub const BODY_ALLOWANCE: f32 = 0.5;

impl RangedAttack {
    /// Every ranged entry (kind 3, 4 or 10) of a decoded unit record, in database order.
    #[must_use]
    pub fn list_of(record: &Record) -> Vec<Self> {
        let mut out = Vec::new();
        for field in &record.fields {
            let Value::Group(group) = field else { continue };
            let [Value::U8(_), Value::List(entries)] = group.as_slice() else {
                continue;
            };
            for entry in entries {
                if let Some(one) = Self::from_entry(entry) {
                    out.push(one);
                }
            }
            break;
        }
        out
    }

    fn from_entry(entry: &[Value]) -> Option<Self> {
        let Value::U8(kind) = entry.get(2)? else {
            return None;
        };
        if !is_ranged_kind(*kind) {
            return None;
        }
        let Value::U32(duration_ms) = entry.get(1)? else {
            return None;
        };
        let (Value::U32(min), Value::U32(max)) = (entry.get(4)?, entry.get(5)?) else {
            return None;
        };
        let Value::List(list) = entry.last()? else {
            return None;
        };
        let mut damage = Vec::with_capacity(list.len());
        for triple in list {
            let [Value::U8(kind), Value::U32(lo), Value::U32(hi)] = triple.as_slice() else {
                return None;
            };
            damage.push(crate::combat::DamageRange {
                kind: *kind,
                min: f32::from_bits(*lo),
                max: f32::from_bits(*hi),
            });
        }
        Some(Self {
            entry: AttackEntry {
                duration_ms: *duration_ms,
                kind: *kind,
                damage,
            },
            min_range: f32::from_bits(*min),
            max_range: f32::from_bits(*max),
        })
    }

    /// The first ranged entry that has a damage list: the one the shooter uses.
    #[must_use]
    pub fn first_of(record: &Record) -> Option<Self> {
        Self::list_of(record)
            .into_iter()
            .find(|a| !a.entry.damage.is_empty())
    }

    /// The greatest distance a shot is fired from for two bodies of these radii: the entry's own
    /// maximum, raised to the two radii and half a unit (`src: 0x008891F0 [decomp]`).
    #[must_use]
    pub fn effective_max(&self, own_radius: f32, target_radius: f32) -> f32 {
        self.max_range
            .max(own_radius + target_radius + BODY_ALLOWANCE)
    }

    /// The range test (`src: 0x008420D0 [decomp]`): the distance between the two centres is at
    /// least the least range and under the greatest. The unequal-pair branch of the original's
    /// test; the equal-pair branch (`min == max`, which every melee entry has) is the melee
    /// reach and is not used here.
    #[must_use]
    pub fn in_range(&self, distance: f32, own_radius: f32, target_radius: f32) -> bool {
        self.min_range <= distance && distance < self.effective_max(own_radius, target_radius)
    }
}

/// The lengths in ticks of the two ranged jobs for an attack of `attack_ms` (`src: 0x008900F0`,
/// `0x00891B40` [decomp]): the draw is `round((duration - table(7)) x factor x 10 x 0.001)`, the
/// follow-through is `round(table(7) x factor x 10 x 0.001)`, and a job that rounds to nothing
/// (or whose duration is shorter than the table's 1000 ms, which the original does not guard
/// and OpenForce treats as the "JobDuration <= 0" case) is one tick. Together they are the
/// attack's duration at the same speed factor.
#[must_use]
pub fn job_lengths(attack_ms: u32, factor: f32, table_ms: u32) -> (u64, u64) {
    let rounded = (attack_ms + 50) / 100 * 100;
    let ticks = |ms: u32| (ms as f32 * factor * 10.0 * 0.001).max(0.0).round() as u64;
    let draw = ticks(rounded.saturating_sub(table_ms)).max(1);
    let follow = ticks(table_ms).max(1);
    (draw, follow)
}

impl World {
    /// Give a figure its ranged attack (a figure built from a unit record has it already).
    pub fn attach_ranged(&mut self, id: EntityId, attack: RangedAttack) {
        self.jobs.ranged.insert(id.0, attack);
    }

    /// The figure's ranged attack, if it has one.
    #[must_use]
    pub fn ranged_attack_of(&self, id: EntityId) -> Option<&RangedAttack> {
        self.jobs.ranged.get(&id.0)
    }

    /// The attack entry the figure fights with: its ranged entry when it has one (the evaluator
    /// weights a ranged entry `0.5` against `0.49` for melee, `SF2-RULES-B-HATE`, so a figure with
    /// both prefers the bow; **OpenForce's own** reading of that tie), else its melee entry.
    #[must_use]
    pub fn primary_attack(&self, id: EntityId) -> Option<&AttackEntry> {
        self.jobs
            .ranged
            .get(&id.0)
            .map(|r| &r.entry)
            .or_else(|| self.jobs.attacks.get(&id.0))
    }

    /// Is `target` in the figure's attack range: the range test for a ranged figure, melee reach
    /// for any other.
    #[must_use]
    pub fn in_attack_range(&self, attacker: EntityId, target: EntityId) -> bool {
        match self.jobs.ranged.get(&attacker.0) {
            Some(ranged) => self.in_ranged_range(attacker, target, ranged),
            None => self.in_reach(attacker, target),
        }
    }

    pub(crate) fn in_ranged_range(
        &self,
        attacker: EntityId,
        target: EntityId,
        ranged: &RangedAttack,
    ) -> bool {
        let (Some(a), Some(b)) = (self.xz(attacker), self.xz(target)) else {
            return false;
        };
        let distance = (a[0] - b[0]).hypot(a[1] - b[1]);
        ranged.in_range(
            distance,
            self.figure_radius(attacker),
            self.figure_radius(target),
        )
    }

    /// The lengths of the figure's two ranged jobs now, from its speed factor.
    pub(crate) fn ranged_job_lengths(&self, id: EntityId, ranged: &RangedAttack) -> (u64, u64) {
        let params = self.params_of(id);
        let factor = self
            .entity(id)
            .and_then(|e| e.stats.as_ref())
            .map_or(1.0, |stats| {
                crate::job::speed_factor(stats, params.riding, params.slow)
            });
        job_lengths(
            ranged.entry.duration_ms,
            factor,
            self.jobs.values.job_ms(FOLLOW_THROUGH_JOB),
        )
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(RangedAttack {
    entry,
    min_range,
    max_range
});

#[cfg(test)]
mod tests {
    use super::*;

    fn archer() -> RangedAttack {
        RangedAttack {
            entry: AttackEntry {
                duration_ms: 2500,
                kind: 3,
                damage: Vec::new(),
            },
            min_range: 0.0,
            max_range: 14.0,
        }
    }

    #[test]
    fn the_range_test_is_a_window_on_the_centre_distance() {
        let a = archer();
        assert!(a.in_range(0.0, 0.6, 0.6));
        assert!(a.in_range(13.9, 0.6, 0.6));
        assert!(
            !a.in_range(14.0, 0.6, 0.6),
            "the greatest range is exclusive"
        );
        let near = RangedAttack {
            min_range: 3.0,
            ..archer()
        };
        assert!(!near.in_range(2.9, 0.6, 0.6));
        assert!(near.in_range(3.0, 0.6, 0.6));
    }

    #[test]
    fn the_greatest_range_is_raised_to_the_two_bodies_and_half_a_unit() {
        let short = RangedAttack {
            max_range: 1.0,
            ..archer()
        };
        assert_eq!(short.effective_max(1.6, 1.6), 3.7);
        assert!(short.in_range(3.6, 1.6, 1.6));
        assert!(!short.in_range(3.7, 1.6, 1.6));
        assert_eq!(archer().effective_max(0.6, 0.6), 14.0);
    }

    #[test]
    fn the_two_jobs_split_the_attack_duration_at_the_table_job() {
        // 2500 ms: draw 1500 ms = 15 ticks, follow-through 1000 ms = 10 ticks.
        assert_eq!(job_lengths(2500, 1.0, 1000), (15, 10));
        // A slower attack scales both: x2 doubles each.
        assert_eq!(job_lengths(2500, 2.0, 1000), (30, 20));
        // A duration under the table job's is one tick of drawing, not a wrapped number.
        assert_eq!(job_lengths(800, 1.0, 1000), (1, 10));
        // The load rounds the duration to 100 ms first.
        assert_eq!(job_lengths(2540, 1.0, 1000), (15, 10));
        assert_eq!(job_lengths(2550, 1.0, 1000), (16, 10));
    }

    #[test]
    fn the_ranged_kinds_are_3_4_and_10() {
        assert!(is_ranged_kind(3) && is_ranged_kind(4) && is_ranged_kind(10));
        assert!(!is_ranged_kind(1) && !is_ranged_kind(9));
    }
}
