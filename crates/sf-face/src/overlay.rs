// SPDX-License-Identifier: GPL-3.0-or-later
//! Texture-space overlays (FACE-01-06): the shipped heads have no mouth opening and no eyelids,
//! only paint. When the jaw drops, the triangles across the painted lip line stretch; the face
//! shader paints the mouth's dark inside over a lens around that line in UV space. A blink paints
//! the skin colour over the eye from the top. This module is the reference the WGSL face shader
//! follows (same formulas) and what the CPU preview uses.

use crate::rig::Overlays;
use crate::v3::smoothstep;

/// The inside of the mouth at `uv` for an opening `open` (0..1): `(rgb, alpha)` or `None`.
pub fn mouth(ov: &Overlays, uv: [f32; 2], open: f32) -> Option<([f32; 3], f32)> {
    if open <= 0.01 {
        return None;
    }
    let (a, b) = mouth_coords(ov, uv)?;
    if a.abs() >= 1.0 {
        return None;
    }
    // The lens is deeper below the line (the lower lip drops with the jaw).
    let shape = 1.0 - a * a;
    let lower = 1.5 * open * shape;
    let upper = 0.45 * open * shape;
    if b > lower || b < -upper {
        return None;
    }
    let edge = (lower - b).min(b + upper) / (0.25 * (lower + upper)).max(1e-4);
    // The corners fade out (WP-F6): the stretched triangles at a mouth corner would otherwise
    // show the lens as a thin dark spike outside the lips.
    let corner = 1.0 - smoothstep(0.7, 0.95, a.abs());
    let alpha = edge.clamp(0.0, 1.0) * (open * 4.0).clamp(0.0, 1.0) * corner;
    let dark = [
        ov.lip_colour[0] * 0.22,
        ov.lip_colour[1] * 0.12,
        ov.lip_colour[2] * 0.12,
    ];
    // A hint of upper teeth in the top third once the mouth is clearly open. Every edge is soft
    // (WP-F6): a hard-edged patch, on a head whose stretched lip triangles carry it into a
    // corner, read as a fang (boss Rohen).
    let teeth = 0.55
        * smoothstep(0.35, 0.6, open)
        * (1.0 - smoothstep(0.25, 0.5, a.abs()))
        * smoothstep(-0.1 * upper, -0.6 * upper, b);
    let rgb = [
        dark[0] + (0.80 - dark[0]) * teeth,
        dark[1] + (0.76 - dark[1]) * teeth,
        dark[2] + (0.68 - dark[2]) * teeth,
    ];
    Some((rgb, alpha))
}

/// `(a, b)`: `uv` in the mouth's frame, `a` along the line (±1 at the corners), `b` across it
/// (1 at the lower lip's centre, positive downward on the face).
pub fn mouth_coords(ov: &Overlays, uv: [f32; 2]) -> Option<(f32, f32)> {
    let h = ov.mouth_uv_half_width;
    let d = ov.mouth_uv_down;
    let det = h[0] * d[1] - h[1] * d[0];
    if det.abs() < 1e-10 {
        return None;
    }
    let r = [uv[0] - ov.mouth_uv_centre[0], uv[1] - ov.mouth_uv_centre[1]];
    let a = (r[0] * d[1] - r[1] * d[0]) / det;
    let b = (h[0] * r[1] - h[1] * r[0]) / det;
    Some((a, b))
}

/// The eyelid over an eye at `uv` for a closure `blink` (0 open .. 1 shut): `(rgb, alpha)`.
pub fn eyelid(ov: &Overlays, uv: [f32; 2], blink: f32) -> Option<([f32; 3], f32)> {
    if blink <= 0.01 {
        return None;
    }
    // "Up" in UV is away from the mouth.
    let down = ov.mouth_uv_down;
    let dl = (down[0] * down[0] + down[1] * down[1]).sqrt();
    if dl < 1e-8 {
        return None;
    }
    let up = [-down[0] / dl, -down[1] / dl];
    let side = [up[1], -up[0]];
    for eye in [ov.eye_left_uv, ov.eye_right_uv] {
        let r = eye[2] * 1.15;
        if r <= 0.0 {
            continue;
        }
        // The eye opening is an ellipse 0.6 times as tall as it is wide.
        let d = [uv[0] - eye[0], uv[1] - eye[1]];
        let hx = (d[0] * side[0] + d[1] * side[1]) / r;
        let hy = (d[0] * up[0] + d[1] * up[1]) / (0.6 * r);
        let rr = (hx * hx + hy * hy).sqrt();
        if rr > 1.0 {
            continue;
        }
        // The lid's edge comes down from the top (hy = 1) to the bottom (hy = -1).
        let edge = 1.0 - 2.0 * blink;
        if hy < edge {
            continue;
        }
        let lash = ((hy - edge) / 0.25).clamp(0.0, 1.0);
        let k = 0.45 + 0.55 * lash;
        let rgb = [
            ov.lid_colour[0] * k,
            ov.lid_colour[1] * k,
            ov.lid_colour[2] * k,
        ];
        let rim = ((1.0 - rr) / 0.2).clamp(0.0, 1.0);
        return Some((rgb, rim));
    }
    None
}
