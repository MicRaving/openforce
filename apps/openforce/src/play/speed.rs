// SPDX-License-Identifier: GPL-3.0-or-later
//! The player's game speed (ours, CORE-01-15): 0.5x to 3x, single player only.
//!
//! The speed changes how many fixed sim ticks fall into a real second and nothing else: the tick,
//! the order of the random numbers and the result are the same at every speed. What the drawing
//! times by the wall clock (the figures' clips, the water, the clouds, the rain, the cloth) is
//! given an offset that runs the same amount faster or slower; what belongs to the player's own
//! clock (menus, the pointer, camera scrolling, speech, music, movies, cutscenes, dialogs) stays
//! at 1x. The speed is not saved and starts at 1x with every game (a load or a map change builds
//! a new one).

use std::time::Duration;

/// The speeds the keys step through.
pub const STEPS: [f32; 6] = [0.5, 0.75, 1.0, 1.5, 2.0, 3.0];
/// 1x in [`STEPS`].
const NORMAL: usize = 2;
/// Above 1x, the longest the ticks of one frame may take before the rest of the due ticks is
/// dropped: the picture stays responsive on a PC that cannot keep up.
pub const TICK_TIME_BUDGET: Duration = Duration::from_millis(50);

/// The chosen speed of one game and the offset it has built up in the wall-clock animations.
#[derive(Clone, Copy, Debug)]
pub struct GameSpeed {
    index: usize,
    /// The network notice was said (once per game).
    explained_network: bool,
    /// Seconds the wall-clock animations are ahead of (negative: behind) the wall clock.
    offset: f64,
}

impl Default for GameSpeed {
    fn default() -> Self {
        Self {
            index: NORMAL,
            explained_network: false,
            offset: 0.0,
        }
    }
}

impl GameSpeed {
    /// The chosen speed.
    pub fn chosen(&self) -> f32 {
        STEPS.get(self.index).copied().unwrap_or(1.0)
    }

    /// The speed this frame runs at: the chosen one, or 1x while `held_at_normal` (a cutscene, a
    /// dialog, a cinematic).
    pub fn effective(&self, held_at_normal: bool) -> f32 {
        if held_at_normal {
            1.0
        } else {
            self.chosen()
        }
    }

    pub fn slower(&mut self) {
        self.index = self.index.saturating_sub(1);
    }

    pub fn faster(&mut self) {
        self.index = (self.index + 1).min(STEPS.len() - 1);
    }

    pub fn normal(&mut self) {
        self.index = NORMAL;
    }

    /// The network notice is due (once per game).
    pub fn explain_network(&mut self) -> bool {
        !std::mem::replace(&mut self.explained_network, true)
    }

    /// Move the animation offset on by `real` seconds at `rate`. At 1x it does not move, so a
    /// game that never changed its speed is exactly today's.
    pub fn advance_offset(&mut self, real: Duration, rate: f32) {
        self.offset += real.as_secs_f64() * f64::from(rate - 1.0);
    }

    pub fn offset(&self) -> f64 {
        self.offset
    }
}

/// The speed as it is written: `1.5x`.
pub fn label(speed: f32) -> String {
    format!("{speed}x")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_step_through_the_six_speeds_and_stop_at_the_ends() {
        let mut s = GameSpeed::default();
        assert_eq!(s.chosen(), 1.0);
        for _ in 0..9 {
            s.slower();
        }
        assert_eq!(s.chosen(), 0.5);
        let mut up = vec![s.chosen()];
        for _ in 0..9 {
            s.faster();
            if up.last() != Some(&s.chosen()) {
                up.push(s.chosen());
            }
        }
        assert_eq!(up, STEPS);
        s.normal();
        assert_eq!(s.chosen(), 1.0);
    }

    #[test]
    fn a_cutscene_holds_the_speed_at_one_and_the_choice_stays() {
        let mut s = GameSpeed::default();
        s.faster();
        s.faster();
        assert_eq!(s.effective(true), 1.0);
        assert_eq!(s.effective(false), 2.0);
    }

    #[test]
    fn the_offset_stays_zero_at_one_and_never_turns_the_animation_back() {
        let mut s = GameSpeed::default();
        s.advance_offset(Duration::from_secs(10), 1.0);
        assert_eq!(s.offset(), 0.0);
        s.advance_offset(Duration::from_secs(10), 3.0);
        assert_eq!(s.offset(), 20.0);
        // 0.5x: the animation clock (wall + offset) still runs forward.
        let before = 10.0 + s.offset();
        s.advance_offset(Duration::from_secs(1), 0.5);
        assert!(11.0 + s.offset() > before);
    }

    #[test]
    fn labels() {
        let all: Vec<String> = STEPS.iter().map(|s| label(*s)).collect();
        assert_eq!(all, ["0.5x", "0.75x", "1x", "1.5x", "2x", "3x"]);
    }
}
