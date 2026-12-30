// SPDX-License-Identifier: GPL-3.0-or-later
//! The painted lip line found as a whole (FACE-02-55, lane face166). The finder reads the line in
//! a narrow band under the nose and close to its first guess; a line that arches down to its
//! corners, or lies further away, was missed: the mouth of the dark-elf sorcerers opened in the
//! lower lip, under the painted line. Here the whole line is looked for: thin, dark against the
//! skin over and under it, from corner to corner, straight or arched, about the nose's column.
//! All numbers are **ours**.

use sf_face::landmarks::{chin_on_profile, ChinRows};
use sf_face::rig::Landmark;
use sf_face::v3::{self, V3};

use crate::host::Host;
use crate::surface::TriGrid;

/// Sample spacing (head widths) and the picture's size: across the nose's column, below the
/// nose's tip.
const STEP: f32 = 0.005;
const ASIDE: i32 = 44;
const ROWS: i32 = 110;
/// The skin over and under the line is read this many samples away: past a line's own width, and
/// past a dark upper lip.
const BESIDE: [i32; 3] = [4, 6, 9];

/// A painted lip line, head widths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LipLine {
    /// The middle, from the nose's tip: aside, and up (negative).
    pub middle: (f32, f32),
    /// Half the line's length.
    pub half: f32,
    /// How far the corners lie under the middle.
    pub arch: f32,
    /// How much darker than the skin beside it, as a share of that skin, over its length.
    pub depth: f32,
    /// The share of its length that is darker at all.
    pub covered: f32,
    /// How thick the dark band the line lies in is, at the middle of its length.
    pub thick: f32,
    /// How far from its middle the paint of the line goes on, to each side (aside negative
    /// first): the mouth's corners.
    pub ends: [f32; 2],
}

impl LipLine {
    /// The line stands out ([`LINE_DEPTH`], [`LINE_COVERED`]).
    pub fn sure(&self) -> bool {
        self.depth >= LINE_DEPTH && self.covered >= LINE_COVERED
    }

    /// How good a line it is, 0 to 0.5.
    fn quality(&self) -> f32 {
        self.depth * self.covered.powi(2) * self.half / LONGEST
    }

    /// How far the line lies under its middle, `aside` head widths from it.
    fn sinks(&self, aside: f32) -> f32 {
        self.arch * (aside / self.half).powi(2)
    }
}

/// The longest line looked for (half, head widths).
const LONGEST: f32 = 0.17;
/// The rig's mouth is on a line this close to it (head widths, a lip's thickness) ...
pub const LINE_NEAR: f32 = 0.04;
/// ... and a line up to this far is taken instead when it is so much better: 1.5 times, or
/// [`FAR_THIN`] times when its dark band is no thicker than [`THIN`]. A moustache is as dark and
/// as long as a mouth, but thicker, and the mouth under it is a line too (over the speaking heads
/// moustaches reach 1.43 times, the mouths the finder missed 1.31 thin and 1.54 thick).
pub const LINE_REACH: f32 = 0.12;
pub const FAR_BETTER: f32 = 1.5;
pub const FAR_THIN: f32 = 1.25;
pub const THIN: f32 = 0.045;
/// The rig's mouth stays when the line is this close to it (head widths; the finder's own mean
/// error is 0.004, FACE-02-31).
pub const LINE_OFF: f32 = 0.0115;

/// The painted lip line of a head: the one by the rig's mouth, or a far better one further off.
/// Second: how far over the rig's mouth it lies.
pub fn painted(host: &Host) -> Option<(LipLine, f32)> {
    let near = find(host, LINE_NEAR).filter(|(l, _)| l.sure());
    let far = find(host, LINE_REACH).filter(|(l, _)| l.sure());
    let (line, mouth) = match (near, far) {
        (Some(n), Some(f)) => {
            let ratio = f.0.quality() / n.0.quality().max(1e-6);
            if ratio >= FAR_BETTER || (ratio >= FAR_THIN && f.0.thick <= THIN) {
                f
            } else {
                n
            }
        }
        (n, f) => n.or(f)?,
    };
    Some((line, line.middle.1 - mouth))
}

/// The host with its mouth on the painted lip line, and how far it went (head widths). The lips
/// go with the line and then half way to their painted edges, the corners onto the line where it
/// ends, the chin where FACE-02-21's rule finds it under the new lower lip. `None` where the rig
/// is right already, for an orc or a head with bared teeth (their mouths are read by
/// [`crate::orc`]) and for a head whose override places its mouth.
pub fn placed(host: &Host) -> Option<(Host, f32)> {
    if crate::orc::is_orcish(&host.stem)
        || crate::orc::MOUTH_LANDMARKS
            .iter()
            .any(|n| host.overrides.landmarks.contains_key(*n))
        || crate::orc::painted_teeth(host).is_some()
    {
        return None;
    }
    let (line, off) = painted(host)?;
    let hw = host.rig.head_width.max(1e-3);
    let (forward, up, side) = axes(host);
    let from = host.rig.landmarks.clone();
    let aside = |p: V3| v3::dot(v3::sub(p, from.mouth_centre.pos), side) / hw;
    let sunk =
        0.5 * (line.sinks(aside(from.mouth_left.pos)) + line.sinks(aside(from.mouth_right.pos)));
    // A mouth in its place is still wrong when the painted corners hang well under it.
    if off.abs() <= LINE_OFF && sunk <= 2.0 * LINE_OFF {
        return None;
    }
    let grid = TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let hit = |p: V3| {
        let start = v3::add(p, v3::scale(forward, 0.6 * hw));
        grid.ray_ahead(start, v3::scale(forward, -1.0), 1.2 * hw)
    };
    let onto = |mark: &mut Landmark, rise: f32| {
        let p = v3::add(mark.pos, v3::scale(up, rise * hw));
        match hit(p) {
            Some(h) => {
                mark.pos = h.point;
                mark.uv = Some(host.smooth.uv_at(h.triangle, h.bary));
            }
            None => mark.pos = p,
        }
    };
    let mut out = host.clone();
    let l = &mut out.rig.landmarks;
    onto(&mut l.mouth_centre, off);
    // The corners are found again along this line: as far out on both sides as the shorter end,
    // the painted mouth is even.
    let apart = v3::len(v3::sub(from.eye_left.pos, from.eye_right.pos)) / hw;
    let out_to = line.ends[0]
        .min(line.ends[1])
        .clamp(CORNERS.0 * apart, CORNERS.1 * apart);
    for corner in [&mut l.mouth_left, &mut l.mouth_right] {
        let at = aside(corner.pos);
        let to = out_to.copysign(at);
        corner.pos = v3::add(corner.pos, v3::scale(side, (to - at) * hw));
        onto(corner, off - line.sinks(to));
    }
    let lips = lips(host, l.mouth_centre.pos);
    let rise = |mark: &Landmark, to: Option<f32>| {
        to.map_or(off, |to| {
            to + v3::dot(v3::sub(l.mouth_centre.pos, mark.pos), up) / hw
        })
    };
    let rises = (
        rise(&l.upper_lip, lips.map(|l| l.0)),
        rise(&l.lower_lip, lips.map(|l| l.1)),
    );
    onto(&mut l.upper_lip, rises.0);
    onto(&mut l.lower_lip, rises.1);
    if off.abs() > LINE_NEAR {
        let lip = l.lower_lip.pos;
        let step = CHIN_STEP * hw;
        let below = |k: usize| v3::sub(lip, v3::scale(up, k as f32 * step));
        let nearness: Vec<Option<f32>> = (0..(0.6 / CHIN_STEP) as usize)
            .map(|k| hit(below(k)).map(|h| v3::dot(v3::sub(h.point, lip), forward) / hw))
            .collect();
        let rows = ChinRows {
            drop: 2.5 * CHIN_STEP,
            min_rows: (0.08 / CHIN_STEP) as usize,
            straight: 0.006,
        };
        if let Some(k) = chin_on_profile(&nearness, &rows) {
            l.chin.pos = below(k);
            onto(&mut l.chin, 0.0);
        }
    }
    Some((out, off))
}

/// The rows of the chin's profile, head widths (the other numbers are FACE-02-21's).
const CHIN_STEP: f32 = 0.01;

/// Half a lip's painted height is no more than this (head widths; the heroines' full lips 0.045).
const LIP_HALF: f32 = 0.05;

/// The lips' landmarks over and under a mouth at `at`, from the painted edges (FACE-02-31).
fn lips(host: &Host, at: V3) -> Option<(f32, f32)> {
    let image = host.texture.as_ref()?;
    let hw = host.rig.head_width.max(1e-3);
    let (forward, up, side) = axes(host);
    let grid = TriGrid::new(&host.fit.positions, &host.fit.triangles);
    let l = &host.rig.landmarks;
    let read = crate::mouthpaint::read(
        |x, y| {
            let p = v3::add(at, v3::add(v3::scale(side, x * hw), v3::scale(up, y * hw)));
            let start = v3::add(p, v3::scale(forward, 0.4 * hw));
            let h = grid.ray_ahead(start, v3::scale(forward, -1.0), 0.9 * hw)?;
            let uv = host.fit.uv_at(h.triangle, h.bary);
            Some(image.sample_bilinear(uv[0], uv[1]))
        },
        v3::len(v3::sub(l.eye_left.pos, l.eye_right.pos)) / hw,
    )?;
    // An "upper lip" thicker than a lip is the moustache over it.
    read.confident
        .then(|| read.lips())
        .flatten()
        .filter(|(u, l)| u.abs().max(l.abs()) <= LIP_HALF)
}

/// A line this much darker than the skin over and under it, nearly from corner to corner, is a
/// painted lip line.
pub const LINE_DEPTH: f32 = 0.16;
pub const LINE_COVERED: f32 = 0.92;

/// The best line of a picture `ASIDE` columns to each side of the nose and `ROWS` rows down from
/// its tip, with its middle in `rows`; of two alike the one closer to row `near`.
fn best(lum: &[f32], rows: std::ops::Range<i32>, near: i32) -> Option<LipLine> {
    let width = 2 * ASIDE + 1;
    let at = |i: i32, j: i32| -> f32 {
        let (i, j) = (i.clamp(-ASIDE, ASIDE) + ASIDE, j.clamp(0, ROWS - 1));
        lum.get((j * width + i) as usize).copied().unwrap_or(0.0)
    };
    // Per cell, how much darker it is than the skin over and under it.
    let dark: Vec<f32> = (0..ROWS)
        .flat_map(|j| (-ASIDE..=ASIDE).map(move |i| (i, j)))
        .map(|(i, j)| {
            let own = (at(i, j - 1) + 2.0 * at(i, j) + at(i, j + 1)) / 4.0;
            BESIDE
                .iter()
                .map(|d| {
                    let skin = at(i, j - d).min(at(i, j + d));
                    (skin - own) / skin.max(0.02)
                })
                .fold(f32::MIN, f32::max)
        })
        .collect();
    let dark_at = |i: i32, y: f32| -> f32 {
        let j = y.round() as i32;
        let k = j.clamp(0, ROWS - 1) * width + i.clamp(-ASIDE, ASIDE) + ASIDE;
        dark.get(k as usize).copied().unwrap_or(0.0)
    };
    let mut found: Option<(f32, LipLine)> = None;
    for j in rows {
        for mid in -4i32..=4 {
            for half in (18i32..=34).step_by(2) {
                for arch in -6i32..=16 {
                    let (mut sum, mut covered) = (0.0f32, 0u32);
                    for i in -half..=half {
                        let t = i as f32 / half as f32;
                        let d = dark_at(mid + i, j as f32 + arch as f32 * t * t);
                        sum += d.clamp(0.0, 0.5);
                        covered += u32::from(d > 0.04);
                    }
                    let n = (2 * half + 1) as f32;
                    let line = LipLine {
                        middle: (mid as f32 * STEP, -j as f32 * STEP),
                        half: half as f32 * STEP,
                        arch: arch as f32 * STEP,
                        depth: sum / n,
                        covered: covered as f32 / n,
                        thick: 0.0,
                        ends: [half as f32 * STEP; 2],
                    };
                    // A mouth is long: the shadow under the lower lip, a nostril and a moustache's
                    // edge are short. A line wanders no further than it must.
                    let score = line.depth * line.covered.powi(2) * half as f32 / 34.0
                        - 0.002 * arch.abs() as f32
                        - 0.003 * mid.abs() as f32
                        - 0.002 * (j - near).abs() as f32;
                    if found.is_none_or(|(s, _)| score > s) {
                        found = Some((score, line));
                    }
                }
            }
        }
    }
    let mut line = found?.1;
    // The band: up and down from the line until the paint is half way to the skin beside it.
    let mut thick: Vec<i32> = (-10i32..=10)
        .map(|k| {
            let t = k as f32 / 20.0;
            let i = (line.middle.0 / STEP).round() as i32 + (t * line.half / STEP) as i32;
            let j = ((-line.middle.1 + line.arch * t * t) / STEP).round() as i32;
            let own = at(i, j);
            let skin = (4..=16)
                .map(|d| at(i, j - d).min(at(i, j + d)))
                .fold(0.0f32, f32::max);
            let half = 0.5 * (own + skin);
            let run = |way: i32| (1..=24).take_while(|d| at(i, j + way * d) < half).count() as i32;
            1 + run(-1) + run(1)
        })
        .collect();
    thick.sort_unstable();
    line.thick = thick[thick.len() / 2] as f32 * STEP;
    // The corners: out along the line until it is no darker than a third of its middle for the
    // width of three samples (FACE-01's walk, on the arched line).
    let mid = (line.middle.0 / STEP).round() as i32;
    let depth_at = |i: i32| {
        let t = i as f32 * STEP / line.half;
        dark_at(mid + i, (-line.middle.1 + line.arch * t * t) / STEP)
    };
    let centre = (-6i32..=6).map(depth_at).sum::<f32>() / 13.0;
    for (end, way) in line.ends.iter_mut().zip([-1i32, 1]) {
        let mut last = 0;
        for i in 1..=ENDS_REACH {
            if depth_at(way * i) >= ENDS_DARK * centre {
                last = i;
            } else if i - last >= 3 {
                break;
            }
        }
        *end = last as f32 * STEP;
    }
    Some(line)
}

/// A corner is where the line keeps less than this share of its middle's darkness.
const ENDS_DARK: f32 = 0.35;
/// The furthest corner looked for, samples (0.2 head widths).
const ENDS_REACH: i32 = 40;
/// A mouth's corners lie at least and at most this share of the eyes' distance from its middle
/// (FACE-01's limits).
const CORNERS: (f32, f32) = (0.28, 0.5);

/// The painted lip line of a head, looked for within `reach` head widths of the rig's mouth
/// (up and down), and the rig mouth's own height under the nose's tip.
pub fn find(host: &Host, reach: f32) -> Option<(LipLine, f32)> {
    let image = host.texture.as_ref()?;
    let hw = host.rig.head_width.max(1e-3);
    let (forward, up, side) = axes(host);
    let nose = host.rig.landmarks.nose_tip.pos;
    let grid = TriGrid::new(&host.fit.positions, &host.fit.triangles);
    let lum: Vec<Option<f32>> = (0..ROWS)
        .flat_map(|j| (-ASIDE..=ASIDE).map(move |i| (i, j)))
        .map(|(i, j)| {
            let p = v3::add(
                v3::add(nose, v3::scale(forward, 0.4 * hw)),
                v3::add(
                    v3::scale(side, i as f32 * STEP * hw),
                    v3::scale(up, -j as f32 * STEP * hw),
                ),
            );
            let h = grid.ray_ahead(p, v3::scale(forward, -1.0), 0.9 * hw)?;
            let uv = host.fit.uv_at(h.triangle, h.bary);
            let c = image.sample_bilinear(uv[0], uv[1]);
            Some(0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2])
        })
        .collect();
    let seen: Vec<f32> = lum.iter().flatten().copied().collect();
    if seen.len() < lum.len() / 2 {
        return None;
    }
    let mean = seen.iter().sum::<f32>() / seen.len() as f32;
    let lum: Vec<f32> = lum.into_iter().map(|l| l.unwrap_or(mean)).collect();
    let mouth = v3::dot(v3::sub(host.rig.landmarks.mouth_centre.pos, nose), up) / hw;
    let row = |u: f32| ((-u / STEP).round() as i32).clamp(8, ROWS - 8);
    Some((
        best(&lum, row(mouth + reach)..row(mouth - reach) + 1, row(mouth))?,
        mouth,
    ))
}

fn axes(host: &Host) -> (V3, V3, V3) {
    let f = &host.rig.frame;
    let forward = v3::normalize(f.forward);
    let up = v3::normalize(v3::sub(f.up, v3::scale(forward, v3::dot(f.up, forward))));
    (forward, up, v3::cross(up, forward))
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    /// Skin of brightness 0.6 with `dark(aside, down)` samples of 0.15.
    fn picture(dark: impl Fn(f32, f32) -> bool) -> Vec<f32> {
        (0..ROWS)
            .flat_map(|j| (-ASIDE..=ASIDE).map(move |i| (i, j)))
            .map(|(i, j)| {
                if dark(i as f32 * STEP, j as f32 * STEP) {
                    0.15
                } else {
                    0.6
                }
            })
            .collect()
    }

    /// The sorcerer's mouth: a thin line whose corners hang 0.05 under its middle.
    #[test]
    fn an_arched_line_is_found_whole() {
        let lum =
            picture(|x, y| x.abs() <= 0.14 && (y - 0.2 - 0.05 * (x / 0.14).powi(2)).abs() < 0.006);
        let l = best(&lum, 20..80, 58).expect("a line");
        assert!(l.sure(), "{l:?}");
        assert!((l.middle.1 + 0.2).abs() < 0.011, "{l:?}");
        assert!((l.sinks(0.14) - 0.05).abs() < 0.013, "{l:?}");
        assert!(l.ends.iter().all(|e| (e - 0.14).abs() < 0.016), "{l:?}");
        assert!(l.thick <= THIN, "{l:?}");
    }

    /// The shadow under a lower lip is short: the mouth over it wins, though further away.
    #[test]
    fn a_short_shadow_is_no_mouth() {
        let lum = picture(|x, y| {
            (x.abs() <= 0.15 && (y - 0.2).abs() < 0.006)
                || (x.abs() <= 0.06 && (y - 0.29).abs() < 0.006)
        });
        let l = best(&lum, 20..80, 58).expect("a line");
        assert!((l.middle.1 + 0.2).abs() < 0.011, "{l:?}");
    }

    /// A moustache's band is thick.
    #[test]
    fn a_moustache_is_thicker_than_a_line() {
        let lum = picture(|x, y| x.abs() <= 0.15 && (y - 0.2).abs() < 0.03);
        let l = best(&lum, 20..80, 40).expect("a band");
        assert!(l.thick > THIN, "{l:?}");
    }

    #[test]
    fn plain_skin_has_no_line() {
        let l = best(&picture(|_, _| false), 20..80, 40).expect("some line");
        assert!(!l.sure(), "{l:?}");
    }
}
