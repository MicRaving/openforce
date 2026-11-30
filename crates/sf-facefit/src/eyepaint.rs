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
/// The iris is drawn within this brightness (ours: FACE-02-12's band 0.12-0.45, the top
/// raised so a pale grey painted iris stays pale).
pub const IRIS_LUM: (f32, f32) = (0.12, 0.55);
/// The iris where the paint shows none (FACE-02-12's default, ours).
pub const NO_IRIS: [f32; 3] = [0.30, 0.22, 0.15];
/// FACE-02-12's band, for its colour on the record.
pub const LEGACY_IRIS_LUM: (f32, f32) = (0.12, 0.45);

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
    /// The iris colour the eyeball is drawn in (brightness held to [`IRIS_LUM`]).
    pub iris: [f32; 3],
    /// The painted iris's own mean, before the brightness band.
    pub iris_raw: [f32; 3],
    /// The painted white's mean (None: no white found).
    pub white: Option<[f32; 3]>,
    /// Iris samples found in the ellipse.
    pub iris_count: usize,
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
    if apart(&strict) <= PAIR_AGREE || strict.iter().all(|e| e.whites >= MIN_WHITES) {
        return strict;
    }
    let warm = [
        read_warm(s0, skin[0], legacy[0]),
        read_warm(s1, skin[1], legacy[1]),
    ];
    if apart(&warm) <= PAIR_AGREE {
        warm
    } else {
        strict
    }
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
    let pupil = warm_search.or(strict).map_or((0.0, 0.0), |b| b.1);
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
        // Weighted toward the iris's middle (its edge meets lid paint).
        let (mut s, mut n) = ([0.0f32; 3], 0.0f32);
        for ((c, k), (x, y)) in samples.colours.iter().zip(&classes).zip(&offsets) {
            if let (Some(c), Class::Iris) = (c, k) {
                let w = 1.0 - 0.7 * ((x - pupil.0).hypot(y - pupil.1) / IRIS_RADIUS).powi(2);
                for i in 0..3 {
                    s[i] += w * c[i];
                }
                n += w;
            }
        }
        (n > 0.0).then(|| s.map(|x| x / n))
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
    EyePaint {
        iris: hold_lum(iris_raw, IRIS_LUM),
        iris_raw,
        white: mean(&of(Class::White)),
        iris_count: iris_list.len(),
        whites: white_count,
        legacy,
        samples,
        classes,
    }
}

#[cfg(test)]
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

    /// No iris paint distinct from the skin (brown in brown): the ring's middle paint.
    #[test]
    fn a_brown_iris_in_brown_skin() {
        let skin = [0.6, 0.42, 0.3];
        let e = read(painted([0.3, 0.21, 0.15]), skin, [0.4, 0.3, 0.2]);
        assert!(chroma_distance(e.iris_raw, skin) < 0.02, "{:?}", e.iris_raw);
        assert!(lum(e.iris_raw) < 0.3, "{:?}", e.iris_raw);
    }
}
