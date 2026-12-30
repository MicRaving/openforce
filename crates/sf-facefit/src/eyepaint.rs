// SPDX-License-Identifier: GPL-3.0-or-later
//! The painted eye's colours (FACE-02-30, ours): the iris and the white the game painted onto the
//! head, read from a dense grid of samples over the painted eye.
//!
//! The game paints each eye as a few texels: a white, an iris (green, grey, violet, brown), a
//! dark pupil and lash line, inside the lids' skin. The insert draws its eyeballs (FACE-02-12)
//! and takes their colours from that paint. Averaging a square around the painted eye by
//! brightness alone (FACE-02-12's rule) mostly averaged the lids' skin: a green or a pale grey
//! iris came out skin-brown. Here every sample is sorted into skin, white, dark (pupil, lashes)
//! and iris by its colour against the head's own skin, and the iris is the mean of its class.

/// Samples per eye radius on the grid (ours: a painted iris is about a third of an eye radius
/// across, so it gets a few samples each way).
pub const GRID_PER_RADIUS: f32 = 12.0;
/// The grid's half extent across / up, eye radii (ours: the painted eye with its lids).
pub const GRID_HALF: (f32, f32) = (1.4, 0.8);
/// The painted eye's ellipse the classes are counted in, eye radii (ours).
pub const EYE_ELLIPSE: (f32, f32) = (1.1, 0.6);
/// A sample is skin when its chromaticity lies this near the skin's (sum-normalised rgb) and
/// its brightness within this ratio band of the skin's (ours).
pub const SKIN_CHROMA: f32 = 0.035;
pub const SKIN_RATIO: (f32, f32) = (0.6, 1.5);
/// A white: at least this share of the ellipse's 95th-percentile brightness, chroma within
/// this of grey (ours).
pub const WHITE_SHARE: f32 = 0.78;
pub const WHITE_CHROMA: f32 = 0.05;
/// The warm white ([`read_warm`], [`read_pair`]) may lie up to this share of the skin's own
/// distance from grey (ours, FACE-02-34: the game paints some whites warm, a pinkish
/// 0.69/0.59/0.58 or 0.89/0.73/0.60 beside a skin 0.45/0.27/0.19, 0.05-0.09 from grey; with no
/// white found the iris search took the dark lash corner for the pupil). Used for every eye it
/// counted pale lid skin as white on 90 eyes of the 166 heads and their irises turned skin-tan.
pub const WHITE_OF_SKIN_CHROMA: f32 = 0.6;
/// An eye with this many white samples or more found its white (ours, FACE-02-34:
/// `blondlonghair2`'s painted eyes give 2 and 7, Rohan's 60 and 100).
pub const MIN_WHITES: usize = 12;
/// Beside-disc white (facepolish79, ours): a white-class sample counts as the painted sclera
/// when its grid row holds iris-class samples, it lies within this many samples horizontally
/// of the disc's edge in that row (outside the disc's span), and its row is not more than
/// `WHITE_BESIDE_BAND` eye radii below the iris-class centroid. At least
/// `MIN_BESIDE_WHITES` such samples make a white; measured on the dark elves (0 beside-white
/// samples under the row rule: their bright paint is the under-eye band below the disc) and
/// the avatar heads (2-20: the bald hero's upper crescent gives 2).
pub const WHITE_BESIDE_STEPS: usize = 3;
pub const WHITE_BESIDE_BAND: f32 = 0.2;
pub const MIN_BESIDE_WHITES: usize = 2;

/// The widened white chroma (no white found): [`WHITE_CHROMA`], or [`WHITE_OF_SKIN_CHROMA`] of
/// the skin's distance from grey when that is more.
pub fn warm_white_chroma(skin: [f32; 3]) -> f32 {
    WHITE_CHROMA.max(WHITE_OF_SKIN_CHROMA * chroma_distance(skin, [1.0; 3]))
}

/// Paint darker than this share of the iris disc's median is pupil and lashes (ours).
pub const DARK_SHARE: f32 = 0.35;
/// The painted iris's radius around the painted pupil, eye radii (ours: measured on the green,
/// grey and violet painted eyes, 0.3-0.4).
pub const IRIS_RADIUS: f32 = 0.4;
/// The iris disc's centre is looked for within this share of the ellipse (ours: the bald
/// heroine's painted iris sits at its lower edge).
pub const IRIS_CENTRE_ELLIPSE: f32 = 1.0;
/// The weight of the disc's darkness against its ring (brightness units) next to the share
/// of white beside it (ours: a tie-break).
pub const IRIS_CONTRAST_WEIGHT: f32 = 0.5;
/// Inside the iris ring, white is only paint at this share of the brightest (highlights).
pub const HIGHLIGHT_SHARE: f32 = 0.92;
/// Fewer iris samples than this, and the iris is the darker half's median (ours).
pub const MIN_IRIS: usize = 4;
/// The share of the iris samples by brightness the iris mean is taken over (ours, heroface81):
/// below the first are blends with the pupil and the lash line, above the second a painted
/// highlight or white (the default male's near-black iris carries grey-blue highlight texels).
pub const IRIS_TRIM: (f32, f32) = (0.35, 0.85);
/// The most the iris mean's chroma is raised toward its samples' median saturation (ours,
/// heroface81).
pub const IRIS_SATURATE_MAX: f32 = 2.0;

/// `(max - min) / max` of a colour (0 for black).
pub fn saturation(c: [f32; 3]) -> f32 {
    let hi = c[0].max(c[1]).max(c[2]);
    let lo = c[0].min(c[1]).min(c[2]);
    if hi <= 1e-4 {
        0.0
    } else {
        (hi - lo) / hi
    }
}

/// `c` with its chroma about its own brightness raised until its saturation is `target` (ours,
/// heroface81), by at most [`IRIS_SATURATE_MAX`] and within 0..1; a colour already as
/// saturated is unchanged.
pub fn saturate_to(c: [f32; 3], target: f32) -> [f32; 3] {
    let have = saturation(c);
    if have <= 1e-3 || have >= target {
        return c;
    }
    let l = lum(c);
    let mut k = (target / have).min(IRIS_SATURATE_MAX);
    for x in c {
        let d = x - l;
        if d > 1e-6 {
            k = k.min((1.0 - l) / d);
        } else if d < -1e-6 {
            k = k.min(l / -d);
        }
    }
    let k = k.max(1.0);
    c.map(|x| (l + (x - l) * k).clamp(0.0, 1.0))
}
/// The iris is drawn within this brightness (ours: FACE-02-12's band 0.12-0.45, the top
/// raised so a pale grey painted iris stays pale).
pub const IRIS_LUM: (f32, f32) = (0.12, 0.55);
/// The iris where the paint shows none (FACE-02-12's default, ours).
pub const NO_IRIS: [f32; 3] = [0.30, 0.22, 0.15];
/// FACE-02-12's band, for its colour on the record.
pub const LEGACY_IRIS_LUM: (f32, f32) = (0.12, 0.45);
/// The brightness band of the painted eye's own mean where it stands for the iris (no disc
/// found: a solid black eye, a glowing one; ours, irispaint71). A glow is above the iris band's
/// top and must keep its brightness - a dimmed glow reads as brown - so the band's top is the
/// paint's own: the colour is only lifted off black enough to see.
pub const EYE_MEAN_LUM: (f32, f32) = (0.03, 1.0);
/// A glowing eye's paint is at least this saturated, `(max - min) / max` (ours, irispaint71:
/// the red legion soldier's yellow-green glow 0.43, a white highlight 0.05, pale lid skin 0.2).
pub const GLOW_SATURATION: f32 = 0.3;
/// ... and it must carry this share of the darker half's brightness pull to be the iris (ours:
/// a highlight has little mass, a glow most of the eye).
pub const GLOW_SHARE: f32 = 0.25;

/// The paint around one painted eye on a regular grid in the face plane.
#[derive(Clone, Debug, Default)]
pub struct EyeSamples {
    pub cols: usize,
    pub rows: usize,
    /// Row-major from the top-left (x across toward the face's side axis, y down); `None` off
    /// the head.
    pub colours: Vec<Option<[f32; 3]>>,
}

impl EyeSamples {
    /// The grid's sample offsets in eye radii (across, up), row-major from the top.
    pub fn offsets() -> (usize, usize, Vec<(f32, f32)>) {
        let nx = (GRID_HALF.0 * GRID_PER_RADIUS).round() as i32;
        let ny = (GRID_HALF.1 * GRID_PER_RADIUS).round() as i32;
        let mut out = Vec::new();
        for j in (-ny..=ny).rev() {
            for i in -nx..=nx {
                out.push((i as f32 / GRID_PER_RADIUS, j as f32 / GRID_PER_RADIUS));
            }
        }
        ((2 * nx + 1) as usize, (2 * ny + 1) as usize, out)
    }

    /// Sample with `at(across, up)` (eye radii from the painted eye's centre).
    pub fn sample(mut at: impl FnMut(f32, f32) -> Option<[f32; 3]>) -> Self {
        let (cols, rows, offsets) = Self::offsets();
        let colours = offsets.iter().map(|(x, y)| at(*x, *y)).collect();
        EyeSamples {
            cols,
            rows,
            colours,
        }
    }
}

/// What a sample of the painted eye is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Outside,
    Skin,
    White,
    Dark,
    Iris,
}

/// The colours read from one painted eye.
#[derive(Clone, Debug, Default)]
pub struct EyePaint {
    /// The iris colour the eyeball is drawn in (brightness held to [`IRIS_LUM`] where a disc was
    /// found, to [`EYE_MEAN_LUM`] on the painted eye's own mean).
    pub iris: [f32; 3],
    /// The painted iris's own mean, before the brightness band.
    pub iris_raw: [f32; 3],
    /// The painted eye's mean colour inside its ellipse (irispaint71).
    pub eye_mean: [f32; 3],
    /// Whether the paint shows a distinct iris disc (enough iris samples, white beside it, not
    /// the skin itself). Where it does not, [`EyePaint::eye_mean`] stands for the iris.
    pub disc: bool,
    /// The painted white beside the iris disc (facepolish79): the mean of the white-class
    /// samples in the disc's own rows, within [`WHITE_BESIDE_STEPS`] samples horizontally of
    /// the disc's edge and not below [`WHITE_BESIDE_BAND`] eye radii under the disc's centre.
    /// `None` when the paint shows no such white (a solid black eye, a glowing one): the
    /// sclera then takes the eye's own colour. Bright pale skin below the eye is inside the
    /// ellipse and classified white too, but it is not beside the disc - counting it gave the
    /// dark elves (`figure_darkelf_sorcerer_warm`, `figure_npc_darkelf_sorcerer_fire`, whose
    /// painted eyes are solid black) a white sclera round a black iris.
    pub white: Option<[f32; 3]>,
    /// The one colour of an eye painted without iris and pupil (FACE-02-54): solid black, or
    /// glowing all over. The eyeball is drawn in it whole.
    pub solid: Option<[f32; 3]>,
    /// The painted edge of the lower and of the upper lid (FACE-02-54): the lash lines' colour,
    /// both eyes' mean.
    pub lashes: Option<[[f32; 3]; 2]>,
    /// How thick the upper one is painted, eye radii.
    pub lash_thick: f32,
    /// Iris samples found in the ellipse.
    pub iris_count: usize,
    /// The iris disc's centre the search chose, in eye radii from the sampled centre (across,
    /// up): where the painted pupil is.
    pub pupil: [f32; 2],
    /// Whether the disc lies between white on both its left and its right: the sclera is
    /// beside it, as on a painted eye (a dark brow has no white level with it).
    pub between: bool,
    /// Samples the white test (not the warm one) takes for white near the eye (FACE-02-34).
    pub whites: usize,
    /// The colour FACE-02-12's rule gave (kept for the measurement only).
    pub legacy: [f32; 3],
    pub samples: EyeSamples,
    pub classes: Vec<Class>,
}

/// Rec. 601 brightness.
pub fn lum(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// Sum-normalised chromaticity.
pub fn chroma(c: [f32; 3]) -> [f32; 3] {
    let s = (c[0] + c[1] + c[2]).max(1e-4);
    c.map(|x| x / s)
}

/// Distance of two chromaticities.
pub fn chroma_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (a, b) = (chroma(a), chroma(b));
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Distance of two colours: their chromaticities' plus the logarithm of their brightness
/// ratio, so a black and a white are both far from a mid grey (irispaint71).
pub fn colour_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    chroma_distance(a, b) + (lum(a).max(1e-3) / lum(b).max(1e-3)).ln().abs()
}

/// Distance of two colours for the eye paint: chroma plus the plain brightness difference
/// (irispaint71). A ratio would make every near-black sample the most distinct one - a dark
/// brow beat a glowing yellow iris - while at equal brightness a hue still decides.
pub fn paint_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    chroma_distance(a, b) + (lum(a) - lum(b)).abs()
}

fn mean(list: &[[f32; 3]]) -> Option<[f32; 3]> {
    if list.is_empty() {
        return None;
    }
    let s = list
        .iter()
        .fold([0.0f32; 3], |a, c| [a[0] + c[0], a[1] + c[1], a[2] + c[2]]);
    Some(s.map(|x| x / list.len() as f32))
}

/// Hold a colour's brightness to `band`, keeping its hue.
pub fn hold_lum(c: [f32; 3], band: (f32, f32)) -> [f32; 3] {
    let l = lum(c).max(1e-3);
    let k = l.clamp(band.0, band.1) / l;
    c.map(|x| (x * k).min(1.0))
}

/// The skin around the painted eye: the grid's samples outside the ellipse, their median
/// chromaticity's colour at their median brightness, and how far their chromaticities spread
/// (the 75th percentile of the distance to that median).
pub fn local_skin(samples: &EyeSamples) -> Option<([f32; 3], f32)> {
    let (_, _, offsets) = EyeSamples::offsets();
    let ring: Vec<[f32; 3]> = samples
        .colours
        .iter()
        .zip(&offsets)
        .filter(|(_, (x, y))| (x / EYE_ELLIPSE.0).hypot(y / EYE_ELLIPSE.1) > 1.15)
        .filter_map(|(c, _)| *c)
        .collect();
    if ring.len() < 8 {
        return None;
    }
    let median_of = |mut v: Vec<f32>| {
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    };
    let ch: Vec<[f32; 3]> = ring.iter().map(|c| chroma(*c)).collect();
    let m = [0, 1, 2].map(|k| median_of(ch.iter().map(|c| c[k]).collect()));
    let l = median_of(ring.iter().map(|c| lum(*c)).collect());
    let skin = hold_lum(m, (l, l));
    let mut d: Vec<f32> = ring.iter().map(|c| chroma_distance(*c, skin)).collect();
    d.sort_by(f32::total_cmp);
    let spread = d[(d.len() * 3) / 4];
    Some((skin, spread))
}

/// The two eyes' irises agree within this chroma distance (ours, FACE-02-34: `blondlonghair2`
/// read 0.115 apart with the white test, 0.009 with the warm white; `naked_beard` 0.057 and
/// 0.114).
pub const PAIR_AGREE: f32 = 0.08;

/// Read both painted eyes (FACE-02-34). A head's eyes are painted alike: each is read with the
/// white test ([`read`]); when the two irises disagree by more than [`PAIR_AGREE`], an eye
/// found fewer than [`MIN_WHITES`] whites, and with the warm white ([`read_warm`]) they agree,
/// the warm reads are taken.
pub fn read_pair(
    samples: [EyeSamples; 2],
    skin: [[f32; 3]; 2],
    legacy: [[f32; 3]; 2],
) -> [EyePaint; 2] {
    let [s0, s1] = samples;
    let strict = [
        read(s0.clone(), skin[0], legacy[0]),
        read(s1.clone(), skin[1], legacy[1]),
    ];
    let apart = |e: &[EyePaint; 2]| chroma_distance(e[0].iris_raw, e[1].iris_raw);
    let mut pair = if apart(&strict) <= PAIR_AGREE || strict.iter().all(|e| e.whites >= MIN_WHITES)
    {
        strict
    } else {
        let warm = [
            read_warm(s0, skin[0], legacy[0]),
            read_warm(s1, skin[1], legacy[1]),
        ];
        if apart(&warm) <= PAIR_AGREE {
            warm
        } else {
            strict
        }
    };
    // Facepolish79: the eyes are painted alike, so a beside-disc white found on one eye is
    // the other's sclera colour too (one eye painted looking aside can hide its white under
    // the lid; the pair read already trusts the pair over a single eye, FACE-02-34).
    // FACE-02-54: a solid black pair has no white, however pale the skin beside it is.
    // Both eyes are of one kind: brow shade beside one glowing eye of the red legion soldier
    // passed for a black one, and the two together made a beige.
    let glowing = [0, 1].map(|k| glow(&pair[k], skin[k]));
    let black = || {
        [0, 1].map(|k| {
            solid_black(&pair[k], skin[k])
                .then(|| black_paint(&pair[k], skin[k]))
                .flatten()
        })
    };
    let solid = match glowing {
        [Some(_), Some(_)] => glowing,
        _ => black(),
    };
    if let [Some(a), Some(b)] = solid {
        let both = [0, 1, 2].map(|k| 0.5 * (a[k] + b[k]));
        for e in &mut pair {
            e.white = None;
            e.solid = Some(both);
        }
    }
    match (pair[0].white, pair[1].white) {
        (None, Some(w)) => pair[0].white = Some(w),
        (Some(w), None) => pair[1].white = Some(w),
        (None, None) => {
            let white = [0, 1].map(|k| skin_coloured_white(&pair[k], skin[k]));
            if let [Some(a), Some(b)] = white {
                (pair[0].white, pair[1].white) = (Some(a), Some(b));
            }
        }
        _ => {}
    }
    // FACE-02-54: read alike to within the pair's agreement, both irises are one colour (each
    // read alone took a little of its own lid or white: one pale eye came out orange).
    // Lane face166: they disagree, and only one of them found its iris between the whites. The
    // other read lashes or make-up (`elf_ranger_cold2`: one green eye, one black). Two alike in
    // that are one colour all the same: no shipped head has two (`bald_black` got an orange and a
    // brown one).
    let one_sure = apart(&pair) > PAIR_AGREE && pair[0].disc != pair[1].disc;
    if !one_sure {
        let both = |of: fn(&EyePaint) -> [f32; 3]| {
            let (a, b) = (of(&pair[0]), of(&pair[1]));
            [0, 1, 2].map(|k| 0.5 * (a[k] + b[k]))
        };
        let (iris, raw) = (both(|e| e.iris), both(|e| e.iris_raw));
        for e in &mut pair {
            (e.iris, e.iris_raw) = (iris, raw);
        }
    } else if solid.contains(&None) {
        let (sure, unsure) = if pair[0].disc { (0, 1) } else { (1, 0) };
        (pair[unsure].iris, pair[unsure].iris_raw) = (pair[sure].iris, pair[sure].iris_raw);
    }
    let lines: Vec<([[f32; 3]; 2], f32)> = [0, 1]
        .iter()
        .filter_map(|k| lash_lines(&pair[*k].samples, skin[*k]))
        .collect();
    if let [(a, thick_a), (b, thick_b)] = lines[..] {
        let both = [0, 1].map(|l| [0, 1, 2].map(|k| 0.5 * (a[l][k] + b[l][k])));
        for e in &mut pair {
            e.lashes = Some(both);
            e.lash_thick = 0.5 * (thick_a + thick_b);
        }
    }
    pair
}

/// The opening of a painted eye, eye radii (ours: inside its lash lines).
pub const OPENING_ELLIPSE: (f32, f32) = (0.95, 0.42);
/// Paint under this share of the skin's brightness is black, and an eye is solid black when the
/// flanks of an ellipse of [`BLACK_ELLIPSE`] somewhere on it are this black all over, on both
/// eyes (ours). The flanks, further than [`BLACK_GLINT`] from the middle, are where any other
/// eye shows its white; between them the black ones have a painted glint. Measured at the fit:
/// the two dark elf sorcerers 0.95 and 1.00, their battlemaster 0.95, the next head 0.85.
pub const BLACK_OF_SKIN: f32 = 0.35;
pub const BLACK_EYE: f32 = 0.90;
/// The ellipse the black paint fills, eye radii, how far off the sampled centre it may lie, and
/// how far its outer end may be raised (the painted eyes slant).
pub const BLACK_ELLIPSE: (f32, f32) = (0.62, 0.25);
pub const BLACK_GLINT: f32 = 0.22;
pub const BLACK_SHIFT: (f32, f32) = (0.4, 0.32);
pub const BLACK_TILT: f32 = 0.25;
/// An iris at least this near the opening's bright quarter in brightness is that bright paint
/// itself: a glowing eye (ours: the red legion's and the Order of Dawn's shadow 0.98 and more,
/// painted eyes 0.85 and less).
pub const GLOW_OF_BRIGHT: f32 = 0.9;

/// An eye glows when an ellipse of this size somewhere on it has no paint darker than
/// [`GLOW_OVER_SKIN`] of the skin round it and [`GLOW_LEAST`] - its darkest tenth is measured -,
/// on both eyes (ours; measured at the fit: Rohan undead 0.98 bright, the red legion 0.80, over
/// twice their skin; the next heads 0.40 and 1.5 times, dwarves with pale irises).
pub const GLOW_ELLIPSE: (f32, f32) = (0.5, 0.18);
pub const GLOW_OVER_SKIN: f32 = 1.6;
pub const GLOW_LEAST: f32 = 0.42;

/// The paint of the opening, dark to bright.
fn opening_paint(samples: &EyeSamples) -> Vec<[f32; 3]> {
    let (_, _, offsets) = EyeSamples::offsets();
    let mut paint: Vec<[f32; 3]> = samples
        .colours
        .iter()
        .zip(&offsets)
        .filter(|(_, (x, y))| (x / OPENING_ELLIPSE.0).hypot(y / OPENING_ELLIPSE.1) < 1.0)
        .filter_map(|(c, _)| *c)
        .collect();
    paint.sort_by(|a, b| lum(*a).total_cmp(&lum(*b)));
    paint
}

/// How much of the eye's flanks is painted black, the lesser one's share ([`BLACK_EYE`]).
pub fn black_flanks(eye: &EyePaint, skin: [f32; 3]) -> f32 {
    let (_, _, offsets) = EyeSamples::offsets();
    let skin = local_skin(&eye.samples).map_or(skin, |s| s.0);
    let black: Vec<(f32, f32, bool)> = eye
        .samples
        .colours
        .iter()
        .zip(&offsets)
        .filter_map(|(c, (x, y))| Some((*x, *y, lum((*c)?) < BLACK_OF_SKIN * lum(skin))))
        .collect();
    let mut best = 0.0f32;
    for tilt in [-BLACK_TILT, 0.0, BLACK_TILT] {
        for (cx, cy) in &offsets {
            if cx.abs() > BLACK_SHIFT.0 || cy.abs() > BLACK_SHIFT.1 {
                continue;
            }
            // Per flank its samples and the black ones.
            let mut flanks = [(0usize, 0usize); 2];
            for (x, y, b) in &black {
                let x = x - cx;
                let y = y - cy - tilt * x;
                if x.abs() < BLACK_GLINT || (x / BLACK_ELLIPSE.0).hypot(y / BLACK_ELLIPSE.1) >= 1.0
                {
                    continue;
                }
                let flank = &mut flanks[usize::from(x > 0.0)];
                flank.0 += 1;
                flank.1 += usize::from(*b);
            }
            let share = flanks.map(|(n, dark)| dark as f32 / n.max(1) as f32);
            best = best.max(share[0].min(share[1]));
        }
    }
    best
}

/// Whether the eye is painted black all over ([`BLACK_EYE`]).
fn solid_black(eye: &EyePaint, skin: [f32; 3]) -> bool {
    black_flanks(eye, skin) >= BLACK_EYE
}

/// The black paint of the opening, without the skin round it and the painted glint.
fn black_paint(eye: &EyePaint, skin: [f32; 3]) -> Option<[f32; 3]> {
    let skin = local_skin(&eye.samples).map_or(skin, |s| s.0);
    let paint = opening_paint(&eye.samples);
    let black: Vec<[f32; 3]> = paint
        .into_iter()
        .take_while(|c| lum(*c) < BLACK_OF_SKIN * lum(skin))
        .collect();
    mean(&black)
}

/// The brightest place of [`GLOW_ELLIPSE`]'s size on the eye: how bright its darkest tenth is,
/// and the mean colour of its brightest quarter (the glow itself: with the shade a brow paints over
/// it the red legion's yellow came out grey).
pub fn bright_middle(eye: &EyePaint) -> (f32, [f32; 3]) {
    let (_, _, offsets) = EyeSamples::offsets();
    let mut best = (0.0f32, [0.0f32; 3]);
    for (cx, cy) in &offsets {
        if cx.abs() > BLACK_SHIFT.0 || cy.abs() > BLACK_SHIFT.1 {
            continue;
        }
        let mut paint: Vec<[f32; 3]> = eye
            .samples
            .colours
            .iter()
            .zip(&offsets)
            .filter(|(_, (x, y))| {
                ((x - cx) / GLOW_ELLIPSE.0).hypot((y - cy) / GLOW_ELLIPSE.1) < 1.0
            })
            .filter_map(|(c, _)| *c)
            .collect();
        paint.sort_by(|a, b| lum(*a).total_cmp(&lum(*b)));
        let dark = paint.get(paint.len() / 10).map_or(0.0, |c| lum(*c));
        if dark > best.0 {
            let bright = paint.get(paint.len() * 3 / 4..).unwrap_or(&[]);
            best = (dark, mean(bright).unwrap_or_default());
        }
    }
    best
}

/// The colour of an eye that glows all over, without iris and pupil ([`GLOW_OVER_SKIN`]): the
/// brighter of the bright place and the iris reading, which on such an eye found the glow
/// (the red legion soldier's is a thin crescent, mostly brow shade at the bright place's size).
fn glow(eye: &EyePaint, skin: [f32; 3]) -> Option<[f32; 3]> {
    let skin = local_skin(&eye.samples).map_or(skin, |s| s.0);
    let (dark, place) = bright_middle(eye);
    let colour = if lum(eye.iris_raw) > lum(place) {
        eye.iris_raw
    } else {
        place
    };
    (dark >= GLOW_LEAST && dark >= GLOW_OVER_SKIN * lum(skin)).then_some(colour)
}

/// The white of an eye whose white the game painted as brown as the skin (FACE-02-54, ours): no
/// white test finds it, and the eyeball took the iris's dark brown all over. It is the bright
/// quarter of the opening's paint. `None` on a solid black eye and on a glowing one.
fn skin_coloured_white(eye: &EyePaint, skin: [f32; 3]) -> Option<[f32; 3]> {
    let paint = opening_paint(&eye.samples);
    let white = mean(paint.get(paint.len() * 3 / 4..)?)?;
    let glows = lum(eye.iris_raw) > GLOW_OF_BRIGHT * lum(white);
    (!solid_black(eye, skin) && !glows).then_some(white)
}

/// Where the painted lids' edges are looked for: columns this far aside, and the rows of the
/// lower and of the upper edge, eye radii (ours: clear of the brow and of the pupil).
const LASH_ASIDE: f32 = 0.7;
const LASH_ROWS: [(f32, f32); 2] = [(-0.6, -0.2), (0.05, 0.6)];

/// The painted lash lines (FACE-02-54, ours): in each column the darkest paint below and above
/// the eye, their means; and how thick the upper one is, eye radii: how far the paint round
/// each column's darkest stays nearer to it than to the skin in brightness.
fn lash_lines(samples: &EyeSamples, skin: [f32; 3]) -> Option<([[f32; 3]; 2], f32)> {
    let (cols, rows, offsets) = EyeSamples::offsets();
    let skin = local_skin(samples).map_or(skin, |s| s.0);
    let at = |i: usize, j: usize| samples.colours.get(j * cols + i).copied().flatten();
    // Per column its darkest paint and that paint's row.
    let line = |band: (f32, f32)| -> Vec<(usize, usize, [f32; 3])> {
        (0..cols)
            .filter_map(|i| {
                (0..rows)
                    .filter(|j| {
                        offsets.get(j * cols + i).is_some_and(|(x, y)| {
                            x.abs() <= LASH_ASIDE && (band.0..=band.1).contains(y)
                        })
                    })
                    .filter_map(|j| Some((i, j, at(i, j)?)))
                    .min_by(|a, b| lum(a.2).total_cmp(&lum(b.2)))
            })
            .collect()
    };
    let colour = |l: &[(usize, usize, [f32; 3])]| mean(&l.iter().map(|p| p.2).collect::<Vec<_>>());
    let (lower, upper) = (line(LASH_ROWS[0]), line(LASH_ROWS[1]));
    let mut thick = 0usize;
    for (i, j, darkest) in &upper {
        let half = 0.5 * (lum(*darkest) + lum(skin));
        let dark = |j: &usize| at(*i, *j).is_some_and(|c| lum(c) < half);
        thick += (0..=*j).rev().take_while(dark).count();
    }
    let thick = thick as f32 / (upper.len().max(1) as f32 * GRID_PER_RADIUS);
    Some(([colour(&lower)?, colour(&upper)?], thick))
}

/// [`read`] with the warm white ([`warm_white_chroma`]).
pub fn read_warm(samples: EyeSamples, skin: [f32; 3], legacy: [f32; 3]) -> EyePaint {
    read_with(samples, skin, legacy, true)
}

/// Read the painted eye: `skin` is the head's skin beside the eye (the cheek, used when the
/// grid has too little skin around the eye), `legacy` FACE-02-12's colour for the record.
pub fn read(samples: EyeSamples, skin: [f32; 3], legacy: [f32; 3]) -> EyePaint {
    read_with(samples, skin, legacy, false)
}

fn read_with(samples: EyeSamples, skin: [f32; 3], legacy: [f32; 3], warm: bool) -> EyePaint {
    let (_, _, offsets) = EyeSamples::offsets();
    let inside: Vec<bool> = offsets
        .iter()
        .map(|(x, y)| (x / EYE_ELLIPSE.0).hypot(y / EYE_ELLIPSE.1) <= 1.0)
        .collect();
    let (skin, spread) = local_skin(&samples).unwrap_or((skin, SKIN_CHROMA));
    let skin_chroma = spread.clamp(SKIN_CHROMA, 2.0 * SKIN_CHROMA);
    let mut lums: Vec<f32> = samples
        .colours
        .iter()
        .zip(&inside)
        .filter_map(|(c, i)| c.filter(|_| *i).map(lum))
        .collect();
    lums.sort_by(f32::total_cmp);
    let quantile = |q: f32| -> f32 {
        lums.get(((lums.len().max(1) - 1) as f32 * q).round() as usize)
            .copied()
            .unwrap_or(0.0)
    };
    let bright = quantile(0.95);
    let skin_l = lum(skin).max(1e-3);
    // The painted iris lies between the two patches of white: the centre whose disc of the
    // iris's size is not white and has the most white beside it on both sides (left and
    // right boxes `IRIS_RADIUS` wide and high); a darker disc than its ring breaks ties. A
    // pale grey iris is lighter than a dwarf's shaded socket, so darkness alone found the
    // socket; whites on one side only (an eye painted looking aside) still count, at a quarter.
    let lums: Vec<Option<f32>> = samples.colours.iter().map(|c| c.map(lum)).collect();
    let whites_within = |chroma: f32| {
        samples
            .colours
            .iter()
            .zip(&offsets)
            .filter(|(c, (x, y))| {
                (x / EYE_ELLIPSE.0).hypot(y / EYE_ELLIPSE.1) <= 1.2
                    && c.is_some_and(|c| {
                        lum(c) >= WHITE_SHARE * bright && chroma_distance(c, [1.0; 3]) < chroma
                    })
            })
            .count()
    };
    let white_count = whites_within(WHITE_CHROMA);
    let white_chroma = if warm {
        warm_white_chroma(skin)
    } else {
        WHITE_CHROMA
    };
    // The search: the best disc for whites of `chroma`, its score and its centre, and whether
    // it has white on both sides.
    let r = IRIS_RADIUS;
    let box_full = {
        let n = (r * GRID_PER_RADIUS).round();
        n * (2.0 * n + 1.0)
    };
    let search = |chroma: f32| -> Option<(f32, (f32, f32), bool)> {
        let whites: Vec<bool> = samples
            .colours
            .iter()
            .zip(&offsets)
            .map(|(c, (x, y))| {
                (x / EYE_ELLIPSE.0).hypot(y / EYE_ELLIPSE.1) <= 1.2
                    && c.is_some_and(|c| {
                        lum(c) >= WHITE_SHARE * bright && chroma_distance(c, [1.0; 3]) < chroma
                    })
            })
            .collect();
        offsets
            .iter()
            .filter(|(x, y)| (x / EYE_ELLIPSE.0).hypot(y / EYE_ELLIPSE.1) <= IRIS_CENTRE_ELLIPSE)
            .filter_map(|&(cx, cy)| {
                let (mut left, mut right, mut disc_white, mut disc_n) =
                    (0.0f32, 0.0f32, 0.0f32, 0.0f32);
                let (mut disc_l, mut ring_l, mut ring_n) = (0.0f32, 0.0f32, 0.0f32);
                for ((l, w), (x, y)) in lums.iter().zip(&whites).zip(&offsets) {
                    let (dx, dy) = (x - cx, y - cy);
                    let d = dx.hypot(dy);
                    if dy.abs() <= r && *w {
                        if (-2.0 * r..-r).contains(&dx) {
                            left += 1.0;
                        } else if dx > r && dx <= 2.0 * r {
                            right += 1.0;
                        }
                    }
                    if let Some(l) = l {
                        if d < r {
                            disc_n += 1.0;
                            disc_l += l;
                            disc_white += f32::from(u8::from(*w));
                        } else if d < 2.0 * r {
                            ring_n += 1.0;
                            ring_l += l;
                        }
                    }
                }
                if disc_n < 4.0 || ring_n < 4.0 {
                    return None;
                }
                let beside = (left.min(right) + 0.25 * left.max(right)) / box_full;
                let contrast = ring_l / ring_n - disc_l / disc_n;
                let score = beside * (1.0 - disc_white / disc_n) + IRIS_CONTRAST_WEIGHT * contrast;
                Some((score, (cx, cy), left > 0.0 && right > 0.0))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    // FACE-02-38: where the white test found too few whites ([`MIN_WHITES`]) and its best disc
    // has white on one side at most - no iris between whites - the search runs again with the
    // warm white ([`warm_white_chroma`]), and a disc that does lie between them is taken. A
    // painted white is greyer than the skin even where it is pinkish: red_beardstepped's
    // whites went uncounted (10 and 6), and the disc went to a dark lash band and a lash
    // corner on contrast alone. With the warm white on every eye (or on every eye with too few
    // whites) 79 (41) of the 120 written heads' irises moved and seven pairs fell apart.
    let strict = search(white_chroma);
    let warm_search =
        if !warm && white_count < MIN_WHITES && strict.is_none_or(|(_, _, between)| !between) {
            search(warm_white_chroma(skin)).filter(|(_, _, between)| *between)
        } else {
            None
        };
    let search_chroma = if warm_search.is_some() {
        warm_white_chroma(skin)
    } else {
        white_chroma
    };
    let (pupil, between) = warm_search
        .or(strict)
        .map_or(((0.0, 0.0), false), |b| (b.1, b.2));
    // Pupil and lashes: much darker than the iris disc's middle paint.
    let dark = {
        let mut disc: Vec<f32> = lums
            .iter()
            .zip(&offsets)
            .filter(|(_, (x, y))| (x - pupil.0).hypot(y - pupil.1) <= IRIS_RADIUS)
            .filter_map(|(l, _)| *l)
            .collect();
        disc.sort_by(f32::total_cmp);
        DARK_SHARE * disc.get(disc.len() / 2).copied().unwrap_or(0.0)
    };
    let classes: Vec<Class> = samples
        .colours
        .iter()
        .zip(&inside)
        .zip(&offsets)
        .map(|((c, i), (x, y))| {
            let ring = (x - pupil.0).hypot(y - pupil.1) <= IRIS_RADIUS;
            let Some(c) = c.filter(|_| *i || ring) else {
                return Class::Outside;
            };
            let l = lum(c);
            if l <= dark {
                return Class::Dark;
            }
            // In the iris ring only the brightest paint is white (a pale grey iris is
            // nearly as light as the white beside it); outside it, the white test as usual.
            // The ring's highlights take the search's warm whites (FACE-02-38): a pinkish
            // white beside the disc is no iris paint.
            let (white_from, chroma_within) = if ring {
                (HIGHLIGHT_SHARE, search_chroma)
            } else {
                (WHITE_SHARE, white_chroma)
            };
            if l >= white_from * bright && chroma_distance(c, [1.0; 3]) < chroma_within {
                return Class::White;
            }
            let ratio = l / skin_l;
            if !ring
                || (chroma_distance(c, skin) < skin_chroma
                    && (SKIN_RATIO.0..SKIN_RATIO.1).contains(&ratio))
            {
                return Class::Skin;
            }
            Class::Iris
        })
        .collect();
    let of = |k: Class| -> Vec<[f32; 3]> {
        samples
            .colours
            .iter()
            .zip(&classes)
            .filter(|(_, c)| **c == k)
            .filter_map(|(c, _)| *c)
            .collect()
    };
    let iris_list = of(Class::Iris);
    let iris_raw = if iris_list.len() >= MIN_IRIS {
        // Weighted toward the iris's middle (its edge meets lid paint). Heroface81: over the
        // band of the samples by brightness ([`IRIS_TRIM`]) - each sample is bilinear over a
        // painted iris a few texels wide, so the darker ones blend the iris with its pupil and
        // lash line (the default female's green iris, texels averaging (0.46, 0.48, 0.30),
        // read (0.32, 0.34, 0.21)), the brightest are a painted highlight - and with the
        // samples' median saturation ([`saturate_to`]): a mean of blends is greyer than the
        // paint.
        let mut weighted: Vec<(f32, [f32; 3])> = samples
            .colours
            .iter()
            .zip(&classes)
            .zip(&offsets)
            .filter_map(|((c, k), (x, y))| match (c, k) {
                (Some(c), Class::Iris) => Some((
                    1.0 - 0.7 * ((x - pupil.0).hypot(y - pupil.1) / IRIS_RADIUS).powi(2),
                    *c,
                )),
                _ => None,
            })
            .collect();
        weighted.sort_by(|a, b| lum(a.1).total_cmp(&lum(b.1)));
        let lo = ((weighted.len() as f32) * IRIS_TRIM.0).floor() as usize;
        let hi = (((weighted.len() as f32) * IRIS_TRIM.1).ceil() as usize).min(weighted.len());
        let band = weighted
            .get(lo..hi.max(lo + 1))
            .unwrap_or(weighted.as_slice());
        let (mut s, mut n) = ([0.0f32; 3], 0.0f32);
        for (w, c) in band {
            for i in 0..3 {
                s[i] += w * c[i];
            }
            n += w;
        }
        let mut sats: Vec<f32> = weighted.iter().map(|(_, c)| saturation(*c)).collect();
        sats.sort_by(f32::total_cmp);
        let median = sats.get(sats.len() / 2).copied().unwrap_or(0.0);
        (n > 0.0).then(|| saturate_to(s.map(|x| x / n), median))
    } else {
        // An iris in the skin's own colour (brown in brown): the ring's paint that is neither
        // pupil nor white, its median by brightness.
        let mut ring: Vec<[f32; 3]> = samples
            .colours
            .iter()
            .zip(&classes)
            .zip(&offsets)
            .filter(|((_, k), (x, y))| {
                matches!(k, Class::Skin | Class::Iris)
                    && (x - pupil.0).hypot(y - pupil.1) <= IRIS_RADIUS
            })
            .filter_map(|((c, _), _)| *c)
            .collect();
        ring.sort_by(|a, b| lum(*a).total_cmp(&lum(*b)));
        ring.get(ring.len() / 2).copied()
    }
    .unwrap_or(legacy);
    // An iris read as the skin itself found no painted eye (the find on a brow, an eye painted
    // solid black - the dark elves' battlemasters): FACE-02-12's colour where that is no skin,
    // else a dark brown.
    let skin_like = |c: [f32; 3]| {
        chroma_distance(c, skin) < skin_chroma
            && (SKIN_RATIO.0..SKIN_RATIO.1).contains(&(lum(c) / skin_l))
    };
    let iris_raw = if !skin_like(iris_raw) {
        iris_raw
    } else if !skin_like(legacy) {
        legacy
    } else {
        NO_IRIS
    };
    // irispaint71: the colour the eyeball's iris follows is the paint's own. A painted eye
    // whose white-beside search found no distinct iris disc - a solid black eye, a glowing
    // one, a pale iris no white marks - still has its paint: the disc that differs most from
    // the skin, pulled toward the eye's centre, and within it the darker or the brighter half
    // of the paint, whichever carries more brightness away from the skin (weighted), so a
    // black eye stays black, a glow stays yellow and a pale one pale. FACE-02-12's fallback
    // (legacy, then brown) is what made a glowing yellow eye brown and a black eye grey.
    let distinct = {
        let mut best: Option<(f32, (f32, f32), [f32; 3])> = None;
        for &(cx, cy) in offsets
            .iter()
            .filter(|(x, y)| (x / EYE_ELLIPSE.0).hypot(y / EYE_ELLIPSE.1) <= IRIS_CENTRE_ELLIPSE)
        {
            let disc: Vec<[f32; 3]> = samples
                .colours
                .iter()
                .zip(&offsets)
                .filter(|(_, (x, y))| (x - cx).hypot(y - cy) <= r)
                .filter_map(|(c, _)| *c)
                .collect();
            if disc.len() < 4 {
                continue;
            }
            let mut sorted = disc;
            sorted.sort_by(|a, b| lum(*a).total_cmp(&lum(*b)));
            let median = sorted[sorted.len() / 2];
            let score = paint_distance(median, skin) * (1.0 - 0.5 * cx.hypot(cy).min(1.0));
            if best.is_none_or(|b| score > b.0) {
                best = Some((score, (cx, cy), median));
            }
        }
        best.map(|(_, (cx, cy), _)| {
            // The two halves of the disc's paint, each weighted by how far it stands from the
            // skin's brightness and by its place in the disc.
            let mut dark = ([0.0f32; 3], 0.0f32, 0.0f32);
            let mut bright = ([0.0f32; 3], 0.0f32, 0.0f32);
            for (c, (x, y)) in samples.colours.iter().zip(&offsets) {
                let Some(c) = c else { continue };
                let d = (x - cx).hypot(y - cy);
                if d > r {
                    continue;
                }
                let w = 1.0 - 0.7 * (d / r).powi(2);
                let (slot, away) = if lum(*c) < skin_l {
                    (&mut dark, skin_l - lum(*c))
                } else {
                    (&mut bright, lum(*c) - skin_l)
                };
                for i in 0..3 {
                    slot.0[i] += w * away * c[i];
                }
                slot.1 += w * away;
                slot.2 += w;
            }
            let mean_of =
                |side: ([f32; 3], f32, f32)| (side.1 > 0.0).then(|| side.0.map(|x| x / side.1));
            // The brighter half only where it is a glow - saturated paint, not just a pale
            // lid or a white highlight - and holds a share of the darker half's pull; else the
            // half that carries more brightness away from the skin.
            let bright_colour = mean_of(bright);
            let glow = bright_colour.is_some_and(|c| {
                let hi = c[0].max(c[1]).max(c[2]);
                let lo = c[0].min(c[1]).min(c[2]);
                hi > 1e-3 && (hi - lo) / hi > GLOW_SATURATION && bright.1 > GLOW_SHARE * dark.1
            });
            let side = if glow || bright.1 > dark.1 {
                bright
            } else {
                dark
            };
            mean_of(side).unwrap_or_else(|| {
                mean(
                    &samples
                        .colours
                        .iter()
                        .filter_map(|c| *c)
                        .collect::<Vec<_>>(),
                )
                .unwrap_or(legacy)
            })
        })
    };
    let eye_mean = mean(
        &samples
            .colours
            .iter()
            .zip(&inside)
            .filter(|(_, i)| **i)
            .filter_map(|(c, _)| *c)
            .collect::<Vec<_>>(),
    )
    .unwrap_or(legacy);
    let disc = between
        && (chroma_distance(iris_raw, skin) >= 1.2 * skin_chroma
            || !(SKIN_RATIO.0..SKIN_RATIO.1).contains(&(lum(iris_raw) / skin_l)));
    let reference = if disc {
        iris_raw
    } else {
        distinct.filter(|c| !skin_like(*c)).unwrap_or_else(|| {
            if !skin_like(iris_raw) {
                iris_raw
            } else if !skin_like(legacy) {
                legacy
            } else {
                NO_IRIS
            }
        })
    };
    // The painted white beside the disc (facepolish79): white-class samples in a row that
    // holds the eye (iris-class, or dark-class where the painted iris sits in the dark
    // upper eye as on the elves), within WHITE_BESIDE_STEPS samples horizontally of the
    // eye's edge in that row (outside its span), not below WHITE_BESIDE_BAND under the
    // iris-class centroid. The under-eye band of bright pale skin is white-class too but
    // sits in rows below the disc or past a skin gap, and counted it as the sclera of a
    // solid black eye. Fallback: none beside the disc, but plenty of white-class paint at
    // disc height (its centroid not below the disc's) - the old all-whites mean.
    let beside_white = {
        let (cols, _, _) = EyeSamples::offsets();
        let mut cy_sum = 0.0f32;
        let mut cn = 0usize;
        for (cl, (_, y)) in classes.iter().zip(&offsets) {
            if *cl == Class::Iris {
                cy_sum += y;
                cn += 1;
            }
        }
        let mut list: Vec<[f32; 3]> = Vec::new();
        if cn > 0 {
            let cy = cy_sum / cn as f32;
            for (r, row) in classes.chunks(cols).enumerate() {
                let Some((_, y)) = offsets.get(r * cols).copied() else {
                    continue;
                };
                if y < cy - WHITE_BESIDE_BAND {
                    continue;
                }
                let targets: Vec<usize> = row
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| matches!(c, Class::Iris | Class::Dark))
                    .map(|(i, _)| i)
                    .collect();
                let (Some(first), Some(last)) = (targets.first(), targets.last()) else {
                    continue;
                };
                let colours = samples.colours.chunks(cols).nth(r).unwrap_or(&[]);
                for (ci, cl) in row.iter().enumerate() {
                    if *cl != Class::White || (ci >= *first && ci <= *last) {
                        continue;
                    }
                    let steps = targets
                        .iter()
                        .map(|tc| ci.abs_diff(*tc))
                        .min()
                        .unwrap_or(usize::MAX);
                    if steps == 0 || steps > WHITE_BESIDE_STEPS {
                        continue;
                    }
                    if let Some(Some(c)) = colours.get(ci) {
                        // Bright skin beside the eye (the dark elves' pale under-eye band
                        // and cheek highlight) has the skin's chroma at up to ~1.6x its
                        // brightness; painted sclera holds a greyer chroma than the skin.
                        // The chroma floor is WHITE_CHROMA, not the local spread: at a
                        // sampling centre shifted a few millimetres the ring reads uniform
                        // skin (spread near 0) and the band's chroma (0.04 from the skin)
                        // would pass as not-skin.
                        let ratio = lum(*c) / skin_l;
                        if chroma_distance(*c, skin) < skin_chroma.max(WHITE_CHROMA)
                            && (SKIN_RATIO.0..1.7).contains(&ratio)
                        {
                            continue;
                        }
                        list.push(*c);
                    }
                }
            }
            if list.len() < MIN_BESIDE_WHITES {
                // The fallback keeps every white-class sample (an elf's sclera paint is
                // skin-coloured by design; the centroid gate below is what separates it
                // from the dark elves' under-eye band).
                let whites: Vec<([f32; 3], f32)> = samples
                    .colours
                    .iter()
                    .zip(&classes)
                    .zip(&offsets)
                    .filter_map(|((c, cl), (_, y))| {
                        if *cl == Class::White {
                            c.map(|c| (c, *y))
                        } else {
                            None
                        }
                    })
                    .collect();
                if whites.len() >= MIN_WHITES {
                    let mean_y = whites.iter().map(|(_, y)| y).sum::<f32>() / whites.len() as f32;
                    if mean_y >= cy - WHITE_BESIDE_BAND / 2.0 {
                        list = whites.into_iter().map(|(c, _)| c).collect();
                    }
                }
            }
        }
        (list.len() >= MIN_BESIDE_WHITES)
            .then(|| mean(&list))
            .flatten()
    };
    EyePaint {
        solid: None,
        lashes: None,
        lash_thick: 0.0,
        iris: hold_lum(reference, if disc { IRIS_LUM } else { EYE_MEAN_LUM }),
        iris_raw: reference,
        eye_mean,
        disc,
        pupil: [pupil.0, pupil.1],
        between,
        white: beside_white,
        iris_count: iris_list.len(),
        whites: white_count,
        legacy,
        samples,
        classes,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A painted eye: skin, a white ellipse, a green iris disc with a dark pupil.
    fn painted(iris: [f32; 3]) -> EyeSamples {
        let skin = [0.75, 0.55, 0.42];
        EyeSamples::sample(|x, y| {
            let r = x.hypot(y);
            Some(if r < 0.08 {
                [0.03, 0.03, 0.03]
            } else if r < 0.3 {
                iris
            } else if (x / 0.9).hypot(y / 0.4) < 1.0 {
                [0.85, 0.84, 0.8]
            } else {
                skin
            })
        })
    }

    /// Heroface81: a mean of blends keeps its brightness and takes its samples' saturation; a
    /// colour already as saturated, grey and black are unchanged, and nothing leaves 0..1.
    #[test]
    fn a_greyed_mean_takes_its_samples_saturation() {
        let grey_olive = [0.29, 0.29, 0.18];
        let out = saturate_to(grey_olive, 0.6);
        assert!((lum(out) - lum(grey_olive)).abs() < 1e-3, "{out:?}");
        assert!(saturation(out) > saturation(grey_olive) + 0.1, "{out:?}");
        assert!(out.iter().all(|c| (0.0..=1.0).contains(c)));
        assert_eq!(saturate_to(grey_olive, 0.2), grey_olive);
        assert_eq!(saturate_to([0.5; 3], 0.6), [0.5; 3]);
        assert_eq!(saturate_to([0.0; 3], 0.6), [0.0; 3]);
    }

    /// Heroface81: a painted iris whose samples are partly blends with a black pupil reads its
    /// paint, not the blends' mean: brighter than the plain mean of its samples.
    #[test]
    fn the_iris_reads_its_paint_not_its_blends_with_the_pupil() {
        let skin = [0.75, 0.55, 0.42];
        let green = [0.46, 0.52, 0.27];
        let samples = EyeSamples::sample(|x, y| {
            let r = x.hypot(y);
            Some(if r < 0.08 {
                [0.03, 0.03, 0.03]
            } else if r < 0.18 {
                green.map(|c| c * 0.55)
            } else if r < 0.3 {
                green
            } else if (x / 0.9).hypot(y / 0.4) < 1.0 {
                [0.85, 0.84, 0.8]
            } else {
                skin
            })
        });
        let e = read(samples, skin, [0.4, 0.3, 0.2]);
        assert!(e.disc, "{e:?}");
        assert!(lum(e.iris_raw) > 0.8 * lum(green), "{e:?}");
        assert!(
            e.iris_raw[1] > e.iris_raw[0] && e.iris_raw[1] > e.iris_raw[2],
            "{e:?}"
        );
    }

    #[test]
    fn a_green_iris_reads_green() {
        let skin = [0.75, 0.55, 0.42];
        let e = read(painted([0.2, 0.4, 0.25]), skin, [0.4, 0.3, 0.2]);
        assert!(e.iris_count > 20, "{}", e.iris_count);
        assert!(
            chroma_distance(e.iris_raw, [0.2, 0.4, 0.25]) < 0.01,
            "{:?}",
            e.iris_raw
        );
        assert!(e.iris[1] > e.iris[0]);
        let w = e.white.unwrap_or([0.0; 3]);
        assert!((w[0] - 0.85).abs() < 0.01);
    }

    #[test]
    fn a_pale_grey_iris_stays_grey() {
        let skin = [0.75, 0.55, 0.42];
        let e = read(painted([0.5, 0.52, 0.55]), skin, [0.4, 0.3, 0.2]);
        assert!(chroma_distance(e.iris, [1.0; 3]) < 0.03, "{:?}", e.iris);
    }

    /// The dwarf's case: a pale grey iris off the find's centre, between whites, and a dark
    /// brown socket shadow on the other side - darker than the iris, but no white beside it.
    #[test]
    fn a_pale_iris_beside_a_dark_socket() {
        let skin = [0.5, 0.36, 0.26];
        let samples = EyeSamples::sample(|x, y| {
            let r = (x + 0.45).hypot(y);
            Some(if r < 0.07 {
                [0.03, 0.03, 0.03]
            } else if r < 0.28 {
                [0.55, 0.56, 0.57]
            } else if ((x + 0.45) / 0.75).hypot(y / 0.35) < 1.0 {
                [0.82, 0.8, 0.78]
            } else if (x - 0.65).hypot(y) < 0.3 {
                [0.18, 0.1, 0.08]
            } else {
                skin
            })
        });
        let e = read(samples, skin, [0.4, 0.3, 0.2]);
        assert!(
            chroma_distance(e.iris_raw, [1.0; 3]) < 0.02,
            "{:?}",
            e.iris_raw
        );
        assert!(lum(e.iris_raw) > 0.45, "{:?}", e.iris_raw);
    }

    /// `elf_ranger_cold2`: a green iris between whites on one eye, dark make-up over the other.
    #[test]
    fn an_iris_between_whites_speaks_for_an_eye_without_one() {
        let skin = [0.65, 0.5, 0.42];
        let eye = |x: f32, y: f32| {
            let r = x.hypot(y);
            if r < 0.07 {
                [0.03, 0.03, 0.03]
            } else if r < 0.28 {
                [0.16, 0.37, 0.12]
            } else if (x / 0.8).hypot(y / 0.35) < 1.0 {
                [0.82, 0.8, 0.78]
            } else {
                skin
            }
        };
        let made_up = |x: f32, y: f32| {
            if (x / 0.7).hypot(y / 0.3) < 1.0 {
                [0.03, 0.05, 0.12]
            } else if x > 0.7 && y.abs() < 0.1 {
                [0.82, 0.8, 0.78]
            } else {
                skin
            }
        };
        let samples = [
            EyeSamples::sample(|x, y| Some(made_up(x, y))),
            EyeSamples::sample(|x, y| Some(eye(x, y))),
        ];
        let alone = read(samples[1].clone(), skin, [0.4, 0.3, 0.2]);
        assert!(alone.disc);
        let pair = read_pair(samples, [skin; 2], [[0.4, 0.3, 0.2]; 2]);
        assert!(!pair[0].disc && pair[0].solid.is_none());
        assert_eq!(pair[0].iris_raw, alone.iris_raw);
        assert_eq!(pair[1].iris_raw, alone.iris_raw);
    }

    /// FACE-02-34, `blondlonghair2`: warm whites (0.05-0.09 from grey) beside a saturated skin,
    /// a mauve iris off the find's centre and a dark lash corner on the other side. The whites
    /// count, so the iris is found between them and not at the corner.
    ///
    /// FACE-02-38, `red_beardstepped`: the same with a dark lash band above the eye.
    #[test]
    fn a_green_iris_under_a_dark_band_between_pinkish_whites() {
        let skin = [0.65, 0.47, 0.33];
        let iris = [0.10, 0.21, 0.11];
        let samples = EyeSamples::sample(|x, y| {
            let r = (x + 0.3).hypot(y + 0.05);
            Some(if r < 0.06 {
                [0.03, 0.17, 0.07]
            } else if r < 0.22 {
                iris
            } else if (0.17..0.45).contains(&y) && x.abs() < 1.1 {
                [0.02, 0.01, 0.0]
            } else if ((x + 0.1) / 0.75).hypot(y / 0.17) < 1.0 && x < 0.35 {
                [0.78, 0.68, 0.6]
            } else if (x - 0.55).hypot(y) < 0.2 {
                [0.06, 0.04, 0.0]
            } else {
                skin
            })
        });
        let e = read(samples, skin, [0.28, 0.28, 0.19]);
        assert!(e.iris_raw[1] > e.iris_raw[0], "{:?}", e.iris_raw);
        assert!(chroma_distance(e.iris_raw, iris) < 0.03, "{:?}", e.iris_raw);
    }

    /// FACE-02-34's pair case (see above), with the search's warm whites.
    #[test]
    fn a_mauve_iris_between_warm_whites() {
        let skin = [0.45, 0.27, 0.19];
        let iris = [0.43, 0.35, 0.37];
        let samples = EyeSamples::sample(|x, y| {
            let r = (x + 0.4).hypot(y);
            Some(if r < 0.08 {
                [0.09, 0.05, 0.09]
            } else if r < 0.3 {
                iris
            } else if ((x + 0.3) / 0.8).hypot(y / 0.35) < 1.0 {
                [0.75, 0.62, 0.58]
            } else if (x - 0.7).hypot(y) < 0.25 {
                [0.14, 0.07, 0.07]
            } else {
                skin
            })
        });
        assert!(chroma_distance([0.75, 0.62, 0.58], [1.0; 3]) > WHITE_CHROMA);
        let e = read_warm(samples.clone(), skin, [0.4, 0.3, 0.2]);
        assert!(chroma_distance(e.iris_raw, iris) < 0.01, "{:?}", e.iris_raw);
        assert!(e.white.is_some());
        // The white test finds no white, but the search counts the warm whites (FACE-02-38):
        // the disc lies between them and not at the lash corner.
        let strict = read(samples.clone(), skin, [0.4, 0.3, 0.2]);
        assert!(strict.whites < MIN_WHITES);
        assert!(
            chroma_distance(strict.iris_raw, iris) < 0.01,
            "{:?}",
            strict.iris_raw
        );
        // As a pair with an eye the white test reads right, the warm reads are taken.
        let other = read(painted(iris), skin, [0.4, 0.3, 0.2]);
        assert!(chroma_distance(other.iris_raw, iris) < 0.01);
        let pair = read_pair([samples, painted(iris)], [skin; 2], [[0.4, 0.3, 0.2]; 2]);
        assert!(
            chroma_distance(pair[0].iris_raw, iris) < 0.01,
            "{:?}",
            pair[0].iris_raw
        );
        // Two eyes the white test reads alike stay as read.
        let alike = read_pair(
            [painted(iris), painted(iris)],
            [skin; 2],
            [[0.4, 0.3, 0.2]; 2],
        );
        assert_eq!(alike[0].iris_raw, other.iris_raw);
    }

    /// No painted eye in the grid (a find on the skin): never the skin's colour.
    #[test]
    fn no_painted_eye_is_no_skin_iris() {
        let skin = [0.7, 0.5, 0.38];
        let e = read(EyeSamples::sample(|_, _| Some(skin)), skin, skin);
        assert_eq!(e.iris_raw, NO_IRIS);
        let e = read(EyeSamples::sample(|_, _| Some(skin)), skin, [0.2, 0.2, 0.2]);
        assert_eq!(e.iris_raw, [0.2, 0.2, 0.2]);
    }

    /// A solid black painted eye (`figure_darkelf_sorcerer_warm`): the disc is black and the
    /// only bright paint in the ellipse is the pale under-eye band below it. No white stands
    /// beside the disc, so no white is found (facepolish79) - the sclera then takes the eye's
    /// own dark colour instead of the band's tint.
    #[test]
    fn a_black_eye_with_a_pale_band_below_it_has_no_white() {
        let skin = [0.587, 0.522, 0.461];
        let samples = EyeSamples::sample(|x, y| {
            let r = x.hypot(y);
            let in_ellipse = (x / 1.1).hypot(y / 0.6) < 1.0;
            Some(if r < 0.12 {
                [0.03, 0.03, 0.03]
            } else if r < 0.38 {
                [0.11, 0.11, 0.09]
            } else if in_ellipse && y < -0.28 {
                [0.85, 0.79, 0.77]
            } else {
                skin
            })
        });
        let e = read(samples, skin, [0.30, 0.22, 0.15]);
        assert!(e.white.is_none(), "white {:?}", e.white);
        assert!(lum(e.iris_raw) < 0.2, "{:?}", e.iris_raw);
    }

    /// The pair borrow (facepolish79): an eye whose beside-disc white the lid hides takes
    /// its pair's white - the eyes are painted alike.
    #[test]
    fn a_black_eye_borrows_its_pairs_white() {
        let skin = [0.587, 0.522, 0.461];
        let black = EyeSamples::sample(|x, y| {
            let r = x.hypot(y);
            let in_ellipse = (x / 1.1).hypot(y / 0.6) < 1.0;
            Some(if r < 0.38 {
                [0.11, 0.11, 0.09]
            } else if in_ellipse && y < -0.28 {
                [0.85, 0.79, 0.77]
            } else {
                skin
            })
        });
        let pair = read_pair(
            [painted([0.2, 0.4, 0.25]), black],
            [skin, skin],
            [[0.4, 0.3, 0.2]; 2],
        );
        assert!(pair[0].white.is_some(), "{:?}", pair[0].white);
        assert_eq!(pair[1].white, pair[0].white);
    }

    /// No iris paint distinct from the skin (brown in brown): the ring's middle paint.
    #[test]
    fn a_brown_iris_in_brown_skin() {
        let skin = [0.6, 0.42, 0.3];
        let e = read(painted([0.3, 0.21, 0.15]), skin, [0.4, 0.3, 0.2]);
        assert!(chroma_distance(e.iris_raw, skin) < 0.02, "{:?}", e.iris_raw);
        assert!(lum(e.iris_raw) < 0.3, "{:?}", e.iris_raw);
    }

    /// FACE-02-54: an eye painted in the skin's own browns (a tan white, a dark iris, a lash
    /// line) gets that tan as its white, and its lash line; one painted black all over gets no
    /// white from the pale skin beside it, and a glowing one none either.
    #[test]
    fn a_tan_white_is_a_white_and_a_black_or_glowing_eye_has_none() {
        let skin = [0.62, 0.46, 0.37];
        let eye = |white: [f32; 3], iris: [f32; 3], lid: [f32; 3], at: f32| {
            EyeSamples::sample(move |x, y| {
                let x = x - at;
                let inside = (x / 0.9).hypot(y / 0.4) < 1.0;
                Some(if inside && x.hypot(y) < 0.3 {
                    iris
                } else if inside {
                    white
                } else if y > 0.0 && (x / 1.0).hypot(y / 0.55) < 1.0 {
                    lid
                } else {
                    skin
                })
            })
        };
        let pair = |s: EyeSamples| read_pair([s.clone(), s], [skin; 2], [NO_IRIS; 2]);
        let line = [0.10, 0.06, 0.05];
        let tan = [0.60, 0.44, 0.35];
        for e in pair(eye(tan, [0.2, 0.13, 0.1], line, 0.0)) {
            assert_eq!(e.solid, None);
            let w = e.white.unwrap();
            assert!(
                chroma_distance(w, tan) < 0.01 && lum(w) > 0.8 * lum(tan),
                "{w:?}"
            );
            let [_, upper] = e.lashes.unwrap();
            assert!(lum(upper) < 0.35 * lum(skin), "{upper:?}");
            assert!((0.05..0.35).contains(&e.lash_thick), "{}", e.lash_thick);
        }
        let black = [0.05, 0.05, 0.05];
        for at in [0.0, 0.3] {
            for e in pair(eye(black, black, [0.9, 0.88, 0.87], at)) {
                assert_eq!(e.white, None, "painted black, {at} off");
                let c = e.solid.unwrap();
                assert!(lum(c) < 0.08, "{c:?}");
            }
        }
        let glow = [0.95, 0.9, 0.55];
        assert!(pair(eye(glow, glow, line, 0.0))
            .iter()
            .all(|e| e.white.is_none() && e.solid.is_some_and(|c| lum(c) > 0.8)));
    }
}
