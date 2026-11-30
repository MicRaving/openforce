// SPDX-License-Identifier: GPL-3.0-or-later
//! Painted features the fit needs more exactly than FACE-01's finder gives them
//! (`FACE-02-02` step 1). FACE-01 found the eye as a dark spot; on a head with heavy painted
//! brows that spot can be the brow, and the template's eye opening then sits above the painted
//! eye. Here the painted eye is found by what only an eye has: a **bright** sclera beside a
//! **dark** iris and lashes, in a small window.
//!
//! The head is sampled by casting rays along the face's forward axis onto the host's smooth
//! surface over a window around FACE-01's guess, reading the texture's luminance; the eye is
//! where a window holds both much brighter and much darker paint than the skin around it.

use sf_face::v3::{self, V3};

use crate::host::{Host, Image};
use crate::surface::TriGrid;

/// A refined painted eye.
#[derive(Clone, Copy, Debug)]
pub struct Eye {
    pub position: V3,
    /// How far it moved from FACE-01's guess, head widths.
    pub shift: f32,
    /// The score of the best window over the median score of the search area (higher is
    /// surer; ours: below 2 the guess is kept).
    pub confidence: f32,
}

/// Search window half-sizes and step, head widths (ours: an eye is ~0.2 head widths wide; its
/// centre is searched 0.12 across and 0.13 up and down from the guess - FACE-01 put the bearded
/// NPC's eye on its brow, 0.1 above the paint - plus the score window around that).
const ACROSS: f32 = 0.12;
const UPDOWN: f32 = 0.13;
const STEP: f32 = 0.004;
/// The score window's half-size, head widths (about the iris radius plus the sclera).
const WINDOW: f32 = 0.028;

fn luminance(image: &Image, uv: [f32; 2]) -> f32 {
    let c = image.sample_bilinear(uv[0], uv[1]);
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// Find the painted eye near `guess`. `None` without a texture or a hit.
pub fn refine_eye(host: &Host, grid: &TriGrid, guess: V3) -> Option<Eye> {
    let image = host.texture.as_ref()?;
    let hw = host.rig.head_width.max(1e-3);
    let f = &host.rig.frame;
    let fwd = v3::normalize(f.forward);
    let up = v3::normalize(v3::sub(f.up, v3::scale(fwd, v3::dot(f.up, fwd))));
    let side = v3::cross(up, fwd);
    let (across, updown) = (ACROSS + WINDOW, UPDOWN + WINDOW);
    let nx = (2.0 * across / STEP) as i32 + 1;
    let ny = (2.0 * updown / STEP) as i32 + 1;
    let mut lum = vec![f32::NAN; (nx * ny) as usize];
    let mut pos = vec![[0.0f32; 3]; (nx * ny) as usize];
    for j in 0..ny {
        for i in 0..nx {
            let p = v3::add(
                v3::add(guess, v3::scale(side, (i as f32 * STEP - across) * hw)),
                v3::scale(up, (updown - j as f32 * STEP) * hw),
            );
            if let Some(h) = grid.ray(p, fwd, 0.25 * hw) {
                let k = (j * nx + i) as usize;
                lum[k] = luminance(image, host.fit.uv_at(h.triangle, h.bary));
                pos[k] = h.point;
            }
        }
    }
    let mut sorted: Vec<f32> = lum.iter().copied().filter(|l| l.is_finite()).collect();
    if sorted.len() < 16 {
        return None;
    }
    sorted.sort_by(f32::total_cmp);
    let skin = sorted[sorted.len() / 2];
    let r = (WINDOW / STEP) as i32;
    let mut scores = Vec::new();
    let mut best = (f32::MIN, 0usize);
    for j in r..ny - r {
        for i in r..nx - r {
            let (mut hi, mut lo) = (f32::MIN, f32::MAX);
            for dj in -r..=r {
                for di in -r..=r {
                    let l = lum[((j + dj) * nx + i + di) as usize];
                    if l.is_finite() {
                        hi = hi.max(l);
                        lo = lo.min(l);
                    }
                }
            }
            // Both brighter and darker than the skin; a weak pull toward the guess (ours).
            let d =
                ((i as f32 * STEP - across).powi(2) + (j as f32 * STEP - updown).powi(2)).sqrt();
            let s = (hi - skin).max(0.0) * (skin - lo).max(0.0) * (1.0 - 0.8 * d);
            scores.push(s);
            if s > best.0 {
                best = (s, (j * nx + i) as usize);
            }
        }
    }
    scores.sort_by(f32::total_cmp);
    let median = scores
        .get(scores.len() / 2)
        .copied()
        .unwrap_or(0.0)
        .max(1e-6);
    let confidence = best.0 / median;
    let position = pos[best.1];
    let shift = v3::len(v3::sub(position, guess)) / hw;
    Some(Eye {
        position,
        shift,
        confidence,
    })
}
