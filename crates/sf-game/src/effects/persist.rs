// SPDX-License-Identifier: GPL-3.0-or-later
//! What a save needs from the effect records that their fields keep private (SAVE-01-R9): the
//! record numbers (a lasting spell's slot names its glow by number) and putting a saved set back.

use super::{VisualEffect, VisualEffects};

impl VisualEffects {
    /// The number the next record would be given minus one: the highest number handed out.
    pub fn last_number(&self) -> u32 {
        self.next
    }

    /// Replace the records with a saved set, each under the number it had, and the counter with
    /// the saved one (raised to the highest number given, so a new record never reuses one).
    pub fn restore(&mut self, records: Vec<(u32, VisualEffect)>, last_number: u32) {
        let highest = records.iter().map(|(k, _)| *k).max().unwrap_or(0);
        self.records = records.into_iter().collect();
        self.next = last_number.max(highest);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{EffectAt, VisualEffect};
    use super::*;

    #[test]
    fn restored_records_keep_their_numbers_and_the_counter_moves_past_them() {
        let rec = VisualEffect {
            kind: 1,
            line: 2,
            spell: 3,
            slot: 0,
            source: EffectAt::Nothing,
            target: EffectAt::Figure(4),
            start: 10,
            length: 20,
            stopped: None,
        };
        let mut set = VisualEffects::default();
        set.restore(vec![(5, rec), (9, rec)], 3);
        assert_eq!(set.len(), 2);
        assert_eq!(set.last_number(), 9);
        assert_eq!(set.add(rec), 10, "a new record never reuses a number");
    }
}
