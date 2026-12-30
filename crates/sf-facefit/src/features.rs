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
    /// Found with the other eye ([`find_pair`]), not alone.
    pub paired: bool,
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
        paired: false,
    })
}

// --- both eyes at once (FACE-02-53) ----------------------------------------------------------

/// The picture the pair is searched in: the face seen from in front, one sample every
/// [`PAIR_STEP`] head widths, from the nose tip.
const PAIR_STEP: f32 = 0.005;
const PAIR_ASIDE: i32 = 110;
const PAIR_TOP: f32 = 0.70;
const PAIR_ROWS: i32 = 151;
/// Where painted eyes lie (head widths from the nose tip; measured on the 155 speakers that
/// have a face: 0.13-0.46 up, 0.17-0.33 aside).
const PAIR_UP: (f32, f32) = (0.08, 0.60);
const PAIR_HALF: (f32, f32) = (0.13, 0.42);
/// A pair scoring this or more is the painted eyes; it beats an eye the mesh's override places
/// (FACE-02-22), which stands in for a find the old search missed. Seen on the 155 faces: every
/// such pair is on both eyes, except on masks and muzzles that take no insert. The weakest
/// right one is a dwarf (0.705).
pub const PAIR_SURE: f32 = 0.70;
/// A pair scoring this or more is taken where no override places the eyes (the weakest right
/// one 0.584, the best wrong one on a face 0.519).
pub const PAIR_LIKELY: f32 = 0.56;
/// The same on cold skin, where the not-skin cue is off and a pair scores that much less (the
/// weakest right one 0.569, the best wrong one on a face without an override 0.501).
pub const PAIR_COLD: f32 = 0.55;
/// The share of the eye band's paint that is as blue as it is red from which skin counts as
/// cold (elves in blue light or a green mask: 0.37 and more; other faces 0.16 and less).
const COLD_SHARE: f32 = 0.25;

/// How far above the place where the drawn eye agrees best the modelled eye goes, head widths
/// (FACE-02-53, ours). The drawn eye's own iris and opening lie 0.004-0.005 above its origin, and
/// the modelled lids at rest cover the top of the iris, so the opening that shows lies below the
/// eyeball's middle. Without it the openings of 111 avatar eyes stood 1.4 mm under the painted
/// ones and the irises 2.2 mm (medians, front view at rest; a head width is 160 mm).
/// Only the eye unit is raised (`lids::rigid_eye_regions`): with the paint read there too the
/// iris took lash paint, and a raised landmark changed the whole fit, down to the mouth.
pub const PAIR_LIFT: f32 = 0.010;

/// Both painted eyes, found together.
#[derive(Clone, Copy, Debug)]
pub struct EyePair {
    /// The painted eyes on the surface, in the order of the face's side axis: the eye on the
    /// plus side first.
    pub eyes: [V3; 2],
    pub score: f32,
    /// Scored on cold skin, without the not-skin cue.
    pub cold: bool,
}

impl EyePair {
    /// It beats an eye placed by an override. A cold pair needs no less: the dark elf bard's
    /// make-up scored 0.62 under her black eyes, half hidden by the fringe.
    pub fn sure(&self) -> bool {
        self.score >= PAIR_SURE
    }
}

/// A drawn eye to compare paint with: a dark iris disc between whites in an almond opening
/// under a dark lash line, on mid-bright skin (ours; the outer corner toward +x, `tilt` how far
/// it is raised). Zero mean, unit length.
struct DrawnEye {
    half: (i32, i32),
    values: Vec<f32>,
}

impl DrawnEye {
    fn new(scale: f32, tilt: f32) -> Self {
        let half = (
            (0.115 * scale / PAIR_STEP).round() as i32,
            (0.065 * scale / PAIR_STEP).round() as i32,
        );
        let mut values = Vec::new();
        for j in -half.1..=half.1 {
            for i in -half.0..=half.0 {
                let x = i as f32 * PAIR_STEP / scale;
                let y = -j as f32 * PAIR_STEP / scale - tilt * x;
                let open = (1.0 - (x / 0.088).powi(2)).max(0.0);
                let (top, bottom) = (0.040 * open, 0.030 * open);
                let mut v = 0.62;
                if y < top && y > -bottom {
                    v = if x.hypot(y - 0.004) < 0.036 {
                        0.12
                    } else {
                        1.0
                    };
                }
                if (y - top).abs() < 0.010 && x.abs() < 0.097 {
                    v = 0.15;
                }
                if (y + bottom).abs() < 0.005 && x.abs() < 0.088 {
                    v = 0.45;
                }
                values.push(v);
            }
        }
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        let norm = values
            .iter()
            .map(|v| (v - mean).powi(2))
            .sum::<f32>()
            .sqrt();
        for v in &mut values {
            *v = (*v - mean) / norm;
        }
        Self { half, values }
    }
}

/// The face's paint from in front.
struct Front {
    /// Its brightness.
    lum: Vec<f32>,
    /// How much bluer than the skin it is for its red: whites and most irises are; brows, lids
    /// and lashes are not.
    not_skin: Vec<f32>,
    /// The spread of `not_skin` over the face.
    spread: f32,
}

/// The cells of an eye opening of size `scale`, and of the skin ring round it.
fn opening_cells(scale: f32) -> [Vec<(i32, i32)>; 2] {
    let half = (
        (0.13 * scale / PAIR_STEP).round() as i32,
        (0.07 * scale / PAIR_STEP).round() as i32,
    );
    let mut out = [Vec::new(), Vec::new()];
    for j in -half.1..=half.1 {
        for i in -half.0..=half.0 {
            let (x, y) = (i as f32 * PAIR_STEP / scale, j as f32 * PAIR_STEP / scale);
            let within = |a: f32, b: f32| (x / a).powi(2) + (y / b).powi(2) < 1.0;
            if within(0.080, 0.036) {
                out[0].push((i, j));
            } else if within(0.125, 0.066) && !within(0.095, 0.046) {
                out[1].push((i, j));
            }
        }
    }
    out
}

impl Front {
    const WIDTH: i32 = 2 * PAIR_ASIDE + 1;

    fn cell(i: i32, j: i32) -> usize {
        let (i, j) = (i.clamp(0, Self::WIDTH - 1), j.clamp(0, PAIR_ROWS - 1));
        (j * Self::WIDTH + i) as usize
    }

    fn at(&self, i: i32, j: i32) -> f32 {
        self.lum[Self::cell(i, j)]
    }

    /// How much less like skin the opening at column `i`, row `j` is than the ring round it,
    /// -1 to 1.
    fn stands_out(&self, cells: &[Vec<(i32, i32)>; 2], i: i32, j: i32) -> f32 {
        let mean = |c: &[(i32, i32)]| {
            c.iter()
                .map(|(x, y)| self.not_skin[Self::cell(i + x, j + y)])
                .sum::<f32>()
                / c.len().max(1) as f32
        };
        ((mean(&cells[0]) - mean(&cells[1])) / (1.5 * self.spread)).tanh()
    }

    /// How well the paint at column `i`, row `j` agrees with a drawn eye (mirrored for the eye
    /// on the minus side): the correlation, less for paint that hardly varies.
    fn agrees(&self, eye: &DrawnEye, i: i32, j: i32, mirrored: bool) -> f32 {
        let (hx, hy) = eye.half;
        let (mut sum, mut squares, mut dot) = (0.0f32, 0.0f32, 0.0f32);
        let mut k = 0;
        for dj in -hy..=hy {
            for di in -hx..=hx {
                let v = self.at(if mirrored { i - di } else { i + di }, j + dj);
                sum += v;
                squares += v * v;
                dot += v * eye.values[k];
                k += 1;
            }
        }
        let n = k as f32;
        let mean = sum / n;
        let spread = (squares / n - mean * mean).max(0.0).sqrt();
        dot / ((spread + 0.05 * mean + 0.004) * n.sqrt())
    }

    /// How alike the paint round two places is, one of them mirrored.
    fn mirrors(&self, a: (i32, i32), b: (i32, i32)) -> f32 {
        let (hx, hy) = (20, 12);
        let patch = |at: (i32, i32), sign: i32| {
            let mut v: Vec<f32> = (-hy..=hy)
                .flat_map(|j| (-hx..=hx).map(move |i| (i, j)))
                .map(|(i, j)| self.at(at.0 + sign * i, at.1 + j))
                .collect();
            let n = v.len() as f32;
            let mean = v.iter().sum::<f32>() / n;
            let spread = (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / n).sqrt();
            for x in &mut v {
                *x = (*x - mean) / (spread + 0.05 * mean + 0.004);
            }
            v
        };
        let (p, q) = (patch(a, 1), patch(b, -1));
        p.iter().zip(&q).map(|(x, y)| x * y).sum::<f32>() / p.len() as f32
    }
}

/// The paint seen from in front (`None` where no surface is met) made ready to compare, and
/// whether the skin is cold.
fn front_of(paint: &[Option<[f32; 3]>]) -> Option<(Front, bool)> {
    let light = |c: [f32; 3]| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    let median = |mut v: Vec<f32>| {
        v.sort_by(f32::total_cmp);
        v.get(v.len() / 2).copied()
    };
    let within = |k: usize, rows: std::ops::Range<usize>, aside: usize| {
        let (i, j) = (k % Front::WIDTH as usize, k / Front::WIDTH as usize);
        rows.contains(&j) && i.abs_diff(PAIR_ASIDE as usize) <= aside
    };
    let part = |rows: std::ops::Range<usize>, aside: usize| -> Vec<[f32; 3]> {
        paint
            .iter()
            .enumerate()
            .filter(|(k, _)| within(*k, rows.clone(), aside))
            .filter_map(|(_, c)| *c)
            .collect()
    };
    // The face without its edges, and the band the eyes lie in.
    let (face, band) = (part(20..140, 70), part(40..110, 80));
    if face.len() < 256 || band.is_empty() {
        return None;
    }
    let blue = band.iter().filter(|c| c[2] > 0.92 * c[0]).count();
    let cold = blue as f32 > COLD_SHARE * band.len() as f32;
    let skin = [0, 1, 2].map(|k| median(face.iter().map(|c| c[k]).collect()).unwrap_or(0.0));
    let around = median(paint.iter().flatten().map(|c| light(*c)).collect())?;
    let lum: Vec<f32> = paint.iter().map(|c| c.map_or(around, light)).collect();
    let bluer: Vec<f32> = paint
        .iter()
        .map(|c| c.map_or(0.0, |c| c[2] - c[0] * skin[2] / skin[0].max(1e-3)))
        .collect();
    // A texel of paint is a cell or two here: a light blur keeps single ones from counting.
    let not_skin: Vec<f32> = (0..PAIR_ROWS)
        .flat_map(|j| (0..Front::WIDTH).map(move |i| (i, j)))
        .map(|(i, j)| {
            let (mut sum, mut weight) = (0.0f32, 0.0f32);
            for y in -3i32..=3 {
                for x in -3i32..=3 {
                    let w = (-0.5 * (x * x + y * y) as f32).exp();
                    sum += w * bluer[Front::cell(i + x, j + y)];
                    weight += w;
                }
            }
            sum / weight
        })
        .collect();
    let on_face: Vec<f32> = not_skin
        .iter()
        .enumerate()
        .filter(|(k, _)| within(*k, 20..140, 70) && paint[*k].is_some())
        .map(|(_, v)| *v)
        .collect();
    let n = on_face.len().max(1) as f32;
    let mean = on_face.iter().sum::<f32>() / n;
    let spread = (on_face.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n).sqrt() + 0.01;
    Some((
        Front {
            lum,
            not_skin,
            spread,
        },
        cold,
    ))
}

/// Find both painted eyes together (FACE-02-53, ours; lane face166). [`refine_eye`] looks for
/// bright beside dark in a small window round one guess: a brow, a hairline or an eye corner
/// has that too, and each eye was found without the other. Here the face's paint is compared
/// with a drawn eye at three sizes, straight and raised, and with the skin round it (an eye is
/// less skin-coloured than its lids), and the two eyes are chosen together: level, evenly about
/// the nose, and with paint that mirrors each other's. `None` where no pair is likely
/// ([`PAIR_LIKELY`]): masks, glowing eyes, nearly black paint. `grid` is over [`Host::fit`].
pub fn find_pair(host: &Host, grid: &TriGrid) -> Option<EyePair> {
    let image = host.texture.as_ref()?;
    let hw = host.rig.head_width.max(1e-3);
    let f = &host.rig.frame;
    let fwd = v3::normalize(f.forward);
    let up = v3::normalize(v3::sub(f.up, v3::scale(fwd, v3::dot(f.up, fwd))));
    let side = v3::cross(up, fwd);
    let nose = host.rig.landmarks.nose_tip.pos;
    // The first surface met from in front, at `(aside, up)` head widths from the nose tip.
    let hit = |x: f32, y: f32| {
        let p = v3::add(
            v3::add(nose, v3::scale(fwd, 0.4 * hw)),
            v3::add(v3::scale(side, x * hw), v3::scale(up, y * hw)),
        );
        grid.ray_ahead(p, v3::scale(fwd, -1.0), 0.9 * hw)
    };
    let paint: Vec<Option<[f32; 3]>> = (0..PAIR_ROWS)
        .flat_map(|j| (0..Front::WIDTH).map(move |i| (i, j)))
        .map(|(i, j)| {
            let h = hit(x_of(i), y_of(j))?;
            let uv = host.fit.uv_at(h.triangle, h.bary);
            Some(image.sample_bilinear(uv[0], uv[1]))
        })
        .collect();
    let found = pair_in(&paint)?;
    if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
        eprintln!(
            "eye pair: ({:.3}, {:.3}) ({:.3}, {:.3}) score {:.3}{}",
            x_of(found.cells[0].0),
            y_of(found.cells[0].1),
            x_of(found.cells[1].0),
            y_of(found.cells[1].1),
            found.score,
            if found.cold { " cold" } else { "" }
        );
    }
    let on = |c: (i32, i32)| hit(x_of(c.0), y_of(c.1)).map(|h| h.point);
    if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
        eprintln!(
            "eye pair on the surface: {:?} {:?}; the rig's eyes {:?} {:?}",
            on(found.cells[0]),
            on(found.cells[1]),
            host.rig.landmarks.eye_left.pos,
            host.rig.landmarks.eye_right.pos
        );
    }
    let least = if found.cold { PAIR_COLD } else { PAIR_LIKELY };
    if found.score < least {
        return None;
    }
    Some(EyePair {
        eyes: [on(found.cells[0])?, on(found.cells[1])?],
        score: found.score,
        cold: found.cold,
    })
}

/// Column `i` and row `j` of the picture as head widths from the nose tip, aside and up.
fn x_of(i: i32) -> f32 {
    (i - PAIR_ASIDE) as f32 * PAIR_STEP
}

fn y_of(j: i32) -> f32 {
    PAIR_TOP - j as f32 * PAIR_STEP
}

/// The best pair of a picture: its cells (column, row; the plus side first) and its score.
struct Found {
    cells: [(i32, i32); 2],
    score: f32,
    cold: bool,
}

/// A place of both eyes: its score, the plus eye's cell, the minus eye's.
type Scored = (f32, (i32, i32), (i32, i32));

/// [`find_pair`]'s search in the paint seen from in front, however low its score.
fn pair_in(paint: &[Option<[f32; 3]>]) -> Option<Found> {
    let (front, cold) = front_of(paint)?;
    let rows =
        ((PAIR_TOP - PAIR_UP.1) / PAIR_STEP) as i32..((PAIR_TOP - PAIR_UP.0) / PAIR_STEP) as i32;
    let halves = (PAIR_HALF.0 / PAIR_STEP) as i32..(PAIR_HALF.1 / PAIR_STEP) as i32;
    /// How far the middle of the pair may lie from the nose's column, and the two rows apart.
    const MIDDLE: i32 = 7;
    const APART: i32 = 3;
    let (first, reach) = (halves.start - MIDDLE, halves.len() as i32 + 2 * MIDDLE);
    let square = |v: f32| v * v;
    // The best places of every arrangement.
    let mut pairs: Vec<Scored> = Vec::new();
    for scale in [0.8f32, 1.0, 1.25] {
        let cells = opening_cells(scale);
        let out_of = |sign: i32| -> Vec<f32> {
            (rows.start - APART..rows.end + APART)
                .flat_map(|j| (0..reach).map(move |d| (d, j)))
                .map(|(d, j)| {
                    if cold {
                        0.0
                    } else {
                        front.stands_out(&cells, PAIR_ASIDE + sign * (first + d), j)
                    }
                })
                .collect()
        };
        let (plus_out, minus_out) = (out_of(1), out_of(-1));
        for tilt in [0.0f32, 0.25] {
            let eye = DrawnEye::new(scale, tilt);
            // The agreement of every place on each side, by distance from the nose's column.
            let table = |sign: i32| -> Vec<f32> {
                (rows.start - APART..rows.end + APART)
                    .flat_map(|j| (0..reach).map(move |d| (d, j)))
                    .map(|(d, j)| front.agrees(&eye, PAIR_ASIDE + sign * (first + d), j, sign < 0))
                    .collect()
            };
            let (plus, minus) = (table(1), table(-1));
            let of = |t: &[f32], aside: i32, j: i32| {
                t[((j - rows.start + APART) * reach + aside - first) as usize]
            };
            for middle in -MIDDLE..=MIDDLE {
                for apart in -APART..=APART {
                    let mut best: Option<Scored> = None;
                    for j in rows.clone() {
                        for h in halves.clone() {
                            let a = of(&plus, h + middle, j);
                            let b = of(&minus, h - middle, j + apart);
                            let p = of(&plus_out, h + middle, j);
                            let q = of(&minus_out, h - middle, j + apart);
                            // With weak pulls to an upright, even pair at a common place (ours).
                            let s =
                                0.5 * (a + b) + 0.35 * a.min(b) + 0.125 * (p + q) + 0.25 * p.min(q)
                                    - 0.030 * square(middle as f32 * PAIR_STEP / 0.035)
                                    - 0.025 * square(apart as f32 * PAIR_STEP / 0.015)
                                    - 0.025 * square((y_of(j) - 0.31) / 0.12)
                                    - 0.025 * square((h as f32 * PAIR_STEP - 0.24) / 0.07);
                            if best.is_none_or(|b| s > b.0) {
                                best = Some((
                                    s,
                                    (PAIR_ASIDE + middle + h, j),
                                    (PAIR_ASIDE + middle - h, j + apart),
                                ));
                            }
                        }
                    }
                    if let Some((s, a, b)) = best {
                        pairs.push((s + 0.25 * front.mirrors(a, b), a, b));
                    }
                }
            }
        }
    }
    let (score, a, b) = pairs.into_iter().max_by(|p, q| p.0.total_cmp(&q.0))?;
    Some(Found {
        cells: [a, b],
        score,
        cold,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A painted face: skin, two eyes (whites, a blue-grey iris, a lash line) at `aside`, `up`,
    /// heavy dark brows over them and dark hair on one side.
    fn face(skin: [f32; 3], aside: f32, up: f32) -> Vec<Option<[f32; 3]>> {
        (0..PAIR_ROWS)
            .flat_map(|j| (0..Front::WIDTH).map(move |i| (i, j)))
            .map(|(i, j)| {
                let (x, y) = (x_of(i), y_of(j));
                if x.abs() > 0.45 {
                    return None;
                }
                let (dx, dy) = (x.abs() - aside, y - up);
                let open = 1.0 - (dx / 0.085).powi(2);
                Some(if x > 0.36 {
                    [0.12, 0.09, 0.08]
                } else if (dy - 0.13).abs() < 0.02 && dx.abs() < 0.12 {
                    [0.10, 0.06, 0.05]
                } else if open > 0.0 && (dy - 0.038 * open).abs() < 0.008 {
                    [0.12, 0.08, 0.07]
                } else if open > 0.0 && dy < 0.038 * open && dy > -0.03 * open {
                    if dx.hypot(dy) < 0.034 {
                        [0.18, 0.20, 0.26]
                    } else {
                        [0.78, 0.76, 0.74]
                    }
                } else {
                    skin
                })
            })
            .collect()
    }

    #[test]
    fn the_pair_is_the_eyes_and_not_the_brows_or_the_hairline() {
        for (skin, cold) in [([0.72, 0.52, 0.40], false), ([0.62, 0.66, 0.74], true)] {
            for (aside, up) in [(0.24, 0.30), (0.19, 0.14), (0.30, 0.42)] {
                let found = pair_in(&face(skin, aside, up)).unwrap();
                assert_eq!(found.cold, cold);
                assert!(found.score > if cold { PAIR_COLD } else { PAIR_SURE });
                for (cell, side) in found.cells.iter().zip([1.0, -1.0]) {
                    assert!((x_of(cell.0) - side * aside).abs() < 0.016, "{aside} {up}");
                    assert!((y_of(cell.1) - up).abs() < 0.016, "{aside} {up}");
                }
            }
        }
    }

    #[test]
    fn plain_skin_has_no_pair() {
        let skin = vec![Some([0.7, 0.5, 0.4]); (Front::WIDTH * PAIR_ROWS) as usize];
        assert!(pair_in(&skin).is_none_or(|f| f.score < PAIR_LIKELY));
        assert!(pair_in(&vec![None; skin.len()]).is_none());
    }
}
