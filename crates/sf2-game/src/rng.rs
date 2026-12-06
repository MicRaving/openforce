// SPDX-License-Identifier: GPL-3.0-or-later
//! The world's one random stream (`SF2-WORLD-RNG`).
//!
//! Three 16-bit words. `src: 0x005E3220 [decomp]` is the single draw function: it mixes the words,
//! and when the caller's bound is not `0xFFFF` it replaces the first word with
//! `((bound + 1) * word) >> 16`, so a draw is inclusive `0..=bound`. The update rule below is that
//! function's, read in full; what is **not** known is the state the engine starts a game from (the
//! start words are set where the session is created, not in the draw), so [`Rng::stand_in`] is a
//! stated stand-in and every caller seeds explicitly through [`Rng::from_words`].

/// The generator state: `a` is the output word, `b` and `c` are the two feedback words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rng {
    a: u16,
    b: u16,
    c: u16,
}

impl Rng {
    /// A stream at an explicit state.
    #[must_use]
    pub const fn from_words(a: u16, b: u16, c: u16) -> Self {
        Self { a, b, c }
    }

    /// The state used until the engine's start state is found (**open**, `SF2-WORLD-RNG`): the same
    /// three words SF1's stream starts from. Nothing in the rules depends on it; a replay against
    /// the original must overwrite it with the traced words.
    #[must_use]
    pub const fn stand_in() -> Self {
        Self::from_words(0xAB2D, 0xAF15, 0xB2FD)
    }

    /// The three words, in `(a, b, c)` order.
    #[must_use]
    pub const fn words(&self) -> (u16, u16, u16) {
        (self.a, self.b, self.c)
    }

    /// One draw in `0..=max` (inclusive: `max + 1` outcomes). `max == u16::MAX` returns the
    /// unscaled word and leaves it unscaled.
    pub fn draw(&mut self, max: u16) -> u16 {
        // The step: a' = (a + b) ^ c; c' = rotr(c + b, 1); b' = rotr(b ^ (c + b), 1).
        let sum = self.c.wrapping_add(self.b);
        self.a = self.a.wrapping_add(self.b) ^ self.c;
        self.b = (self.b ^ sum).rotate_right(1);
        self.c = sum.rotate_right(1);
        if max != u16::MAX {
            let scaled = (u32::from(max) + 1) * u32::from(self.a);
            self.a = (scaled >> 16) as u16;
        }
        self.a
    }
}

impl Default for Rng {
    fn default() -> Self {
        Self::stand_in()
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Rng { a, b, c });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draw_stays_inside_its_inclusive_bound() {
        let mut rng = Rng::from_words(1, 2, 3);
        let mut seen = [false; 6];
        for _ in 0..2000 {
            let value = rng.draw(5);
            assert!(value <= 5);
            if let Some(slot) = seen.get_mut(usize::from(value)) {
                *slot = true;
            }
        }
        assert!(seen.iter().all(|hit| *hit), "0..=5 are all reachable");
    }

    #[test]
    fn the_same_words_give_the_same_sequence() {
        let mut one = Rng::stand_in();
        let mut two = Rng::stand_in();
        for bound in [0u16, 1, 99, 0xFFFF, 7, 300] {
            assert_eq!(one.draw(bound), two.draw(bound));
        }
        assert_eq!(one, two);
    }

    #[test]
    fn the_step_matches_a_hand_computation() {
        // a=1 b=2 c=3: sum = 5; a' = (1+2)^3 = 0; b' = rotr(2^5 = 7) = 0x8003; c' = rotr(5) = 0x8002.
        let mut rng = Rng::from_words(1, 2, 3);
        assert_eq!(rng.draw(u16::MAX), 0);
        assert_eq!(rng.words(), (0, 0x8003, 0x8002));
    }

    #[test]
    fn a_zero_bound_always_draws_zero() {
        let mut rng = Rng::stand_in();
        for _ in 0..50 {
            assert_eq!(rng.draw(0), 0);
        }
    }
}
