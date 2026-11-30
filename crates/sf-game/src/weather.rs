// SPDX-License-Identifier: GPL-3.0-or-later
//! The weather scheduler (RENDER-03-19): the sim-side dice the original game rolls for its
//! weather. The scheduler lives in the game world, is saved (chunk `0x2B`), and draws one
//! `Random(100)` every tick (CORE-01-07 stage 9, [`World::weather_roll`](crate::world::World)).
//!
//! The roll function `0x006ACCF0` (called by the atmosphere's update `0x008791B0`) polls the
//! scheduler: before the next roll step it reports "no change"; at or after it, the roll byte is
//! subtracted against the map's roulette weights in order, the slot whose weight catches the
//! remainder wins, and the residue (the remainder inside that slot's band) names the next roll
//! step. The blend from the last roll runs `steps / 300` — a 30 s linear ramp.

/// The scheduler's spacing bounds (0x006ACE40): the hold between rolls is 90..210 s.
pub const MIN_SPACING: u32 = 600;
pub const MAX_SPACING: u32 = 1800;
/// The roll's base offset and the ramp length (0x006ACCF0): the next roll step is
/// `now + 300 + min + (max - min) * residue / 100`, and the blend runs 300 ticks (30 s).
pub const ROLL_BASE: u32 = 300;
pub const RAMP_STEPS: u32 = 300;
/// The slot value before the first roll ("no weather yet", 0xFF).
pub const NO_SLOT: u8 = 0xFF;

/// The weather scheduler's step words and the map's roulette, everything the sim owns of the
/// weather apart from the per-tick roll byte itself ([`World::weather_roll`](crate::world::World),
/// the stage-9 draw). The roll byte is kept separate because it is redrawn every tick and is the
/// value the save stores.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeatherScheduler {
    /// The tick of the last roll (chunk `0x2B` word 0).
    pub last_roll_step: u32,
    /// The tick of the next roll (chunk `0x2B` word 1). 0 rolls at the first tick.
    pub next_roll_step: u32,
    /// The minimum hold spacing (chunk `0x2B` word 2; 600).
    pub min_spacing: u32,
    /// The maximum hold spacing (chunk `0x2B` word 3; 1800).
    pub max_spacing: u32,
    /// The slot the last roll named, or [`NO_SLOT`] before the first.
    pub slot: u8,
    /// The map's weather roulette (chunk `0x2C` weights; empty until the app sets it, and empty
    /// leaves the pick at slot 0).
    pub roulette: Vec<u8>,
}

impl Default for WeatherScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl WeatherScheduler {
    /// A fresh scheduler, as the engine's constructor leaves it (0x006ACE40): no roll yet, the
    /// shipped spacing, no slot. `next_roll_step == 0`, so the first tick rolls at once.
    pub fn new() -> Self {
        Self {
            last_roll_step: 0,
            next_roll_step: 0,
            min_spacing: MIN_SPACING,
            max_spacing: MAX_SPACING,
            slot: NO_SLOT,
            roulette: Vec::new(),
        }
    }

    /// The ramp share (0..=1) at `tick`: how far the blend from the last roll has run, the
    /// engine's `steps since the roll / 300`. 1 once the 30 s ramp is done.
    pub fn ramp(&self, tick: u32) -> f32 {
        let steps = tick.saturating_sub(self.last_roll_step);
        (steps as f32 / RAMP_STEPS as f32).min(1.0)
    }

    /// Poll the scheduler at `tick` with the roll byte just drawn (0x006ACCF0). Before the next
    /// roll step nothing changes and the current slot stands. At or after it the roll byte is
    /// consumed against the roulette: the first slot whose weight catches the remainder wins, and
    /// the residue names the next roll step `tick + 300 + min + (max - min) * residue / 100`.
    /// Returns whether a roll happened.
    pub fn step(&mut self, tick: u32, roll: u8) -> bool {
        if tick < self.next_roll_step {
            return false;
        }
        let (slot, residue) = pick(&self.roulette, roll);
        self.slot = slot;
        self.last_roll_step = tick;
        let span = self.max_spacing.saturating_sub(self.min_spacing);
        self.next_roll_step = tick
            .wrapping_add(ROLL_BASE)
            .wrapping_add(self.min_spacing)
            .wrapping_add(span * u32::from(residue) / 100);
        true
    }
}

/// The roulette wheel (0x006ACCF0's loop): the first slot whose weight is `>=` the remaining
/// roll byte wins and the remainder is the residue. A roll no weight catches falls through to
/// slot 0 (the engine initialises the result to zero). Returns `(slot, residue)`.
fn pick(roulette: &[u8], roll: u8) -> (u8, u8) {
    let mut remaining = roll;
    let mut index = 0u32;
    for &weight in roulette {
        if remaining <= weight {
            return (index as u8, remaining);
        }
        remaining = remaining.wrapping_sub(weight);
        index += 1;
    }
    ((index >> 8) as u8, remaining)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_scheduler_rolls_on_the_first_tick() {
        let mut s = WeatherScheduler::new();
        assert_eq!(s.next_roll_step, 0);
        assert_eq!(s.slot, NO_SLOT);
        assert!(s.step(1, 50));
        assert_eq!(s.last_roll_step, 1);
        assert!(s.next_roll_step > 1);
    }

    #[test]
    fn before_the_next_step_the_slot_holds() {
        let mut s = WeatherScheduler::new();
        s.roulette = vec![100];
        assert!(s.step(1, 50));
        let slot = s.slot;
        let next = s.next_roll_step;
        assert!(!s.step(next - 1, 0));
        assert_eq!(s.slot, slot);
    }

    #[test]
    fn the_hold_is_between_90_and_210_seconds() {
        // A residue of 0 gives 300 + 600 + 0 = 900 ticks (90 s); a residue of 100 gives
        // 300 + 600 + 1200 = 2100 ticks (210 s).
        let mut lo = WeatherScheduler::new();
        lo.roulette = vec![100];
        assert!(lo.step(1, 0)); // roll 0: slot 0, residue 0
        assert_eq!(lo.next_roll_step, 1 + 300 + 600);
        let mut hi = WeatherScheduler::new();
        hi.roulette = vec![100];
        assert!(hi.step(1, 100)); // roll 100: slot 0, residue 100
        assert_eq!(hi.next_roll_step, 1 + 300 + 600 + 1200 * 100 / 100);
    }

    #[test]
    fn the_roulette_picks_the_slot_whose_weight_catches_the_remainder() {
        // The Rift's [0,0,0,70,30]: a roll of 0 catches slot 0 by the engine's `roll <= weight`
        // edge (a zero-weight slot still catches a zero roll, as `sf_map::ByteList::pick`); a
        // roll of 1..70 catches slot 3, 71..100 catches slot 4.
        let roulette = vec![0, 0, 0, 70, 30];
        assert_eq!(pick(&roulette, 0), (0, 0));
        assert_eq!(pick(&roulette, 1), (3, 1));
        assert_eq!(pick(&roulette, 70), (3, 70));
        assert_eq!(pick(&roulette, 71), (4, 1));
        assert_eq!(pick(&roulette, 100), (4, 30));
    }

    #[test]
    fn a_zero_weight_slot_still_catches_a_zero_roll() {
        // The engine's `roll <= weight` edge: slot 0 with weight 0 catches a roll of 0.
        assert_eq!(pick(&[0, 100], 0), (0, 0));
        assert_eq!(pick(&[0, 100], 1), (1, 1));
    }

    #[test]
    fn the_ramp_runs_30_seconds_linear() {
        let mut s = WeatherScheduler::new();
        s.roulette = vec![100];
        s.step(10, 0);
        assert_eq!(s.ramp(10), 0.0);
        assert_eq!(s.ramp(160), 0.5);
        assert_eq!(s.ramp(310), 1.0);
        assert_eq!(s.ramp(999), 1.0);
    }
}
