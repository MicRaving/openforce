// SPDX-License-Identifier: GPL-3.0-or-later
//! Finding a head's facial landmarks automatically (FACE-01-02): the head is drawn from the
//! front into a G-buffer, the painted face is read off the picture (eyes are the darkest blobs
//! above the nose, the lip line the darkest row between nose and chin), the profile of the
//! centre column gives the nose and chin, and every pixel found maps back to a bind position and
//! a texture coordinate. All proportions and thresholds are **ours** (FACE-01-02 lists them).

use crate::head::HeadMesh;
use crate::preview::{pos_at, rasterize, uv_at, GBuffer, PreviewMesh, Texture, View};
use crate::rig::{FaceFrame, FaceRig, Landmark, Landmarks, Overlays, Tuning, RIG_VERSION};
use crate::v3;

/// Bumped whenever the finder changes its output (4: the head counts its jaw bones,
/// FACE-02-26; 5: the painted mouth places the lip line and the lips, FACE-02-31; 6: an upper
/// lip on hair hanging over it is put back on the lip, FACE-02-34).
pub const FINDER_VERSION: u32 = 6;

/// How far the upper lip may stand in front of the mouth centre, head widths (ours, FACE-02-34:
/// over the 166 rigged heads the median is 0.012, the 95th percentile 0.06 and the highest
/// clean head 0.07; twice the 95th percentile). Beyond it the front-most surface at the lip's
/// pixel is hair hanging over the lip (the halite chief's moustache 0.15, the masked slave
/// workers 0.22).
pub const MAX_UPPER_LIP_PROUD_HW: f32 = 0.12;
/// Where such a lip is put instead: this far in front of the mouth centre (the 166 heads'
/// median, head widths).
pub const MEDIAN_UPPER_LIP_PROUD_HW: f32 = 0.012;

/// FACE-02-34: the upper lip held to the lip's own depth. The finder's front view is drawn
/// with forward along -y; a lip whose picked point stands more than [`MAX_UPPER_LIP_PROUD_HW`]
/// in front of the mouth centre keeps its height and side and takes the median depth over the
/// mouth centre, so the fit does not pull the insert's lip onto the moustache.
pub fn held_on_lip(lip: Landmark, mouth_centre: &Landmark, head_width: f32) -> Landmark {
    let proud = mouth_centre.pos[1] - lip.pos[1];
    if proud <= MAX_UPPER_LIP_PROUD_HW * head_width {
        return lip;
    }
    let mut pos = lip.pos;
    pos[1] = mouth_centre.pos[1] - MEDIAN_UPPER_LIP_PROUD_HW * head_width;
    Landmark {
        pos,
        uv: lip.uv,
        confidence: lip.confidence.min(mouth_centre.confidence),
    }
}
/// Picture size of the front view.
const SIZE: u32 = 384;

/// How far below the lip line the chin is searched, in eye-nose lengths (ours, FACE-02-21:
/// the jaw's bottom lies 0.25-0.4 head widths down, an eye-nose length is 0.2-0.3).
const CHIN_SEARCH_EN: f32 = 1.6;
/// A profile row that falls back by more than this many pixel sizes from the row above has
/// turned under the jaw (ours: a surface facing more than ~68 degrees down).
const CHIN_DROP_SLOPE: f32 = 2.5;
/// No chin ends closer than this below the lower lip, head widths (ours: the lower lip's own
/// underside also falls back steeply).
const CHIN_MIN_BELOW_LIP_HW: f32 = 0.08;
/// A chin front bulging less than this off the line from the sulcus to the jaw's bottom is
/// straight, head widths (ours: low-poly chins are one or two flat facets).
const CHIN_STRAIGHT_HW: f32 = 0.006;
/// Where the chin lies from the sulcus to the jaw's bottom on a straight chin front: the ICT
/// template's own proportion by the same rule (`chin_on_profile` on its midline profile:
/// sulcus -5.4 cm, chin -6.1, jaw bottom -7.57; checked by sf-facefit's tests).
pub const CHIN_FRACTION: f32 = 0.32;
/// On a bulging chin front, the chin is the highest row within this share of the chin's
/// protrusion over the sulcus from the most forward row (ours: a forward-tilted head's most
/// forward row is the jaw's bottom edge).
const CHIN_PLATEAU: f32 = 0.25;

/// How [`chin_on_profile`] reads a profile, in the profile's units.
#[derive(Clone, Copy, Debug)]
pub struct ChinRows {
    /// A fall back of more than this from one row to the next is the jaw's underside.
    pub drop: f32,
    /// Rows below the first that a drop or a gap may not end the chin at.
    pub min_rows: usize,
    /// A front bulging less than this is straight.
    pub straight: f32,
}

/// The chin on a midline profile (FACE-02-21, ours): `nearness[i]` is how far forward the face
/// is at the `i`-th row going down from the lower lip (`None` off the head). The chin's front
/// ends at the jaw's bottom, where the profile turns under (`drop`) or leaves the head; the
/// sulcus is the deepest row in the upper 60 % of that front; the chin is the bump below it:
/// the highest row within `CHIN_PLATEAU` of the most forward one, or, when the front is
/// straight, [`CHIN_FRACTION`] of the way from the sulcus to the jaw's bottom.
pub fn chin_on_profile(nearness: &[Option<f32>], rows: &ChinRows) -> Option<usize> {
    let mut points: Vec<(usize, f32)> = Vec::new();
    for (i, n) in nearness.iter().enumerate() {
        match (n, points.last()) {
            (Some(v), Some(&(_, prev))) if i >= rows.min_rows && *v < prev - rows.drop => break,
            (Some(v), _) if v.is_finite() => points.push((i, *v)),
            _ if i >= rows.min_rows && !points.is_empty() => break,
            _ => {}
        }
    }
    let &(menton, at_menton) = points.last()?;
    let upper = menton * 6 / 10;
    let &(sulcus, at_sulcus) = points
        .iter()
        .filter(|(i, _)| *i <= upper)
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    if menton < sulcus + 2 {
        return None;
    }
    let below: Vec<(usize, f32)> = points
        .iter()
        .copied()
        .filter(|(i, _)| *i > sulcus)
        .collect();
    let chord = |i: usize| {
        let t = (i - sulcus) as f32 / (menton - sulcus) as f32;
        at_sulcus + t * (at_menton - at_sulcus)
    };
    let bulge = below
        .iter()
        .map(|&(i, v)| v - chord(i))
        .fold(f32::MIN, f32::max);
    if bulge < rows.straight {
        let off = (CHIN_FRACTION * (menton - sulcus) as f32).round() as usize;
        return Some(sulcus + off);
    }
    let front = below.iter().map(|p| p.1).fold(f32::MIN, f32::max);
    let tolerance = CHIN_PLATEAU * (front - at_sulcus);
    below
        .iter()
        .find(|(_, v)| *v >= front - tolerance)
        .map(|p| p.0)
}

/// The skin beyond a lip is sampled this many nominal lip thicknesses from the line, and the
/// vermilion's edge searched up to its start (ours, FACE-02-21).
const SKIN_FROM: f32 = 2.8;
const SKIN_TO: f32 = 3.4;
/// Lip and skin paint closer than this (RGB distance, 0..1 channels) give no edge (ours).
const MIN_LIP_CONTRAST: f32 = 0.05;
/// The measured vermilion may be this much thinner or thicker than nominal (ours).
const VERMILION_RANGE: (f32, f32) = (0.85, 2.6);

fn rgb_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    v3::len(v3::sub(a, b))
}

fn luminance(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

/// The painted vermilion's outer edge (FACE-02-21, ours): `colours[k]` is the paint `k` rows
/// away from the lip line (going up for the upper lip, down for the lower; `None` off the
/// head), `nominal` the nominal lip thickness in rows. The search leaves the line's dark
/// paint, takes the lip's colour just past it and the skin's colour well beyond, and returns
/// the first of two rows in a row that are closer to the skin's colour than to the lip's.
/// `None` when the line, or the lip against the skin, has no contrast (beards, pale lips).
pub fn vermilion_edge(colours: &[Option<[f32; 3]>], nominal: usize) -> Option<usize> {
    let nominal = nominal.max(2) as f32;
    let mean = |from: f32, to: f32| -> Option<[f32; 3]> {
        let (a, b) = (from.round() as usize, to.round() as usize);
        let picked: Vec<[f32; 3]> = colours
            .iter()
            .enumerate()
            .filter(|(k, _)| *k >= a && *k <= b)
            .filter_map(|(_, c)| *c)
            .collect();
        (!picked.is_empty()).then(|| {
            let sum = picked.iter().fold([0.0f32; 3], |s, c| v3::add(s, *c));
            v3::scale(sum, 1.0 / picked.len() as f32)
        })
    };
    let line = luminance((*colours.first()?)?);
    let skin = mean(SKIN_FROM * nominal, SKIN_TO * nominal)?;
    let far = luminance(skin);
    if far - line < 0.02 {
        return None;
    }
    let off_line = colours
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, c)| c.is_some_and(|c| luminance(c) >= line + 0.5 * (far - line)))?
        .0;
    let lip = mean(off_line as f32, off_line as f32 + (nominal / 3.0).max(1.0))?;
    if rgb_distance(lip, skin) < MIN_LIP_CONTRAST {
        return None;
    }
    let skin_like = |k: usize| {
        colours
            .get(k)
            .copied()
            .flatten()
            .is_some_and(|c| rgb_distance(c, skin) < rgb_distance(c, lip))
    };
    let last = (SKIN_FROM * nominal) as usize;
    let edge = (off_line + 1..last).find(|k| skin_like(*k) && skin_like(k + 1))?;
    let (lo, hi) = (VERMILION_RANGE.0 * nominal, VERMILION_RANGE.1 * nominal);
    Some((edge as f32).clamp(lo, hi).round() as usize)
}

/// The lower lip's edge (FACE-02-21, ours): painted lower lips are light (lit from above) and
/// end in the shadow under the lip. `colours` as for [`vermilion_edge`], going down: the
/// darkest row past the line's own dark paint, within the vermilion's range, when it is
/// darker than the lip's light band by `MIN_LIP_CONTRAST`; else the colour rule.
pub fn shadow_below_lip(colours: &[Option<[f32; 3]>], nominal: usize) -> Option<usize> {
    let n = nominal.max(2) as f32;
    let (lo, hi) = (
        (VERMILION_RANGE.0 * n).round() as usize,
        (VERMILION_RANGE.1 * n).round() as usize,
    );
    let lum = |k: usize| colours.get(k).copied().flatten().map(luminance);
    let line = lum(0)?;
    // The light band: the brightest row between the line and the range's start.
    let (band_row, band) = (1..lo)
        .filter_map(|k| lum(k).map(|l| (k, l)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    let shadow = (band_row.max(lo)..=hi)
        .filter_map(|k| lum(k).map(|l| (k, l)))
        .min_by(|a, b| a.1.total_cmp(&b.1));
    match shadow {
        Some((k, l)) if band - l >= MIN_LIP_CONTRAST && band - line >= MIN_LIP_CONTRAST => Some(k),
        _ => vermilion_edge(colours, nominal),
    }
}

/// The edge of a lip painted as dark as its line (FACE-02-31, ours: a heroine's dark upper lip;
/// [`vermilion_edge`] steps past the line's dark paint and so past the whole lip). `colours` as
/// for [`vermilion_edge`]: the lip's colour is the mean of the first half nominal thickness off
/// the line, the skin's as there; the edge is the first of two rows closer to the skin's colour,
/// within `VERMILION_RANGE`. `None` when lip and skin do not differ by `MIN_LIP_CONTRAST` or
/// the lip is not darker than the skin.
pub fn dark_vermilion_edge(colours: &[Option<[f32; 3]>], nominal: usize) -> Option<usize> {
    let n = nominal.max(2) as f32;
    let mean = |a: usize, b: usize| -> Option<[f32; 3]> {
        let picked: Vec<[f32; 3]> = (a..=b)
            .filter_map(|k| colours.get(k).copied().flatten())
            .collect();
        (!picked.is_empty()).then(|| {
            let sum = picked.iter().fold([0.0f32; 3], |s, c| v3::add(s, *c));
            v3::scale(sum, 1.0 / picked.len() as f32)
        })
    };
    let lip = mean(1, ((0.5 * n) as usize).max(1))?;
    let skin = mean((SKIN_FROM * n) as usize, (SKIN_TO * n) as usize)?;
    if rgb_distance(lip, skin) < MIN_LIP_CONTRAST || luminance(lip) >= luminance(skin) {
        return None;
    }
    let skin_like = |k: usize| {
        colours
            .get(k)
            .copied()
            .flatten()
            .is_some_and(|c| rgb_distance(c, skin) < rgb_distance(c, lip))
    };
    let (lo, hi) = (VERMILION_RANGE.0 * n, VERMILION_RANGE.1 * n);
    let edge = (1..(SKIN_FROM * n) as usize).find(|k| skin_like(*k) && skin_like(k + 1))?;
    ((edge as f32) >= lo && (edge as f32) <= hi).then_some(edge)
}

/// The nominal lip thickness, head widths (FACE-01's `lip_thick`).
pub const NOMINAL_LIP_HW: f32 = 0.035;
/// The painted lip line is searched this far above and below the first guess, head widths
/// (ours, FACE-02-31: FACE-01's line sat 0.012 hw above the paint on `blacklonghair`, inside
/// the dark upper lip).
const LINE_REACH_HW: f32 = 0.04;
/// A row is a line by how much darker it is than the rows this far above and below, head
/// widths (ours: thinner than a lip, so a dark upper lip does not hide the line under it).
const LINE_WINDOW_HW: f32 = 0.02;
/// The centre band whose mean colour is the mouth's profile, half-width in head widths (ours,
/// FACE-02-21's three columns at +-0.03 hw).
const BAND_HW: f32 = 0.03;
/// The least darkness of the line against its window and of the line against the skin for a
/// confident painted mouth (ours: luminance 0..1).
const MIN_LINE_DARKNESS: f32 = 0.03;
const MIN_LINE_CONTRAST: f32 = 0.12;
/// The painted corners are searched between these fractions of the eye distance from the
/// middle (FACE-01's corner walk: 0.28-0.5).
const CORNER_RANGE: (f32, f32) = (0.28, 0.5);

/// The paint around a mouth, seen from the front (FACE-02-31): `rows` x `cols` samples
/// `step` head widths apart, row 0 at the top, the middle column on the face's centre line,
/// `None` off the head. `guess` is the row of the first guess at the lip line.
pub struct MouthGrid {
    pub cols: usize,
    pub rows: usize,
    pub step: f32,
    pub colours: Vec<Option<[f32; 3]>>,
    pub guess: usize,
}

impl MouthGrid {
    fn at(&self, col: usize, row: usize) -> Option<[f32; 3]> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        self.colours.get(row * self.cols + col).copied().flatten()
    }
    /// The mean colour of row `row` over the columns `half` either side of the middle.
    fn band(&self, row: usize, half: usize) -> Option<[f32; 3]> {
        let mid = self.cols / 2;
        let picked: Vec<[f32; 3]> = (mid.saturating_sub(half)..=mid + half)
            .filter_map(|c| self.at(c, row))
            .collect();
        (!picked.is_empty()).then(|| {
            let sum = picked.iter().fold([0.0f32; 3], |s, c| v3::add(s, *c));
            v3::scale(sum, 1.0 / picked.len() as f32)
        })
    }
    fn rows_of(&self, hw: f32) -> usize {
        (hw / self.step.max(1e-6)).round().max(1.0) as usize
    }
}

/// The painted mouth read off a [`MouthGrid`] (FACE-02-31, ours). Rows and columns are the
/// grid's, fractional where averaged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintedMouth {
    /// The lip line: where the lips meet.
    pub line: usize,
    /// The upper vermilion's top edge and the lower vermilion's bottom edge (rows), `None`
    /// where the paint shows no edge (FACE-02-21's rules).
    pub upper: Option<usize>,
    pub lower: Option<usize>,
    /// The corners' distance from the middle column, columns, `None` where the walk along the
    /// line found no end in range.
    pub half_width: Option<usize>,
    /// How dark the line is against the skin (luminance).
    pub contrast: f32,
    /// The line is dark against its window and the skin (an edge may be missing).
    pub line_found: bool,
    /// Line, both edges and enough contrast: the paint can place the mouth's landmarks.
    pub confident: bool,
}

/// Read the painted mouth (FACE-02-31, ours). The lip line is the darkest row of the centre
/// band (`BAND_HW`) within `LINE_REACH_HW` of the guess, and counts only when it is darker
/// than the rows `LINE_WINDOW_HW` above and below by `MIN_LINE_DARKNESS` (FACE-01's
/// darkness against rows a lip's thickness away took the middle of a dark painted upper lip for
/// the line; so did a thin window, at the dark lip's own middle). The edges are FACE-02-21's
/// ([`vermilion_edge`] up, [`shadow_below_lip`] down, on the centre band from the line). The
/// corners: walking out along the line, the last column whose line is still darker than the
/// skin above and below it by a third of the middle's darkness (as FACE-01's walk), between
/// `CORNER_RANGE` of `eye_distance` (head widths). `skin` is the luminance of the skin
/// beside the mouth.
pub fn painted_mouth(grid: &MouthGrid, eye_distance: f32, skin: f32) -> Option<PaintedMouth> {
    if grid.rows == 0 || grid.cols == 0 || grid.colours.len() != grid.rows * grid.cols {
        return None;
    }
    let band = grid.rows_of(BAND_HW);
    let window = grid.rows_of(LINE_WINDOW_HW);
    let reach = grid.rows_of(LINE_REACH_HW);
    let lum_at = |row: usize| grid.band(row, band).map(luminance);
    let darkness = |row: usize| -> Option<f32> {
        let here = lum_at(row)?;
        let above = lum_at(row.checked_sub(window)?)?;
        let below = lum_at(row + window)?;
        Some(0.5 * (above + below) - here)
    };
    let (line, line_lum) = (grid.guess.saturating_sub(reach)..=grid.guess + reach)
        .filter_map(|r| lum_at(r).map(|l| (r, l)))
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    let dark = darkness(line).unwrap_or(0.0);
    let contrast = skin - line_lum;
    let nominal = grid.rows_of(NOMINAL_LIP_HW);
    let column = |dir: i64| -> Vec<Option<[f32; 3]>> {
        let n = (SKIN_TO * nominal as f32).ceil() as i64 + 1;
        (0..=n)
            .map(|k| {
                let r = line as i64 + dir * k;
                usize::try_from(r).ok().and_then(|r| grid.band(r, band))
            })
            .collect()
    };
    let up_column = column(-1);
    let upper = vermilion_edge(&up_column, nominal)
        .or_else(|| dark_vermilion_edge(&up_column, nominal))
        .and_then(|e| line.checked_sub(e));
    let lower = shadow_below_lip(&column(1), nominal).map(|e| line + e);
    // Corners: the line's darkness against the skin two nominal thicknesses above and below.
    let mid = grid.cols / 2;
    let col_dark = |c: usize| -> f32 {
        let l = (line.saturating_sub(1)..=line + 1)
            .filter_map(|r| grid.at(c, r).map(luminance))
            .fold(f32::MAX, f32::min);
        let off = 2 * nominal;
        match (
            line.checked_sub(off).and_then(|r| grid.at(c, r)),
            grid.at(c, line + off),
        ) {
            (Some(a), Some(b)) if l < f32::MAX => 0.5 * (luminance(a) + luminance(b)) - l,
            _ => 0.0,
        }
    };
    let centre_dark = col_dark(mid).max(1e-3);
    let eye_cols = eye_distance / grid.step.max(1e-6);
    let (lo, hi) = (
        (CORNER_RANGE.0 * eye_cols) as usize,
        (CORNER_RANGE.1 * eye_cols) as usize,
    );
    let walk = |dir: i64| -> Option<usize> {
        let mut last = None;
        let mut weak = 0;
        for k in 1..=hi.min(mid) {
            let c = usize::try_from(mid as i64 + dir * k as i64).ok()?;
            if col_dark(c) < 0.35 * centre_dark {
                weak += 1;
                if weak >= 3 {
                    break;
                }
            } else {
                weak = 0;
                last = Some(k);
            }
        }
        last.filter(|k| *k >= lo)
    };
    let half_width = match (walk(1), walk(-1)) {
        (Some(a), Some(b)) => Some((a + b) / 2),
        (a, b) => a.or(b),
    };
    let line_found = dark >= MIN_LINE_DARKNESS && contrast >= MIN_LINE_CONTRAST;
    let confident = line_found && upper.is_some() && lower.is_some();
    Some(PaintedMouth {
        line,
        upper,
        lower,
        half_width,
        contrast,
        line_found,
        confident,
    })
}

/// Why no rig could be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoRig {
    NoHead,
    TooFewVertices(usize),
    NoFace,
}

/// The finder's working picture: G-buffer, colour and luminance of the head seen from the front.
pub struct FrontView {
    pub view: View,
    pub mesh: PreviewMesh,
    pub g: GBuffer,
    pub rgb: Vec<[f32; 3]>,
}

impl FrontView {
    fn idx(&self, x: i32, y: i32) -> Option<usize> {
        (x >= 0 && y >= 0 && x < SIZE as i32 && y < SIZE as i32)
            .then(|| (y as usize) * (SIZE as usize) + x as usize)
    }
    fn covered(&self, x: i32, y: i32) -> bool {
        self.g.at(x, y).is_some()
    }
    fn lum(&self, x: i32, y: i32) -> Option<f32> {
        if !self.covered(x, y) {
            return None;
        }
        let c = self.rgb.get(self.idx(x, y)?)?;
        Some(0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2])
    }
    fn colour(&self, x: i32, y: i32) -> Option<[f32; 3]> {
        if !self.covered(x, y) {
            return None;
        }
        self.rgb.get(self.idx(x, y)?).copied()
    }
    /// Mean luminance over a box, ignoring background pixels.
    fn box_lum(&self, cx: i32, cy: i32, rx: i32, ry: i32) -> Option<f32> {
        let mut sum = 0.0;
        let mut n = 0;
        for y in cy - ry..=cy + ry {
            for x in cx - rx..=cx + rx {
                if let Some(l) = self.lum(x, y) {
                    sum += l;
                    n += 1;
                }
            }
        }
        (n > 0).then(|| sum / n as f32)
    }
    fn mean_colour(&self, cx: i32, cy: i32, r: i32) -> Option<[f32; 3]> {
        let mut s = [0.0f32; 3];
        let mut n = 0;
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                if let Some(c) = self.colour(x, y) {
                    s = v3::add(s, c);
                    n += 1;
                }
            }
        }
        (n > 0).then(|| v3::scale(s, 1.0 / n as f32))
    }
    /// Nearness (larger = more forward) at a pixel.
    fn depth(&self, x: i32, y: i32) -> Option<f32> {
        if !self.covered(x, y) {
            return None;
        }
        self.g.depth.get(self.idx(x, y)?).copied()
    }
    fn landmark(&self, x: i32, y: i32, confidence: f32) -> Option<Landmark> {
        let (t, b) = self.g.at(x, y)?;
        Some(Landmark {
            pos: pos_at(&self.mesh, t, b)?,
            uv: uv_at(&self.mesh, t, b),
            confidence,
        })
    }
    /// [`Self::landmark`] at the drawn pixel nearest to (x, y), ring by ring out to
    /// [`NEAR_PX`] (a fixed order, so the result is deterministic).
    fn landmark_near(&self, x: i32, y: i32, confidence: f32) -> Option<Landmark> {
        if let Some(l) = self.landmark(x, y, confidence) {
            return Some(l);
        }
        for r in 1..=NEAR_PX {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) == r {
                        if let Some(l) = self.landmark(x + dx, y + dy, confidence) {
                            return Some(l);
                        }
                    }
                }
            }
        }
        None
    }
    fn row_of_z(&self, z: f32) -> i32 {
        self.view
            .project([self.view.centre[0], self.view.centre[1], z], SIZE)[1] as i32
    }
    fn col_of_x(&self, x: f32) -> i32 {
        self.view
            .project([x, self.view.centre[1], self.view.centre[2]], SIZE)[0] as i32
    }
}

/// Draw the head-bone triangles from the front (`-y` looking at the face) with the texture.
pub fn front_view(head: &HeadMesh, texture: Option<&Texture<'_>>) -> Option<FrontView> {
    let (lo, hi) = head.head_box()?;
    let w = |i: u32| head.head_weight.get(i as usize).copied().unwrap_or(0.0);
    let triangles: Vec<[u32; 3]> = head
        .triangles
        .iter()
        .filter(|t| (w(t[0]) + w(t[1]) + w(t[2])) / 3.0 >= 0.5)
        .copied()
        .collect();
    let mesh = PreviewMesh {
        positions: head.positions.clone(),
        uvs: head.uvs.clone(),
        triangles,
    };
    let centre = v3::scale(v3::add(lo, hi), 0.5);
    let half = 0.55 * (hi[2] - lo[2]).max(hi[0] - lo[0]);
    let view = View {
        azimuth_deg: 0.0,
        centre,
        half_extent: half,
    };
    let g = rasterize(&mesh, view, SIZE);
    let mut rgb = vec![[0.0f32; 3]; (SIZE * SIZE) as usize];
    for y in 0..SIZE as i32 {
        for x in 0..SIZE as i32 {
            let Some((t, b)) = g.at(x, y) else { continue };
            let c = match (texture, uv_at(&mesh, t, b)) {
                (Some(tex), Some(uv)) => {
                    let s = tex.sample(uv[0], uv[1]);
                    [
                        f32::from(s[0]) / 255.0,
                        f32::from(s[1]) / 255.0,
                        f32::from(s[2]) / 255.0,
                    ]
                }
                _ => [0.5, 0.5, 0.5],
            };
            if let Some(p) = rgb.get_mut((y as usize) * (SIZE as usize) + x as usize) {
                *p = c;
            }
        }
    }
    Some(FrontView { view, mesh, g, rgb })
}

/// Find the landmarks and build a rig. `source_hash` is the mesh file's FNV-1a 64.
///
/// A mesh the built-in overrides reject (a mask, a full helmet, `reject` in `overrides.json`) gets
/// [`NoRig::NoFace`] here, before either search: every caller honours a reject (FACE-02-72).
///
/// First the painted finder of FACE-01-02 (the face looks along `-y`, the nose in the middle
/// 60 % of the head's height, every landmark on a drawn pixel). When it finds no face, the wide
/// search (FACE-02-23) runs: every nose ridge of the centre column a candidate, a landmark on the
/// nearest drawn pixel, only a face's [`Proportions`] taken, the best by [`wide_score`]. Heads
/// the painted finder rigs keep exactly the rig they had.
pub fn find_rig(
    stem: &str,
    source_hash: u64,
    head: &HeadMesh,
    texture: Option<&Texture<'_>>,
) -> Result<FaceRig, NoRig> {
    if crate::overrides::built_in(stem)
        .ok()
        .flatten()
        .is_some_and(|o| o.rejected())
    {
        return Err(NoRig::NoFace);
    }
    match find_facing(stem, source_hash, head, texture, Search::Painted) {
        Err(NoRig::NoFace) => search_wide(stem, source_hash, head, texture),
        found => found.map(|(_, rig)| rig),
    }
}

/// How [`find_facing`] looks for the face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Search {
    /// FACE-01-02 as it was: one nose row, exact pixels.
    Painted,
    /// FACE-02-23: every nose candidate, landmarks on the nearest drawn pixel.
    Wide,
}

/// The wide search's landmark confidences are at most this (ours: under
/// `coverage::MIN_CONFIDENCE`, so a wide find needs a reviewed `include`).
pub const WIDE_CONFIDENCE: f32 = 0.45;
/// The wide search's nose candidates: the most protruding local maxima of the centre profile
/// between 5 % and 95 % of the head's height, at most this many (ours).
const NOSE_CANDIDATES: usize = 6;
/// A landmark whose pixel is not drawn (a modelled mouth gap, an eye hole) takes the nearest
/// drawn pixel within this many pixels of the 384 px view in the wide search (ours: ~1 % of
/// the head).
const NEAR_PX: i32 = 4;
/// The least [`wide_score`] the wide search accepts (ours: both eyes or the mouth must have
/// been seen with some contrast).
pub const MIN_WIDE_SCORE: f32 = 0.5;

/// The wide search's ranking of a rig: the eyes' and the lip line's confidences, less twice
/// the eyes' asymmetry about the nose (the offset of their midpoint from the nose's column in
/// eye distances). Ours.
pub fn wide_score(rig: &FaceRig) -> f32 {
    let l = &rig.landmarks;
    let right = v3::normalize(rig.frame.right);
    let side = |p: [f32; 3]| v3::dot(v3::sub(p, l.nose_tip.pos), right);
    let (a, b) = (side(l.eye_left.pos), side(l.eye_right.pos));
    let span = (a - b).abs().max(1e-6);
    let asym = (0.5 * (a + b)).abs() / span;
    l.eye_left.confidence + l.mouth_centre.confidence - 2.0 * asym
}

/// A rig's proportions in its own frame, in eye distances (FACE-02-23): how far the eyes'
/// midpoint is off the nose's column, how high the eyes are above the nose tip, how far the lip
/// line is below it, and how far the nose tip stands in front of the eyes and of the mouth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Proportions {
    pub asymmetry: f32,
    pub eyes_above_nose: f32,
    pub mouth_below_nose: f32,
    pub nose_before_eyes: f32,
    pub nose_before_mouth: f32,
}

impl Proportions {
    /// Whether these are a face's proportions (FACE-02-23; ours, the range of twelve rigged
    /// heads - bald and old heroes, heroines, Rohen, Raith, dwarves, clan chiefs, ice elves - with
    /// a margin): the eyes on both sides of the nose, above it, the lip line below it, the nose
    /// in front of the eyes. A belt, a helmet's crest or a hair lock read as a face fails it.
    pub fn plausible(&self) -> bool {
        self.asymmetry <= 0.15
            && (0.35..=1.3).contains(&self.eyes_above_nose)
            && (0.18..=1.4).contains(&self.mouth_below_nose)
            && (0.1..=1.15).contains(&self.nose_before_eyes)
            && (-0.5..=0.7).contains(&self.nose_before_mouth)
    }

    /// Measure a rig.
    pub fn of(rig: &FaceRig) -> Self {
        let l = &rig.landmarks;
        let f = &rig.frame;
        let (right, up, fwd) = (
            v3::normalize(f.right),
            v3::normalize(f.up),
            v3::normalize(f.forward),
        );
        let rel = |p: [f32; 3], axis: [f32; 3]| v3::dot(v3::sub(p, l.nose_tip.pos), axis);
        let span = (rel(l.eye_left.pos, right) - rel(l.eye_right.pos, right))
            .abs()
            .max(1e-6);
        let eyes = v3::scale(v3::add(l.eye_left.pos, l.eye_right.pos), 0.5);
        Self {
            asymmetry: rel(eyes, right).abs() / span,
            eyes_above_nose: rel(eyes, up) / span,
            mouth_below_nose: -rel(l.mouth_centre.pos, up) / span,
            nose_before_eyes: -rel(eyes, fwd) / span,
            nose_before_mouth: -rel(l.mouth_centre.pos, fwd) / span,
        }
    }
}

/// The wide search (the head as it lies, the face along `-y`). A turned head was tried and
/// dropped: on a dryad turned by 90 degrees the side view's hair passed for a face first.
fn search_wide(
    stem: &str,
    source_hash: u64,
    head: &HeadMesh,
    texture: Option<&Texture<'_>>,
) -> Result<FaceRig, NoRig> {
    let (score, mut rig) = find_facing(stem, source_hash, head, texture, Search::Wide)?;
    if score < MIN_WIDE_SCORE {
        return Err(NoRig::NoFace);
    }
    // Not trusted without review: FACE-01's `coverage::trust` refuses the rig unless the
    // mesh's override includes it.
    let l = &mut rig.landmarks;
    for m in [
        &mut l.mouth_centre,
        &mut l.mouth_left,
        &mut l.mouth_right,
        &mut l.upper_lip,
        &mut l.lower_lip,
        &mut l.eye_left,
        &mut l.eye_right,
    ] {
        m.confidence = m.confidence.min(WIDE_CONFIDENCE);
    }
    Ok(rig)
}

/// One search of the head as it lies (the face along `-y`): the rig and its [`wide_score`].
fn find_facing(
    stem: &str,
    source_hash: u64,
    head: &HeadMesh,
    texture: Option<&Texture<'_>>,
    search: Search,
) -> Result<(f32, FaceRig), NoRig> {
    let n = head.head_vertex_count();
    if n == 0 {
        return Err(NoRig::NoHead);
    }
    if n < 24 {
        return Err(NoRig::TooFewVertices(n));
    }
    let fv = front_view(head, texture).ok_or(NoRig::NoHead)?;
    let (lo, hi) = head.head_box().ok_or(NoRig::NoHead)?;
    let height = hi[2] - lo[2];
    let cx = 0.5 * (lo[0] + hi[0]);
    // Robust width: twice the 80th percentile of |x - cx| over head vertices (long elf ears and
    // helmet wings would inflate the plain box).
    let mut dx: Vec<f32> = head
        .positions
        .iter()
        .zip(&head.head_weight)
        .filter(|(_, w)| **w >= 0.5)
        .map(|(p, _)| (p[0] - cx).abs())
        .collect();
    dx.sort_by(f32::total_cmp);
    let head_width = 2.0 * dx.get(dx.len() * 8 / 10).copied().unwrap_or(0.08);
    let px = 1.0 / fv.view.unit_per_pixel(SIZE);
    let col0 = fv.col_of_x(cx);

    let profile = |row: i32| -> Option<f32> {
        (col0 - 1..=col0 + 1)
            .filter_map(|x| fv.depth(x, row))
            .fold(None, |m: Option<f32>, d| Some(m.map_or(d, |m| m.max(d))))
    };

    // An eye candidate: a blob dark against its surround with a strong local contrast (dark
    // iris beside light sclera).
    let rx = ((0.035 * head_width * px) as i32).max(1);
    let ry = (rx / 2).max(1);
    let blob_score = |x: i32, y: i32| -> Option<f32> {
        if !(fv.covered(x - 3 * rx, y) && fv.covered(x + 3 * rx, y)) {
            return None;
        }
        let inner = fv.box_lum(x, y, rx, ry)?;
        let outer = fv.box_lum(x, y, 3 * rx, 3 * ry)?;
        let mut var = 0.0f32;
        let mut n = 0;
        for yy in y - ry..=y + ry {
            for xx in x - 2 * rx..=x + 2 * rx {
                if let Some(l) = fv.lum(xx, yy) {
                    var += (l - outer) * (l - outer);
                    n += 1;
                }
            }
        }
        let sd = if n > 0 { (var / n as f32).sqrt() } else { 0.0 };
        Some(inner - 0.7 * outer - 0.6 * sd)
    };
    let side_cols = |sign: f32| {
        let (a, b) = (
            fv.col_of_x(cx + sign * 0.13 * head_width),
            fv.col_of_x(cx + sign * 0.40 * head_width),
        );
        (a.min(b), a.max(b))
    };
    let best_on_row = |y: i32, cols: (i32, i32)| -> Option<(i32, f32)> {
        let mut best: Option<(i32, f32)> = None;
        for x in cols.0..=cols.1 {
            if let Some(s) = blob_score(x, y) {
                if best.is_none_or(|b| s < b.1) {
                    best = Some((x, s));
                }
            }
        }
        best
    };
    // Nose tip: the centre point that sticks out most against the face beside it (depth at the
    // centre minus the depth 0.12 head widths to either side), between 20 % and 80 % of the
    // head's height. Hair, helmets and brows are broad; the nose is the one narrow ridge.
    let side_off = (0.12 * head_width * px) as i32;
    let protrusion = |row: i32| -> Option<f32> {
        let c = profile(row)?;
        let l = fv.depth(col0 - side_off, row)?;
        let r = fv.depth(col0 + side_off, row)?;
        Some(c - 0.5 * (l + r))
    };
    let (row_top, row_bottom) = (
        fv.row_of_z(lo[2] + 0.80 * height),
        fv.row_of_z(lo[2] + 0.20 * height),
    );
    let nose_rows: Vec<i32> = match search {
        Search::Painted => {
            let mut nose_row = None;
            let mut nose_p = f32::MIN;
            for row in row_top..=row_bottom {
                if let Some(p) = protrusion(row) {
                    if p > nose_p {
                        nose_p = p;
                        nose_row = Some(row);
                    }
                }
            }
            vec![nose_row.ok_or(NoRig::NoFace)?]
        }
        Search::Wide => {
            // Every local maximum of the protrusion (rows of the same ridge within two
            // pixels count once), the most protruding first.
            let (top, bottom) = (
                fv.row_of_z(lo[2] + 0.95 * height),
                fv.row_of_z(lo[2] + 0.05 * height),
            );
            let p: Vec<(i32, f32)> = (top..=bottom)
                .filter_map(|r| protrusion(r).map(|p| (r, p)))
                .collect();
            let mut peaks: Vec<(i32, f32)> = p
                .iter()
                .enumerate()
                .filter(|(k, (_, v))| {
                    let lo_k = k.saturating_sub(2);
                    p.get(lo_k..(k + 3).min(p.len()))
                        .is_some_and(|w| w.iter().all(|(_, o)| o <= v))
                })
                .map(|(_, rv)| *rv)
                .collect();
            peaks.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            let mut rows: Vec<i32> = Vec::new();
            for (r, _) in peaks {
                if rows.iter().all(|o| (o - r).abs() > 2) {
                    rows.push(r);
                }
            }
            rows.truncate(NOSE_CANDIDATES);
            rows
        }
    };
    // A landmark on its pixel; the wide search takes the nearest drawn pixel.
    let pick = |x: i32, y: i32, confidence: f32| match search {
        Search::Painted => fv.landmark(x, y, confidence),
        Search::Wide => fv.landmark_near(x, y, confidence),
    };
    let from_nose = |nose_row: i32| -> Result<FaceRig, NoRig> {
        let nose = pick(col0, nose_row, 0.8).ok_or(NoRig::NoFace)?;

        // Eyes: both on one row, from 3 % to 30 % of the head's height above the nose tip.
        let (band_top, band_bottom) = (
            fv.row_of_z(nose.pos[2] + 0.30 * height),
            fv.row_of_z(nose.pos[2] + 0.03 * height),
        );
        let (lc, rc) = (side_cols(1.0), side_cols(-1.0));
        let mut eyes: Option<(i32, i32, i32, f32)> = None;
        for y in band_top..=band_bottom {
            if let (Some(l), Some(r)) = (best_on_row(y, lc), best_on_row(y, rc)) {
                let s = l.1 + r.1;
                if eyes.is_none_or(|e| s < e.3) {
                    eyes = Some((l.0, r.0, y, s));
                }
            }
        }
        let (exl, exr, eye_row, _) = eyes.ok_or(NoRig::NoFace)?;
        let el = fv.box_lum(exl, eye_row, rx, ry).map(|l| (exl, eye_row, l));
        let er = fv.box_lum(exr, eye_row, rx, ry).map(|l| (exr, eye_row, l));

        let skin = fv
            .box_lum(col0, (eye_row + nose_row) / 2, 3, 3)
            .unwrap_or(0.5);
        let (eye_left, eye_right, eye_conf) = match (el, er) {
            (Some(l), Some(r)) => {
                let contrast = (skin - 0.5 * (l.2 + r.2)).max(0.0);
                let conf = (contrast / 0.25).clamp(0.0, 1.0);
                (
                    pick(l.0, eye_row, conf).ok_or(NoRig::NoFace)?,
                    pick(r.0, eye_row, conf).ok_or(NoRig::NoFace)?,
                    conf,
                )
            }
            _ => return Err(NoRig::NoFace),
        };
        let eye_z = 0.5 * (eye_left.pos[2] + eye_right.pos[2]);
        let l_en = (eye_z - nose.pos[2]).max(0.08 * height);

        // Lip line: from 0.3 to 1.5 eye-nose lengths below the nose tip, the row that is darkest
        // against the rows a lip's thickness above and below it, consistently across five columns
        // spanning the mouth (a nostril's shadow is dark at two spots, not along a line).
        let strip = ((0.05 * head_width * px) as i32).max(1);
        let lip_thick = ((0.035 * head_width * px) as i32).max(2);
        let (m0, m1) = (
            fv.row_of_z(nose.pos[2] - 0.3 * l_en),
            fv.row_of_z(nose.pos[2] - 1.5 * l_en),
        );
        let span = 0.09 * head_width * px;
        let lineness = |row: i32| -> Option<f32> {
            let mut worst = f32::MAX;
            for k in -2..=2 {
                let x = col0 + (k as f32 * span / 2.0) as i32;
                let here = fv.box_lum(x, row, 1, 0)?;
                let above = fv.box_lum(x, row - lip_thick, 1, 1)?;
                let below = fv.box_lum(x, row + lip_thick, 1, 1)?;
                worst = worst.min(0.5 * (above + below) - here);
            }
            Some(worst)
        };
        // Lips are redder than the skin around them (the nose's shadow is not): the redness of the
        // band one lip-thickness above and below the line, against the cheek's, adds to the score.
        let redness = |x: i32, y: i32, r: i32| -> Option<f32> {
            let c = fv.mean_colour(x, y, r)?;
            Some(c[0] - 0.5 * (c[1] + c[2]))
        };
        let cheek_red = redness(
            col0 + (0.25 * head_width * px) as i32,
            (nose_row + m0) / 2,
            2,
        )
        .unwrap_or(0.0);
        let score = |row: i32| -> Option<f32> {
            let line = lineness(row)?;
            let lips = 0.5
                * (redness(col0, row - lip_thick, 1).unwrap_or(cheek_red)
                    + redness(col0, row + lip_thick, 1).unwrap_or(cheek_red));
            Some(line + 0.8 * (lips - cheek_red))
        };
        let mut line: Option<(i32, f32)> = None;
        for row in m0..=m1 {
            if let Some(s) = score(row) {
                if line.is_none_or(|b| s > b.1) {
                    line = Some((row, s));
                }
            }
        }
        let mouth_row = line.map_or((m0 + m1) / 2, |l| l.0);
        // FACE-02-31: the painted mouth read round that line; where it is confident its line
        // is the lip line and its edges place the lips (`painted_lips`, rows).
        let eye_dist_hw = (eye_left.pos[0] - eye_right.pos[0]).abs() / head_width.max(1e-6);
        let cheeks = [1.0f32, -1.0]
            .iter()
            .filter_map(|s| fv.box_lum(col0 + (s * 0.25 * head_width * px) as i32, mouth_row, 2, 2))
            .collect::<Vec<f32>>();
        let cheek_lum =
            (!cheeks.is_empty()).then(|| cheeks.iter().sum::<f32>() / cheeks.len() as f32);
        let painted = cheek_lum.and_then(|skin| {
            let half_cols = (0.2 * head_width * px).round().max(1.0) as i32;
            let half_rows = (0.2 * head_width * px).round().max(1.0) as i32;
            let top = mouth_row - half_rows;
            let (cols, rows) = (2 * half_cols + 1, 2 * half_rows + 1);
            let colours = (0..rows)
                .flat_map(|j| (0..cols).map(move |i| (i, j)))
                .map(|(i, j)| fv.colour(col0 - half_cols + i, top + j))
                .collect();
            let grid = MouthGrid {
                cols: cols as usize,
                rows: rows as usize,
                step: 1.0 / (px * head_width).max(1e-6),
                colours,
                guess: half_rows as usize,
            };
            let m = painted_mouth(&grid, eye_dist_hw, skin)?;
            m.confident.then(|| {
                let row = |r: usize| top + r as i32;
                (
                    row(m.line),
                    m.upper.map(row).unwrap_or(row(m.line)),
                    m.lower.map(row).unwrap_or(row(m.line)),
                )
            })
        });
        let mouth_row = painted.map_or(mouth_row, |p| p.0);
        let line_lum = fv.box_lum(col0, mouth_row, strip, 0).unwrap_or(skin);

        // Chin (FACE-02-21): the chin bump on the centre profile below the lower lip
        // (`chin_on_profile`), not the jaw's bottom edge and not the lower lip's underside.
        let mouth_z = pick(col0, mouth_row, 0.0).map_or(nose.pos[2] - 0.6 * l_en, |m| m.pos[2]);
        let (r0, r1) = (
            mouth_row + lip_thick,
            fv.row_of_z(mouth_z - CHIN_SEARCH_EN * l_en),
        );
        let nearness: Vec<Option<f32>> = (r0..=r1).map(profile).collect();
        let unit = fv.view.unit_per_pixel(SIZE);
        let chin_rows = ChinRows {
            drop: CHIN_DROP_SLOPE * unit,
            min_rows: (CHIN_MIN_BELOW_LIP_HW * head_width / unit) as usize,
            straight: CHIN_STRAIGHT_HW * head_width,
        };
        let (chin_row, chin_conf) = match chin_on_profile(&nearness, &chin_rows) {
            Some(i) => (r0 + i as i32, 0.6),
            None => (fv.row_of_z(mouth_z - 0.7 * l_en), 0.2),
        };
        let chin = pick(col0, chin_row, chin_conf)
            .or_else(|| pick(col0, chin_row - 2, 0.2))
            .ok_or(NoRig::NoFace)?;
        let around = |dy: i32| fv.box_lum(col0, mouth_row + dy, strip, 1).unwrap_or(skin);
        let line_contrast =
            (0.5 * (around(-2 * lip_thick) + around(2 * lip_thick)) - line_lum).max(0.0);
        let mouth_conf = (line_contrast / 0.15).clamp(0.0, 1.0);
        let mouth_centre = pick(col0, mouth_row, mouth_conf).ok_or(NoRig::NoFace)?;
        // Corners: walk out along the line while it stays darker than the skin above and below.
        let darkness = |x: i32| -> f32 {
            let line = (-1..=1)
                .filter_map(|d| fv.lum(x, mouth_row + d))
                .fold(f32::MAX, f32::min);
            let above = fv.box_lum(x, mouth_row - 2 * lip_thick, 1, 1);
            let below = fv.box_lum(x, mouth_row + 2 * lip_thick, 1, 1);
            match (above, below) {
                (Some(a), Some(b)) if line < f32::MAX => 0.5 * (a + b) - line,
                _ => 0.0,
            }
        };
        let eye_dist_px = (eye_left.pos[0] - eye_right.pos[0]).abs() * px;
        let centre_dark = darkness(col0).max(1e-3);
        let corner = |dir: i32| -> i32 {
            let min_off = (0.28 * eye_dist_px) as i32;
            let max_off = (0.50 * eye_dist_px) as i32;
            let mut off = min_off;
            let mut weak = 0;
            let mut k = 1;
            while k <= max_off {
                if darkness(col0 + dir * k) < 0.35 * centre_dark {
                    weak += 1;
                    if weak >= 3 {
                        off = (k - 3).max(min_off);
                        break;
                    }
                } else {
                    weak = 0;
                    off = k.max(min_off);
                }
                k += 1;
            }
            col0 + dir * off.min(max_off)
        };
        let (cl, cr) = (corner(1), corner(-1));
        let mouth_left = pick(cl, mouth_row, mouth_conf).ok_or(NoRig::NoFace)?;
        let mouth_right = pick(cr, mouth_row, mouth_conf).ok_or(NoRig::NoFace)?;
        // Lips (FACE-02-21): half way from the line to the painted vermilion's edge, measured on
        // the mean of three columns across the mouth's middle; one nominal thickness off the line
        // where the paint shows no edge.
        let lip_cols = ((0.03 * head_width * px) as i32).max(1);
        let lip_column = |dir: i32| -> Vec<Option<[f32; 3]>> {
            let reach = (SKIN_TO * lip_thick as f32).ceil() as i32 + 1;
            (0..=reach)
                .map(|k| {
                    let y = mouth_row + dir * k;
                    let picked: Vec<[f32; 3]> = [-lip_cols, 0, lip_cols]
                        .iter()
                        .filter_map(|dx| fv.colour(col0 + dx, y))
                        .collect();
                    (!picked.is_empty()).then(|| {
                        let sum = picked.iter().fold([0.0f32; 3], |s, c| v3::add(s, *c));
                        v3::scale(sum, 1.0 / picked.len() as f32)
                    })
                })
                .collect()
        };
        let lip_at = |dir: i32| -> i32 {
            let column = lip_column(dir);
            let edge = if dir > 0 {
                shadow_below_lip(&column, lip_thick as usize)
            } else {
                vermilion_edge(&column, lip_thick as usize)
            };
            let half = edge.map_or(lip_thick, |edge| (edge as i32 + 1) / 2);
            mouth_row + dir * half.max(1)
        };
        // FACE-02-31: a confident painted mouth puts each lip half way to its painted edge.
        let (upper_row, lower_row) = match painted {
            Some((line, upper, lower)) => ((line + upper) / 2, (line + lower + 1) / 2),
            None => (lip_at(-1), lip_at(1)),
        };
        let upper_lip = held_on_lip(
            pick(col0, upper_row, mouth_conf).unwrap_or(mouth_centre),
            &mouth_centre,
            head_width,
        );
        let lower_lip = pick(col0, lower_row, mouth_conf).unwrap_or(mouth_centre);
        // The mouth lens keeps FACE-01's nominal lip (its shape is tuned on that, FACE-01-06).
        let lens_lip = pick(col0, mouth_row + lip_thick, mouth_conf).unwrap_or(mouth_centre);

        // Jaw hinge: centre plane, a fifth of the eye-nose length above the nose tip, 45 % of the
        // head's depth behind the nose (in front of the ears).
        let depth = hi[1] - lo[1];
        let jaw_pivot = Landmark {
            pos: [cx, nose.pos[1] + 0.45 * depth, nose.pos[2] + 0.2 * l_en],
            uv: None,
            confidence: 0.3,
        };

        let overlays = texture.and_then(|_| {
            let c = mouth_centre.uv?;
            let r = mouth_left.uv?;
            let d = lens_lip.uv?;
            let half = [r[0] - c[0], r[1] - c[1]];
            let down = [d[0] - c[0], d[1] - c[1]];
            let eye_r_px = (0.13 * eye_dist_px) as i32;
            // The eye's UV radius from the texture distance to points one radius to either side;
            // the smaller one, so an edge that lands on another UV island cannot inflate it, and
            // never more than half the mouth's UV half-width (an eye is about a third of it).
            let mouth_half = (half[0] * half[0] + half[1] * half[1]).sqrt();
            let eye_uv = |e: &Landmark, x: i32, y: i32| -> Option<[f32; 3]> {
                let c = e.uv?;
                let dist = |dx: i32| {
                    fv.landmark(x + dx, y, 0.0)
                        .and_then(|l| l.uv)
                        .map(|q| ((q[0] - c[0]).powi(2) + (q[1] - c[1]).powi(2)).sqrt())
                };
                let r = match (dist(eye_r_px), dist(-eye_r_px)) {
                    (Some(a), Some(b)) => a.min(b),
                    (Some(a), None) | (None, Some(a)) => a,
                    (None, None) => 0.33 * mouth_half,
                };
                Some([c[0], c[1], r.min(0.5 * mouth_half)])
            };
            let ey = el.map(|l| l.1)?;
            let lid = fv
                .mean_colour(el?.0, ey - 2 * eye_r_px.max(1), (eye_r_px / 2).max(1))
                .unwrap_or([0.6, 0.45, 0.4]);
            let lip = fv
                .mean_colour(col0, mouth_row + lip_thick, 1)
                .unwrap_or([0.5, 0.3, 0.3]);
            Some(Overlays {
                mouth_uv_centre: c,
                mouth_uv_half_width: half,
                mouth_uv_down: down,
                eye_left_uv: eye_uv(&eye_left, el?.0, ey)?,
                eye_right_uv: eye_uv(&eye_right, er?.0, er?.1)?,
                lid_colour: v3::scale(lid, 0.9),
                lip_colour: lip,
            })
        });
        let _ = eye_conf;
        Ok(FaceRig {
            version: RIG_VERSION,
            mesh: stem.to_string(),
            source_hash,
            face_submesh: head.face_submesh.unwrap_or(0),
            face_texture: head.face_texture.clone(),
            frame: FaceFrame {
                right: [1.0, 0.0, 0.0],
                up: [0.0, 0.0, 1.0],
                forward: [0.0, -1.0, 0.0],
            },
            head_width,
            landmarks: Landmarks {
                nose_tip: nose,
                chin,
                mouth_centre,
                mouth_left,
                mouth_right,
                upper_lip,
                lower_lip,
                eye_left,
                eye_right,
                jaw_pivot,
            },
            overlays,
            tuning: Tuning::default(),
            finder_version: FINDER_VERSION,
        })
    };
    let mut best: Option<(f32, FaceRig)> = None;
    let mut last = NoRig::NoFace;
    for row in nose_rows {
        match from_nose(row) {
            Ok(rig) => {
                let score = wide_score(&rig);
                if search == Search::Wide && !Proportions::of(&rig).plausible() {
                    continue;
                }
                if best.as_ref().is_none_or(|b| score > b.0) {
                    best = Some((score, rig));
                }
            }
            Err(e) => last = e,
        }
    }
    best.ok_or(last)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod wide_tests {
    use super::*;

    fn lm(p: [f32; 3]) -> Landmark {
        Landmark {
            pos: p,
            uv: None,
            confidence: 1.0,
        }
    }

    /// A face toward -y, eyes 0.06 apart (as `tests/rig.rs`' hand rig).
    fn rig() -> FaceRig {
        FaceRig {
            version: RIG_VERSION,
            mesh: "test".into(),
            source_hash: 1,
            face_submesh: 0,
            face_texture: None,
            frame: FaceFrame {
                right: [1.0, 0.0, 0.0],
                up: [0.0, 0.0, 1.0],
                forward: [0.0, -1.0, 0.0],
            },
            head_width: 0.16,
            landmarks: Landmarks {
                nose_tip: lm([0.0, -0.10, 0.02]),
                chin: lm([0.0, -0.08, -0.07]),
                mouth_centre: lm([0.0, -0.085, -0.02]),
                mouth_left: lm([0.025, -0.08, -0.02]),
                mouth_right: lm([-0.025, -0.08, -0.02]),
                upper_lip: lm([0.0, -0.088, -0.014]),
                lower_lip: lm([0.0, -0.088, -0.026]),
                eye_left: lm([0.03, -0.07, 0.06]),
                eye_right: lm([-0.03, -0.07, 0.06]),
                jaw_pivot: lm([0.0, -0.01, 0.03]),
            },
            overlays: None,
            tuning: Tuning::default(),
            finder_version: FINDER_VERSION,
        }
    }

    #[test]
    fn a_face_has_a_faces_proportions() {
        let p = Proportions::of(&rig());
        assert!(p.asymmetry < 1e-6);
        assert!((p.eyes_above_nose - 0.04 / 0.06).abs() < 1e-4);
        assert!((p.mouth_below_nose - 0.04 / 0.06).abs() < 1e-4);
        assert!((p.nose_before_eyes - 0.03 / 0.06).abs() < 1e-4);
        assert!(p.plausible());
    }

    #[test]
    fn eyes_below_the_nose_or_to_one_side_are_no_face() {
        let mut low = rig();
        low.landmarks.eye_left.pos[2] = 0.0;
        low.landmarks.eye_right.pos[2] = 0.0;
        assert!(!Proportions::of(&low).plausible());
        let mut aside = rig();
        aside.landmarks.eye_left.pos[0] += 0.03;
        aside.landmarks.eye_right.pos[0] += 0.03;
        assert!(!Proportions::of(&aside).plausible());
        // A nose behind the eyes (a helmet's ridge read as eyes).
        let mut flat = rig();
        flat.landmarks.nose_tip.pos[1] = -0.06;
        assert!(!Proportions::of(&flat).plausible());
    }

    fn load(stem: &str) -> Option<(HeadMesh, Option<sf_image::DecodedImage>)> {
        let root = std::path::PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS")?);
        let b20 = root.join("skinning").join("b20");
        let msb =
            sf_assets::MsbDocument::parse(&std::fs::read(b20.join(format!("{stem}.msb"))).ok()?)
                .ok()?;
        let bsi = sf_assets::BsiDocument::load(&b20.join(format!("{stem}.bsi"))).ok()?;
        let bor = sf_assets::BorDocument::load(&root.join("animation").join(format!("{stem}.bor")))
            .ok()?;
        let head = HeadMesh::extract(&msb, &bsi, &bor);
        let tex = head.face_texture.as_ref().and_then(|n| {
            let bytes = std::fs::read(root.join("texture").join(format!("{n}.dds"))).ok()?;
            sf_image::decode_dds(&bytes).ok()
        });
        Some((head, tex))
    }

    fn find(
        stem: &str,
        head: &HeadMesh,
        tex: Option<&sf_image::DecodedImage>,
    ) -> Result<FaceRig, NoRig> {
        let t = tex.map(|d| Texture {
            width: d.width,
            height: d.height,
            rgba: &d.pixels,
        });
        find_rig(stem, 0, head, t.as_ref())
    }

    /// FACE-02-23 on shipped heads (skipped without `SPELLFORCE_CORPUS`): the wide search finds
    /// the dryad with a face's proportions and capped confidences; a reviewed mask is not
    /// searched; a head the painted finder rigs keeps its painted rig. FACE-02-26: the "mouth gap"
    /// that lost the dryad to the painted finder was her jaw cut off the head (`Bone09`); with
    /// the jaw counted the painted finder rigs her, and that rig is the one kept.
    ///
    /// RETIRED in part (lane heads200, 2026-12-26, FACE-02-72): that she is rigged under her own
    /// name. She and her ghost keep the shipped head without a moving mouth (`reject` in
    /// `overrides.json`, the lead's decision), which both searches honour. What the finder does
    /// with such a head is still checked, under a name no list knows.
    #[test]
    fn the_wide_search_finds_the_dryad_and_leaves_masks_and_painted_heads_alone() {
        let Some((head, tex)) = load("figure_boss_dryade") else {
            eprintln!("SPELLFORCE_CORPUS not set or the dryad missing; skipped");
            return;
        };
        let view = tex.as_ref().map(|d| Texture {
            width: d.width,
            height: d.height,
            rgba: &d.pixels,
        });
        let painted = find_facing(
            "figure_boss_dryade",
            0,
            &head,
            view.as_ref(),
            Search::Painted,
        );
        assert!(painted.is_ok(), "the painted finder sees the dryad's jaw");
        assert_eq!(
            find("figure_boss_dryade", &head, tex.as_ref()).err(),
            Some(NoRig::NoFace),
            "she keeps the shipped head"
        );
        let unlisted = "figure_no_list_knows";
        let wide = search_wide(unlisted, 0, &head, view.as_ref()).unwrap();
        assert!(Proportions::of(&wide).plausible());
        assert!(wide.landmarks.eye_left.confidence <= WIDE_CONFIDENCE);
        assert!(v3::dot(wide.frame.forward, [0.0, -1.0, 0.0]) > 0.99);
        let rig = find(unlisted, &head, tex.as_ref()).unwrap();
        assert!(
            rig.landmarks.eye_left.confidence > WIDE_CONFIDENCE,
            "painted rig kept"
        );

        if let Some((h, x)) = load("figure_darkelf_havoc_cold") {
            assert_eq!(
                find("figure_darkelf_havoc_cold", &h, x.as_ref()).err(),
                Some(NoRig::NoFace)
            );
        }
        if let Some((h, x)) = load("figure_hero_male_head_bald") {
            let r = find("figure_hero_male_head_bald", &h, x.as_ref()).unwrap();
            assert!(
                r.landmarks.eye_left.confidence > WIDE_CONFIDENCE,
                "painted rig kept"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROWS: ChinRows = ChinRows {
        drop: 0.05,
        min_rows: 3,
        straight: 0.01,
    };

    #[test]
    fn a_chin_bump_is_found_above_a_forward_jaw_edge() {
        // Lower lip, sulcus at row 3, a bump at rows 6-7, the front leaning forward again
        // down to the jaw's edge at row 11, then the neck far behind.
        let p = [
            1.0, 0.96, 0.92, 0.88, 0.91, 0.95, 0.98, 0.98, 0.94, 0.95, 0.97, 0.99, 0.6, 0.6,
        ];
        let nearness: Vec<Option<f32>> = p.iter().map(|v| Some(*v)).collect();
        // The old rule (the most forward row) took row 11, the jaw's edge.
        assert_eq!(chin_on_profile(&nearness, &ROWS), Some(6));
    }

    #[test]
    fn a_straight_chin_takes_the_template_fraction() {
        // A flat facet from the sulcus (row 2) to the jaw's edge (row 12), then off the head.
        let mut nearness: Vec<Option<f32>> = vec![Some(1.0), Some(0.9)];
        nearness.extend((0..=10).map(|k| Some(0.8 + 0.01 * k as f32)));
        nearness.push(None);
        let off = (CHIN_FRACTION * 10.0).round() as usize;
        assert_eq!(chin_on_profile(&nearness, &ROWS), Some(2 + off));
    }

    #[test]
    fn a_profile_with_no_front_has_no_chin() {
        assert_eq!(chin_on_profile(&[], &ROWS), None);
        assert_eq!(chin_on_profile(&[None, None], &ROWS), None);
        assert_eq!(chin_on_profile(&[Some(1.0), Some(0.2)], &ROWS), None);
        assert_eq!(chin_on_profile(&[Some(f32::NAN); 8], &ROWS), None);
    }

    const LINE: [f32; 3] = [0.15, 0.08, 0.08];
    const LIP: [f32; 3] = [0.6, 0.3, 0.3];
    const SKIN: [f32; 3] = [0.75, 0.6, 0.5];

    #[test]
    fn a_lip_as_dark_as_its_line_ends_where_the_skin_starts() {
        // Six rows of dark lip after the line, then skin: the light-lip rule steps past the
        // whole lip; the dark-lip rule ends it at row 7.
        let dark = [0.2, 0.08, 0.06];
        let col: Vec<Option<[f32; 3]>> = (0..16)
            .map(|k| Some(if k <= 6 { dark } else { SKIN }))
            .collect();
        assert_eq!(dark_vermilion_edge(&col, 4), Some(7));
        // A lip the skin's colour has no dark edge.
        assert_eq!(dark_vermilion_edge(&[Some(SKIN); 16], 4), None);
    }

    /// FACE-02-34: an upper lip picked on a moustache (0.15 head widths in front of the mouth
    /// centre) goes back to the lip's depth; a lip within the bound stays.
    #[test]
    fn an_upper_lip_on_a_moustache_goes_back_to_the_lip() {
        let at = |y: f32, z: f32| Landmark {
            pos: [0.0, y, z],
            uv: Some([0.5, 0.5]),
            confidence: 0.8,
        };
        let hw = 0.2;
        let mouth = at(-0.18, 1.2);
        let kept = held_on_lip(at(-0.18 - 0.05 * hw, 1.205), &mouth, hw);
        assert_eq!(kept.pos, [0.0, -0.18 - 0.05 * hw, 1.205]);
        let held = held_on_lip(at(-0.18 - 0.15 * hw, 1.205), &mouth, hw);
        assert!((held.pos[1] - (-0.18 - MEDIAN_UPPER_LIP_PROUD_HW * hw)).abs() < 1e-6);
        assert_eq!(held.pos[2], 1.205);
    }

    #[test]
    fn the_painted_mouth_takes_the_line_under_a_dark_upper_lip() {
        // 81 rows x 21 columns, step 0.005 hw: skin, a dark upper lip (rows 42-47), the line
        // (rows 48-49), a light lower lip (50-57), skin. The guess sits in the upper lip.
        let (rows, cols) = (81usize, 21usize);
        let colours = (0..rows)
            .flat_map(|r| {
                (0..cols).map(move |_| {
                    Some(match r {
                        42..=47 => [0.3, 0.1, 0.07],
                        48 | 49 => [0.12, 0.05, 0.03],
                        50..=57 => LIP,
                        _ => SKIN,
                    })
                })
            })
            .collect();
        let grid = MouthGrid {
            cols,
            rows,
            step: 0.005,
            colours,
            guess: 44,
        };
        let m = painted_mouth(&grid, 0.45, luminance(SKIN));
        assert!(
            m.is_some_and(|m| m.line == 48
                && m.line_found
                && m.confident
                && m.upper == Some(41)
                && m.lower.is_some_and(|l| (56..=59).contains(&l))),
            "{m:?}"
        );
    }

    /// The line, then `lip` rows of lip paint, then skin, over 16 rows (nominal thickness 4).
    fn column(lip_rows: usize) -> Vec<Option<[f32; 3]>> {
        (0..16)
            .map(|k| {
                Some(match k {
                    0 => LINE,
                    k if k <= lip_rows => LIP,
                    _ => SKIN,
                })
            })
            .collect()
    }

    #[test]
    fn the_vermilion_edge_is_where_the_paint_turns_to_skin() {
        assert_eq!(vermilion_edge(&column(6), 4), Some(7));
        // Thin lips are clamped to the range's thin end (0.85 x nominal, rounded).
        assert_eq!(vermilion_edge(&column(1), 4), Some(3));
    }

    #[test]
    fn lips_the_colour_of_the_skin_give_no_edge() {
        let mut c = column(6);
        for v in c.iter_mut().skip(1) {
            *v = Some(SKIN);
        }
        assert_eq!(vermilion_edge(&c, 4), None);
        assert_eq!(vermilion_edge(&[], 4), None);
        assert_eq!(vermilion_edge(&[None; 16], 4), None);
    }

    #[test]
    fn a_light_lower_lip_ends_in_its_shadow() {
        // Light band at rows 1-2, shadow at row 6, then skin.
        let lum = [
            0.1, 0.8, 0.8, 0.7, 0.6, 0.5, 0.3, 0.55, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6, 0.6,
        ];
        let c: Vec<Option<[f32; 3]>> = lum.iter().map(|l| Some([*l; 3])).collect();
        assert_eq!(shadow_below_lip(&c, 4), Some(6));
    }
}
