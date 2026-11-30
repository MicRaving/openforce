// SPDX-License-Identifier: GPL-3.0-or-later
//! Runtime face pose (FACE-01-07): what the renderer asks once per frame for a figure with a
//! face rig. Speech comes from the line's [`LipTrack`] (or nothing), blinks and a resting mouth
//! are added on top. Stateless: the pose is a pure function of the clip time, the wall time and
//! the figure's seed, so it needs no per-figure update and never touches the simulation.
//!
//! A version 3 track carries no articulation channels of its own (FACE-02-04); its six shapes are
//! made from the segment classes by [`crate::synth::coarse_pose`], so FACE-01's renderer keeps
//! working until the insert renderer (FACE-02-03) takes over. The full shape set lives in
//! [`crate::synth`].

use crate::shapes::Shape;
use crate::track::{Channel, LipTrack};

/// What a face looks like this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FacePose {
    /// Morph weights indexed by [`Shape`].
    pub shapes: [f32; 6],
    /// Opening of the painted mouth overlay (0..1).
    pub mouth_open: f32,
    /// Eyelid closure, left and right (0..1).
    pub blink: [f32; 2],
}

/// Blink timing: one blink in each slot of this length, at a seeded offset (ours: people blink
/// every 2-6 s).
pub const BLINK_SLOT: f32 = 4.0;
/// A blink lasts this long (ours: 100-150 ms down and up).
pub const BLINK_SECONDS: f32 = 0.16;
/// Speech fades in and out over this long at the ends of the line.
pub const EDGE_SECONDS: f32 = 0.06;

fn hash(seed: u32, slot: i64) -> u32 {
    let mut h = seed ^ 0x9e37_79b9;
    for b in slot.to_le_bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h ^ (h >> 15)
}

/// The closure of a blink at wall time `now` for figure `seed`.
pub fn blink_at(now: f32, seed: u32) -> f32 {
    let slot = (now / BLINK_SLOT).floor() as i64;
    let mut best = 0.0f32;
    // The previous slot's blink may still be closing at the start of this one.
    for s in [slot - 1, slot] {
        let h = hash(seed, s);
        let offset = (h % 1000) as f32 / 1000.0 * (BLINK_SLOT - BLINK_SECONDS);
        let start = s as f32 * BLINK_SLOT + offset;
        let t = (now - start) / BLINK_SECONDS;
        if (0.0..1.0).contains(&t) {
            // Fast down, slower up.
            let v = if t < 0.4 {
                t / 0.4
            } else {
                1.0 - (t - 0.4) / 0.6
            };
            best = best.max(v);
        }
        // One slot in five carries a double blink.
        if h.is_multiple_of(5) {
            let t2 = (now - start - BLINK_SECONDS * 1.3) / BLINK_SECONDS;
            if (0.0..1.0).contains(&t2) {
                let v = if t2 < 0.4 {
                    t2 / 0.4
                } else {
                    1.0 - (t2 - 0.4) / 0.6
                };
                best = best.max(v);
            }
        }
    }
    best.clamp(0.0, 1.0)
}

/// The pose at wall time `now` for a figure speaking `track` since `speech_start` (or silent
/// with `None`). `strength` scales the speech (the setting, distance fade).
pub fn pose(track: Option<(&LipTrack, f32)>, now: f32, seed: u32, strength: f32) -> FacePose {
    let mut p = FacePose::default();
    if let Some((tr, start)) = track {
        let t = now - start;
        let len = tr.seconds();
        if t >= 0.0 && t <= len {
            let edge = (t / EDGE_SECONDS)
                .min((len - t) / EDGE_SECONDS)
                .clamp(0.0, 1.0);
            let k = edge * strength.clamp(0.0, 1.0);
            if tr.is_v3() {
                // A v3 track stores prosody only: the six shapes come from its classes.
                for (w, v) in p.shapes.iter_mut().zip(crate::synth::coarse_pose(tr, t)) {
                    *w = v * k;
                }
            } else {
                for s in Shape::ALL {
                    if let Some(w) = p.shapes.get_mut(s as usize) {
                        *w = tr.sample(s.channel(), t) * k;
                    }
                }
                // Brows follow emphasis only gently.
                if let Some(w) = p.shapes.get_mut(Shape::BrowUp as usize) {
                    *w *= 0.6;
                }
            }
            p.mouth_open = tr.sample(Channel::JawOpen, t) * k;
        }
    }
    let b = blink_at(now, seed);
    p.blink = [b, b];
    p
}
