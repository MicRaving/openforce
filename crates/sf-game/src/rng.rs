// SPDX-License-Identifier: GPL-3.0-or-later
//! The world's one random stream (CORE-01-11).
//!
//! Three 16-bit words, a fixed start state and no time seeding: every new game draws the same
//! sequence, and a save restores the three words. Everything in the simulation that draws goes
//! through this stream, so the order of draws within a tick is part of the rules.

/// The engine's generator state (`a`, `b`, `c`). `Copy` on purpose: saving and restoring the
/// stream is copying three words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GameRng {
    a: u16,
    b: u16,
    c: u16,
}

impl Default for GameRng {
    fn default() -> Self {
        Self::new_game()
    }
}

impl GameRng {
    /// The state every new game starts from.
    pub const fn new_game() -> Self {
        Self {
            a: 0xAB2D,
            b: 0xAF15,
            c: 0xB2FD,
        }
    }

    /// A stream at a saved state (the three words of save chunk `0x09`, CORE-01-05).
    pub const fn from_words(a: u16, b: u16, c: u16) -> Self {
        Self { a, b, c }
    }

    pub const fn words(&self) -> (u16, u16, u16) {
        (self.a, self.b, self.c)
    }

    /// One draw in `0..=bound` (inclusive: `bound + 1` outcomes).
    ///
    /// The scaled result replaces `a`, so the next draw feeds on it. `bound == u16::MAX` returns
    /// the unscaled word and leaves `a` unscaled.
    pub fn draw(&mut self, bound: u16) -> u16 {
        self.a = self.a.wrapping_add(self.b) ^ self.c;
        let t = self.c.wrapping_add(self.b);
        let u = self.b ^ t;
        self.b = u.rotate_right(1);
        self.c = t.rotate_right(1);
        if bound == u16::MAX {
            return self.a;
        }
        // (bound + 1) * a < 2^32, and the shifted product is at most `bound`.
        let scaled = ((u32::from(bound) + 1) * u32::from(self.a)) >> 16;
        self.a = scaled as u16;
        self.a
    }

    /// A direction (octant) pick: `draw(u16::MAX) & 7`.
    pub fn octant(&mut self) -> u8 {
        (self.draw(u16::MAX) & 7) as u8
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// T-001: 333 draws from the start state put (b, c) at the state recorded after tick 1.
    #[test]
    fn the_stream_reaches_the_traced_state_of_tick_1() {
        let mut rng = GameRng::new_game();
        for _ in 0..333 {
            rng.draw(100);
        }
        let (_, b, c) = rng.words();
        assert_eq!((b, c), (62228, 27181));
    }

    /// (b, c) do not depend on the bound; only `a` does.
    #[test]
    fn b_and_c_ignore_the_bound() {
        let (mut x, mut y) = (GameRng::new_game(), GameRng::new_game());
        for i in 0..50u16 {
            x.draw(i);
            y.draw(u16::MAX);
        }
        assert_eq!((x.b, x.c), (y.b, y.c));
    }

    /// One `Random(100)` from the traced tick-1 state, with the write-back.
    #[test]
    fn a_scaled_draw_writes_its_result_back_into_a() {
        let mut rng = GameRng::from_words(93, 62228, 27181);
        let r = rng.draw(100);
        let expected = ((101u32 * u32::from(93u16.wrapping_add(62228) ^ 27181)) >> 16) as u16;
        assert_eq!(r, expected);
        assert_eq!(rng.words().0, expected);
        assert!(r <= 100);
    }
}
