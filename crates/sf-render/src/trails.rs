// SPDX-License-Identifier: GPL-3.0-or-later
//! Order trails (ours, RTS-01-38): the flags and dotted lines of a selected figure's queued
//! orders. The original draws no queue of Shift orders (it has no flag art for it: the only
//! flag meshes are the monuments' and the building sites'), so the flag is a clean pennant on a
//! pole, in the overlay like the rings: each flag shows the action's glyph and its place in the
//! queue; the dotted line between them follows the walk the pathfinder finds.

use crate::hud::FontAtlas;
use crate::marks::{draw_face_text, Overlay};
use crate::math::Vec3;
use crate::std_camera::{HeightGrid, View};

/// What a flag's order does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrailIcon {
    Walk,
    Attack,
    Cast,
    Talk,
    Build,
}

impl TrailIcon {
    fn colour(self) -> [u8; 3] {
        match self {
            TrailIcon::Walk => [64, 128, 214],
            TrailIcon::Attack => [196, 66, 58],
            TrailIcon::Cast => [140, 88, 204],
            TrailIcon::Talk => [76, 168, 96],
            TrailIcon::Build => [206, 152, 54],
        }
    }
}

/// One flag: a queued order's point (world x, y), its action and its number in the queue (1 is
/// the first order waiting).
#[derive(Clone, Copy, Debug)]
pub struct TrailFlag {
    pub at: [f32; 2],
    pub icon: TrailIcon,
    pub number: u32,
}

/// One figure's trail: the walk as world points (x, y) and the flags along it.
#[derive(Clone, Debug, Default)]
pub struct Trail {
    pub path: Vec<[f32; 2]>,
    pub flags: Vec<TrailFlag>,
}

/// The pole's height in world units.
const POLE: f32 = 2.4;
const LIFT: f32 = 0.08;

fn project(
    view: &View,
    heights: &HeightGrid,
    p: [f32; 2],
    up: f32,
    w: u32,
    h: u32,
) -> Option<(f32, f32)> {
    view.project(
        Vec3::new(p[0], p[1], heights.world_height(p[0], p[1]) + up),
        w,
        h,
    )
}

/// Draw `trails` into `out`: dotted lines first, then the flags (so a flag covers the dots).
pub fn draw(
    trails: &[Trail],
    view: &View,
    heights: &HeightGrid,
    out: &mut Overlay,
    face: Option<&FontAtlas>,
) {
    let (w, h) = (out.width(), out.height());
    let scale = (h as f32 / 540.0).max(1.0);
    for trail in trails {
        dots(trail, view, heights, out, scale);
    }
    for trail in trails {
        // Far flags first so a near one covers them.
        let mut flags: Vec<(f32, &TrailFlag)> = trail
            .flags
            .iter()
            .map(|f| {
                let depth = view
                    .project(
                        Vec3::new(f.at[0], f.at[1], heights.world_height(f.at[0], f.at[1])),
                        w,
                        h,
                    )
                    .map_or(0.0, |p| p.1);
                (depth, f)
            })
            .collect();
        flags.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, f) in flags {
            flag(f, view, heights, out, face, scale);
        }
    }
}

/// Dots along the projected polyline, evenly spaced on screen.
fn dots(trail: &Trail, view: &View, heights: &HeightGrid, out: &mut Overlay, scale: f32) {
    let (w, h) = (out.width(), out.height());
    let gap = 8.0 * scale;
    let mut carried = 0.0f32;
    let mut previous: Option<(f32, f32)> = None;
    for p in &trail.path {
        let Some(at) = project(view, heights, *p, LIFT, w, h) else {
            previous = None;
            continue;
        };
        if let Some(from) = previous {
            let (dx, dy) = (at.0 - from.0, at.1 - from.1);
            let len = dx.hypot(dy);
            if len > 0.0 {
                let mut along = gap - carried;
                while along <= len {
                    let t = along / len;
                    dot(out, from.0 + dx * t, from.1 + dy * t, scale);
                    along += gap;
                }
                carried = len - (along - gap);
            }
        }
        previous = Some(at);
    }
}

fn dot(out: &mut Overlay, x: f32, y: f32, scale: f32) {
    let r = 2.3 * scale;
    out.line((x, y + 1.0), (x, y + 1.0), r + 0.8, [10, 10, 10], 150);
    out.line((x, y), (x, y), r, [240, 236, 200], 235);
}

/// A pennant on a pole standing on the ground at the flag's point.
fn flag(
    f: &TrailFlag,
    view: &View,
    heights: &HeightGrid,
    out: &mut Overlay,
    face: Option<&FontAtlas>,
    scale: f32,
) {
    let (w, h) = (out.width(), out.height());
    let (Some(foot), Some(top)) = (
        project(view, heights, f.at, 0.0, w, h),
        project(view, heights, f.at, POLE, w, h),
    ) else {
        return;
    };
    let pole = (foot.1 - top.1).abs().max(14.0 * scale);
    let colour = f.icon.colour();
    // The pole and a small foot.
    out.line(
        (foot.0 + 1.0, foot.1 + 1.0),
        (top.0 + 1.0, top.1 + 1.0),
        2.4 * scale,
        [8, 8, 8],
        170,
    );
    out.line(foot, top, 1.6 * scale, [226, 226, 226], 255);
    out.line(
        (foot.0 - 3.0 * scale, foot.1),
        (foot.0 + 3.0 * scale, foot.1),
        1.6 * scale,
        [60, 60, 60],
        220,
    );
    // The pennant hangs from the top of the pole.
    let ph = pole * 0.44;
    let pw = ph * 1.9;
    let (x0, y0) = (top.0, top.1);
    // Shadow, body, then the edge.
    let body = [(x0, y0), (x0 + pw, y0), (x0 + pw, y0 + ph), (x0, y0 + ph)];
    let shadow = body.map(|(x, y)| (x + 1.5, y + 1.5));
    out.fill_quad(shadow, [0, 0, 0], 120);
    out.fill_quad(body, colour, 245);
    for (a, b) in [
        ((x0, y0), (x0 + pw, y0)),
        ((x0 + pw, y0), (x0 + pw, y0 + ph)),
        ((x0 + pw, y0 + ph), (x0, y0 + ph)),
    ] {
        out.line(a, b, 1.0 * scale, [250, 250, 245], 230);
    }
    // The glyph on the left, the number on the right.
    let r = ph * 0.34;
    glyph(out, f.icon, x0 + ph * 0.55, y0 + ph * 0.5, r, scale);
    if let Some(face) = face {
        draw_face_text(
            out,
            face,
            &f.number.to_string(),
            x0 + pw - ph * 0.55,
            y0 + ph * 0.5,
            [255, 255, 255],
            255,
        );
    }
}

/// The action's glyph in white, `r` pixels from its centre to its edge.
fn glyph(out: &mut Overlay, icon: TrailIcon, cx: f32, cy: f32, r: f32, scale: f32) {
    let t = 1.5 * scale;
    let white = [255, 255, 255];
    let mut line = |a: (f32, f32), b: (f32, f32)| out.line(a, b, t, white, 255);
    match icon {
        TrailIcon::Walk => {
            line((cx - r, cy), (cx + r, cy));
            line((cx + r, cy), (cx + r * 0.2, cy - r * 0.7));
            line((cx + r, cy), (cx + r * 0.2, cy + r * 0.7));
        }
        TrailIcon::Attack => {
            line((cx - r, cy - r), (cx + r, cy + r));
            line((cx - r, cy + r), (cx + r, cy - r));
        }
        TrailIcon::Cast => {
            line((cx, cy - r), (cx, cy + r));
            line((cx - r, cy), (cx + r, cy));
            line(
                (cx - r * 0.55, cy - r * 0.55),
                (cx + r * 0.55, cy + r * 0.55),
            );
            line(
                (cx - r * 0.55, cy + r * 0.55),
                (cx + r * 0.55, cy - r * 0.55),
            );
        }
        TrailIcon::Talk => {
            line((cx - r, cy - r * 0.7), (cx + r, cy - r * 0.7));
            line((cx + r, cy - r * 0.7), (cx + r, cy + r * 0.4));
            line((cx + r, cy + r * 0.4), (cx - r, cy + r * 0.4));
            line((cx - r, cy + r * 0.4), (cx - r, cy - r * 0.7));
            line((cx - r * 0.4, cy + r * 0.4), (cx - r * 0.7, cy + r));
        }
        TrailIcon::Build => {
            line((cx - r, cy + r), (cx + r * 0.5, cy - r * 0.5));
            line((cx, cy - r), (cx + r, cy - r * 0.1));
            line(
                (cx + r * 0.2, cy - r * 0.55),
                (cx + r * 0.55, cy - r * 0.15),
            );
        }
    }
}
