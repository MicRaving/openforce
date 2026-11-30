// SPDX-License-Identifier: GPL-3.0-or-later
//! The simulation's tuning values (round 47, second pass): the rules a mod may change and a trace,
//! save or replay must reproduce.
//!
//! # Why a struct and not globals
//!
//! A rule changes what the simulation does, so it is part of the world's definition: a replay that
//! names the same mods must fight the same fight. This crate is layer 3 and `sf-mod` is layer 6, so
//! the **application** resolves the tuning layers and hands the result to the world once, at
//! creation ([`World::apply_tuning`](crate::World::apply_tuning)). The world then reads `self.rules`;
//! nothing here reads a global, a file or the environment, and a test that builds a world with
//! [`Rules::default`] gets exactly the values this build shipped with.
//!
//! # Where the values come from
//!
//! [`Rules::from_config`] reads the `Scope::Rules` keys of the resolved config. The resolver already
//! refuses a rules key from the player's own file (`docs/MODS.md` 6.2), so the caller passes the
//! mod-only resolution. Every field's default is the constant the code held before the key existed.
//!
//! # The hash
//!
//! [`Rules::hash`] folds every field in a fixed order. A save records it (with the mod ids) and a
//! load compares it: the same save with a different rule set is reported, not silently played on.

use sf_config::{self as cfg, campaign, combat, fog, loot, rts, sim, Config};

/// The simulation's tunable rules. `Default` is the shipped build.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    /// The battle search's radius, cells.
    pub candidate_radius: u32,
    /// The heuristic distance a chase gives up at.
    pub chase_limit: u32,
    /// The aggro value at which a figure counts as engaged.
    pub engaged_aggro: u16,
    /// The aggro a figure is set to when struck.
    pub provoked_aggro: u16,
    /// How close the avatar must stand to talk to a scripted object, cells.
    pub talk_reach: u32,
    /// The ticks between reaching a talk target and the dialog opening.
    pub dialog_delay: u64,
    /// The engine's cast-windup constant, ticks.
    pub cast_windup_constant: u32,
    /// Missile flight time = distance x numerator / denominator, ticks.
    pub missile_flight_numerator: u32,
    /// The divisor of [`Rules::missile_flight_numerator`].
    pub missile_flight_denominator: u32,
    /// The distance from which a manual attack uses the shot.
    pub shoot_from: u16,
    /// How far a frightened creature looks for what scares it, cells.
    pub flee_view: u32,
    /// How far a fleeing creature is nudged, cells.
    pub flee_nudge: u16,
    /// The ticks between a corpse's loot flag and its drop roll.
    pub loot_flag_delay: u64,
    /// The most items one drop roll keeps.
    pub max_drop_items: usize,
    /// How close the hero must stand to loot, cells.
    pub loot_reach: u32,
    /// How far around a bindstone a standing place is searched, cells.
    pub bind_search_radius: u16,
    /// The ticks between a dead hero's respawn heartbeats.
    pub respawn_heartbeat_ticks: u64,
    /// The ticks before explored ground dims one step.
    pub decay_period_ticks: u32,
    /// The work a gathering stroke must accumulate.
    pub work_needed: u16,
    /// How close the avatar must stand to claim a monument, cells.
    pub claim_range: u16,
    /// The ticks between a monument's power regeneration steps.
    pub power_regen_period: u64,
    /// The ticks a monument's summon slot takes.
    pub slot_timer: u16,
    /// The food one regen pulse costs.
    pub food_per_pulse: u32,
    /// The ticks between two sight updates of one figure.
    pub sight_stride: u64,
    /// The ticks a blocked figure waits before trying another way.
    pub collision_wait_ticks: u16,
    /// The ticks between the computer player's decisions.
    pub ai_period: u64,
    /// A computer player knows the enemy through the fog (the engine's global influence layer,
    /// AI-01-17b) instead of its own sight (`Game.AiKnowledge` = faithful). False is fair.
    pub ai_knowledge: bool,
    /// A friendly aura also reaches the figures the caster's side regards as friends, not only
    /// its owner's (the AllyAuras mod; `sim.allied_auras`, `Game.AlliedAuras`). False is the
    /// engine's owner-only pick (0x0072FD40).
    pub allied_auras: bool,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules {
            candidate_radius: 35,
            chase_limit: 40,
            engaged_aggro: 10_000,
            provoked_aggro: 12_000,
            talk_reach: 3,
            dialog_delay: 3,
            cast_windup_constant: 6,
            missile_flight_numerator: 1400,
            missile_flight_denominator: 3000,
            shoot_from: 2,
            flee_view: 20,
            flee_nudge: 2,
            loot_flag_delay: 2,
            max_drop_items: 6,
            loot_reach: 3,
            bind_search_radius: 10,
            respawn_heartbeat_ticks: 200,
            decay_period_ticks: 60,
            work_needed: 1000,
            claim_range: 10,
            power_regen_period: 60,
            slot_timer: 60,
            food_per_pulse: 0x1C71,
            sight_stride: 16,
            collision_wait_ticks: 4,
            ai_period: 10,
            ai_knowledge: false,
            allied_auras: false,
        }
    }
}

impl Rules {
    /// The rules the resolved config names (the defaults for anything it does not).
    pub fn from_config(config: &Config) -> Rules {
        let d = Rules::default();
        Rules {
            candidate_radius: u32_of(config, combat::CANDIDATE_RADIUS, d.candidate_radius),
            chase_limit: u32_of(config, combat::CHASE_LIMIT, d.chase_limit),
            engaged_aggro: u16_of(config, combat::ENGAGED_AGGRO, d.engaged_aggro),
            provoked_aggro: u16_of(config, combat::PROVOKED_AGGRO, d.provoked_aggro),
            talk_reach: u32_of(config, combat::TALK_REACH, d.talk_reach),
            dialog_delay: u64_of(config, combat::DIALOG_DELAY, d.dialog_delay),
            cast_windup_constant: u32_of(
                config,
                combat::CAST_WINDUP_CONSTANT,
                d.cast_windup_constant,
            ),
            missile_flight_numerator: u32_of(
                config,
                combat::FLIGHT_NUMERATOR,
                d.missile_flight_numerator,
            ),
            missile_flight_denominator: u32_of(
                config,
                combat::FLIGHT_DENOMINATOR,
                d.missile_flight_denominator,
            )
            .max(1),
            shoot_from: u16_of(config, combat::SHOOT_FROM, d.shoot_from),
            flee_view: u32_of(config, combat::FLEE_VIEW, d.flee_view),
            flee_nudge: u16_of(config, combat::FLEE_NUDGE, d.flee_nudge),
            loot_flag_delay: u64_of(config, loot::LOOT_FLAG_DELAY, d.loot_flag_delay),
            max_drop_items: usize_of(config, loot::MAX_DROP_ITEMS, d.max_drop_items),
            loot_reach: u32_of(config, loot::LOOT_REACH, d.loot_reach),
            bind_search_radius: u16_of(config, campaign::BIND_SEARCH_RADIUS, d.bind_search_radius),
            respawn_heartbeat_ticks: u64_of(
                config,
                campaign::RESPAWN_HEARTBEAT_TICKS,
                d.respawn_heartbeat_ticks,
            )
            .max(1),
            decay_period_ticks: u32_of(config, fog::DECAY_PERIOD_TICKS, d.decay_period_ticks)
                .max(1),
            work_needed: u16_of(config, rts::WORK_NEEDED, d.work_needed).max(1),
            claim_range: u16_of(config, rts::CLAIM_RANGE, d.claim_range),
            power_regen_period: u64_of(config, rts::POWER_REGEN_PERIOD, d.power_regen_period)
                .max(1),
            slot_timer: u16_of(config, rts::SLOT_TIMER, d.slot_timer),
            food_per_pulse: u32_of(config, sim::FOOD_PER_PULSE, d.food_per_pulse),
            sight_stride: u64_of(config, sim::SIGHT_STRIDE, d.sight_stride).max(1),
            collision_wait_ticks: u16_of(config, sim::WAIT_TICKS, d.collision_wait_ticks),
            ai_period: u64_of(config, sim::AI_PERIOD, d.ai_period).max(1),
            ai_knowledge: config.int(sim::AI_KNOWLEDGE) != 0,
            allied_auras: config.int(sim::ALLIED_AURAS) != 0,
        }
    }

    /// Whether these are the shipped rules (a save then needs no rules record; `docs/MODS.md` 6.5).
    pub fn is_default(&self) -> bool {
        *self == Rules::default()
    }

    /// A hash of every rule, in a fixed order: the value a save records and a load compares.
    pub fn hash(&self) -> u64 {
        let mut bytes = Vec::with_capacity(4 * 12 + 8 * 8 + 2 * 12);
        for v in [
            self.candidate_radius,
            self.chase_limit,
            self.talk_reach,
            self.cast_windup_constant,
            self.missile_flight_numerator,
            self.missile_flight_denominator,
            self.flee_view,
            self.loot_reach,
            self.decay_period_ticks,
            self.food_per_pulse,
        ] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        for v in [
            self.engaged_aggro,
            self.provoked_aggro,
            self.shoot_from,
            self.flee_nudge,
            self.bind_search_radius,
            self.work_needed,
            self.claim_range,
            self.slot_timer,
            self.collision_wait_ticks,
        ] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        for v in [
            self.dialog_delay,
            self.loot_flag_delay,
            self.respawn_heartbeat_ticks,
            self.power_regen_period,
            self.sight_stride,
            self.ai_period,
        ] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes.extend_from_slice(
            &u64::try_from(self.max_drop_items)
                .unwrap_or(u64::MAX)
                .to_le_bytes(),
        );
        bytes.push(u8::from(self.ai_knowledge));
        // Only while it is on: an off rule set keeps the hash it had before the switch existed,
        // so a save made with mod rules (or by an earlier build) does not report a spurious
        // mismatch; a save made with the rule on is a different rule set and says so.
        if self.allied_auras {
            bytes.push(1);
        }
        fnv1a64(&bytes)
    }
}

fn u16_of(config: &Config, key: cfg::Key, fallback: u16) -> u16 {
    u16::try_from(config.int(key)).unwrap_or(fallback)
}

fn u32_of(config: &Config, key: cfg::Key, fallback: u32) -> u32 {
    u32::try_from(config.int(key)).unwrap_or(fallback)
}

fn u64_of(config: &Config, key: cfg::Key, fallback: u64) -> u64 {
    u64::try_from(config.int(key)).unwrap_or(fallback)
}

fn usize_of(config: &Config, key: cfg::Key, fallback: usize) -> usize {
    usize::try_from(config.int(key)).unwrap_or(fallback)
}

/// FNV-1a, the hash this crate's `World::state_hash` folds with: a rule set's identity, not a
/// general-purpose digest.
fn fnv1a64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = OFFSET_BASIS;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(PRIME);
    }
    h
}
