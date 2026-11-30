// SPDX-License-Identifier: GPL-3.0-or-later
//! The mouth's inside after the fit (FACE-02-12, C2): teeth and tongue placed so that an open
//! vowel shows the upper teeth under the upper lip and the tongue lies under the lower teeth.
//! Numbers are **ours**.
//!
//! The fit carries the template's teeth with the face around them. On the shipped heads the
//! upper incisors end up wholly behind the upper lip (no teeth on `jawOpen`) and the tongue's
//! back rises above the lower incisors (from the front it fills the opening). Both are moved
//! here, after the shapes are carried (a translation leaves a carried delta as it is):
//!
//! 1. The upper teeth and upper gums drop until the incisal edge is [`INCISAL_SHOW`] below the
//!    lip line (the stomion), at most [`MAX_TEETH_DROP`], less if they would stand out through
//!    the closed lips.
//! 0. The lips close at rest (FACE-02-32): ICT's neutral leaves them parted, and the upper
//!    teeth showed through the slit.
//! 2. The tongue's front sinks until its top stays [`TONGUE_CLEARANCE`] under the lower incisal
//!    edge, fading to nothing at its root, at most [`MAX_TONGUE_DROP`].

use sf_face::v3::{self, V3};

use crate::fit::Fit;
use crate::ict::{Part, Template, LANDMARK_68, NARROW_VERTICES};
use crate::insert::poke_depth;
use crate::surface::TriGrid;

/// The upper incisal edge below the lip line, head widths (ours: ~1.3 mm on a hero).
pub const INCISAL_SHOW: f32 = 0.008;
pub const MAX_TEETH_DROP: f32 = 0.02;
/// The tongue's top under the lower incisal edge, head widths (ours).
pub const TONGUE_CLEARANCE: f32 = 0.006;
pub const MAX_TONGUE_DROP: f32 = 0.04;

/// What was moved (head widths).
#[derive(Clone, Copy, Debug, Default)]
pub struct MouthFix {
    pub upper_tip_before: f32,
    pub teeth_drop: f32,
    pub tongue_above_before: f32,
    pub tongue_drop: f32,
    pub tongue_vertices: usize,
    /// How far `jawOpen` 1 lowers the tongue's top beyond the jaw (head widths).
    pub tongue_flatten: f32,
    /// The widest gap between the inner lips at rest before the seal (head widths).
    pub lip_gap: f32,
}

/// The skin within this distance of the lips' meeting line closes the rest gap, fading to
/// nothing at it (ours, head widths: about the height of a lip's red).
pub const LIP_SEAL_REACH: f32 = 0.03;
/// The share of the rest gap left open (ours): closed fully, the two lips' inner surfaces lay
/// in one plane and crossed each other at the corners (FACE-02-32).
pub const LIP_SEAL_LEFT: f32 = 0.1;
/// How far behind the lips' meeting line the seal fades out, head widths (ours).
pub const LIP_SEAL_DEPTH: f32 = 0.02;

/// FACE-02-32: ICT's neutral face has its lips parted (the inner lip points 61-63 stand
/// 0.006-0.009 head widths over 67-65 after the fit), and at rest the upper teeth showed through
/// that slit as a thin light-grey line where the lips meet. The skin is closed at rest: along
/// the mouth's width the gap between the inner lip pairs (none at the corners 60 and 64) is
/// interpolated; a narrow-face vertex within [`LIP_SEAL_REACH`] of the middle between them moves
/// half the gap toward it, fading with the distance. The shapes keep their carried deltas, so the
/// jaw opens the mouth from closed lips. Returns the widest gap, head widths.
fn seal_lips(fit: &mut Fit, forward: V3, up: V3, side: V3) -> f32 {
    let hw = fit.head_width;
    let reach = LIP_SEAL_REACH * hw;
    let at = |i: usize| {
        LANDMARK_68
            .get(i)
            .and_then(|v| fit.positions.get(*v as usize))
            .copied()
    };
    let (Some(left), Some(right)) = (at(60), at(64)) else {
        return 0.0;
    };
    let origin = v3::scale(v3::add(left, right), 0.5);
    let across = |q: V3| v3::dot(v3::sub(q, origin), side);
    // Stations across the mouth: (across, middle, gap vector from the lower to the upper lip).
    let mut stations: Vec<(f32, V3, V3)> = vec![(across(left), left, [0.0; 3])];
    for (a, b) in [(61, 67), (62, 66), (63, 65)] {
        let (Some(upper), Some(lower)) = (at(a), at(b)) else {
            return 0.0;
        };
        stations.push((
            across(v3::scale(v3::add(upper, lower), 0.5)),
            v3::scale(v3::add(upper, lower), 0.5),
            v3::sub(upper, lower),
        ));
    }
    stations.push((across(right), right, [0.0; 3]));
    stations.sort_by(|x, y| x.0.total_cmp(&y.0));
    let widest = stations
        .iter()
        .map(|s| v3::dot(s.2, up).max(0.0))
        .fold(0.0f32, f32::max);
    let (Some(first), Some(last)) = (stations.first().copied(), stations.last().copied()) else {
        return 0.0;
    };
    let station = |s: f32| -> Option<(V3, V3)> {
        if s < first.0 - reach || s > last.0 + reach {
            return None;
        }
        if s <= first.0 {
            return Some((first.1, first.2));
        }
        if s >= last.0 {
            return Some((last.1, last.2));
        }
        stations.windows(2).find_map(|w| {
            let (a, b) = (w[0], w[1]);
            (s >= a.0 && s <= b.0).then(|| {
                let t = if b.0 > a.0 {
                    (s - a.0) / (b.0 - a.0)
                } else {
                    0.0
                };
                (v3::lerp(a.1, b.1, t), v3::lerp(a.2, b.2, t))
            })
        })
    };
    let n = fit.positions.len().min(NARROW_VERTICES);
    for v in 0..n {
        let q = fit.positions[v];
        let Some((middle, gap)) = station(across(q)) else {
            continue;
        };
        let g = v3::dot(gap, up);
        if g <= 0.0 {
            continue;
        }
        let rel = v3::sub(q, middle);
        let h = v3::dot(rel, up);
        // Only the lips: within reach of the middle, up and down and in depth.
        let off = v3::len(v3::sub(rel, v3::scale(up, h)));
        if h.abs() >= reach || off >= 2.0 * reach {
            continue;
        }
        // The height closed, never past the middle: all of it from the lip's inner edge (half
        // the gap from the middle) in, fading to none at `reach`.
        let half = 0.5 * g;
        let close = 1.0 - LIP_SEAL_LEFT;
        let shift = if h.abs() <= half {
            h.abs() * close
        } else {
            let t = ((h.abs() - half) / (reach - half).max(1e-9)).min(1.0);
            half * close * (1.0 - t).powi(2)
        };
        // Along the gap's own direction (the lower lip also sits a little behind the upper).
        // In depth: the lips' front up to their inner edge in full, nothing from
        // `LIP_SEAL_DEPTH` behind it (the lips' inner surfaces roll back into the mouth, and
        // closing them by height turned some of them through each other).
        let behind = -v3::dot(rel, forward);
        let depth_w = (1.0 - behind / (LIP_SEAL_DEPTH * hw)).clamp(0.0, 1.0);
        let step = v3::scale(gap, depth_w * shift / g);
        fit.positions[v] = if h >= 0.0 {
            v3::sub(q, step)
        } else {
            v3::add(q, step)
        };
    }
    widest / hw
}

/// The most the open jaw flattens the tongue, head widths (ours).
pub const MAX_TONGUE_FLATTEN: f32 = 0.06;

/// Connected components of `triangles` (labels per vertex, `u32::MAX` for none).
fn components(triangles: &[[u32; 3]], n: usize) -> Vec<u32> {
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn root(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            let up = p[p[x as usize] as usize];
            p[x as usize] = up;
            x = up;
        }
        x
    }
    let mut used = vec![false; n];
    for t in triangles {
        for v in t {
            used[*v as usize] = true;
        }
        let a = root(&mut parent, t[0]);
        for v in &t[1..] {
            let b = root(&mut parent, *v);
            if a != b {
                parent[b as usize] = a;
            }
        }
    }
    (0..n as u32)
        .map(|v| {
            if used[v as usize] {
                root(&mut parent, v)
            } else {
                u32::MAX
            }
        })
        .collect()
}

/// Place the teeth and the tongue. Changes `fit.positions`.
pub fn place(
    template: &Template,
    fit: &mut Fit,
    jaw_open: Option<&mut [V3]>,
    forward: V3,
    up: V3,
    side: V3,
) -> MouthFix {
    let hw = fit.head_width;
    let n = fit.positions.len();
    let mut out = MouthFix {
        lip_gap: seal_lips(fit, forward, up, side),
        ..MouthFix::default()
    };
    let p = |fit: &Fit, i: u32| fit.positions[i as usize];
    let stomion = v3::scale(
        v3::add(p(fit, LANDMARK_68[62]), p(fit, LANDMARK_68[66])),
        0.5,
    );
    let height = |q: V3| v3::dot(v3::sub(q, stomion), up);
    let across = |q: V3| v3::dot(v3::sub(q, stomion), side).abs();
    let ahead = |q: V3| v3::dot(v3::sub(q, stomion), forward);
    // Components of teeth and of gums+tongue (template position triangles).
    let teeth_tris = template.position_triangles(|v| Part::of_vertex(v) == Part::Teeth);
    let gums_tris = template.position_triangles(|v| Part::of_vertex(v) == Part::GumsTongue);
    let tooth = components(&teeth_tris, n);
    let gum = components(&gums_tris, n);
    let mean_height = |labels: &[u32], l: u32, fit: &Fit| {
        let (mut s, mut c) = (0.0f32, 0usize);
        for (v, x) in labels.iter().enumerate() {
            if *x == l {
                s += height(fit.positions[v]);
                c += 1;
            }
        }
        s / c.max(1) as f32
    };
    let mut tooth_ids: Vec<u32> = tooth.iter().copied().filter(|x| *x != u32::MAX).collect();
    tooth_ids.sort_unstable();
    tooth_ids.dedup();
    let upper_teeth: Vec<u32> = tooth_ids
        .iter()
        .copied()
        .filter(|l| mean_height(&tooth, *l, fit) > 0.0)
        .collect();
    let mut gum_ids: Vec<u32> = gum.iter().copied().filter(|x| *x != u32::MAX).collect();
    gum_ids.sort_unstable();
    gum_ids.dedup();
    // Upper gums: above the lip line; the tongue: the gums+tongue component reaching furthest
    // back below it (the lower gum hugs the lower teeth, the tongue lies behind them).
    let upper_gums: Vec<u32> = gum_ids
        .iter()
        .copied()
        .filter(|l| mean_height(&gum, *l, fit) > 0.0)
        .collect();
    if std::env::var_os("MOUTH_DEBUG").is_some() {
        for l in &gum_ids {
            let vs: Vec<V3> = (0..n)
                .filter(|v| gum[*v] == *l)
                .map(|v| fit.positions[v])
                .collect();
            let hs: Vec<f32> = vs.iter().map(|q| height(*q) / hw).collect();
            let fs: Vec<f32> = vs.iter().map(|q| ahead(*q) / hw).collect();
            eprintln!(
                "gums comp {l}: {} verts, height {:.3}..{:.3}, ahead {:.3}..{:.3}",
                vs.len(),
                hs.iter().copied().fold(f32::MAX, f32::min),
                hs.iter().copied().fold(f32::MIN, f32::max),
                fs.iter().copied().fold(f32::MAX, f32::min),
                fs.iter().copied().fold(f32::MIN, f32::max)
            );
        }
        eprintln!(
            "teeth comps {}, upper {}",
            tooth_ids.len(),
            upper_teeth.len()
        );
    }
    // 1. The upper teeth.
    let upper: Vec<usize> = (0..n)
        .filter(|v| {
            (tooth[*v] != u32::MAX && upper_teeth.contains(&tooth[*v]))
                || (gum[*v] != u32::MAX && upper_gums.contains(&gum[*v]))
        })
        .collect();
    let incisors: Vec<f32> = upper
        .iter()
        .filter(|v| tooth[**v] != u32::MAX)
        .map(|v| fit.positions[*v])
        .filter(|q| across(*q) < 0.04 * hw)
        .map(height)
        .collect();
    // Measured against the upper lip's edge with the jaw open (where the teeth must show), or
    // the lip line at rest.
    let lip_edge = jaw_open
        .as_deref()
        .and_then(|d| d.get(LANDMARK_68[62] as usize))
        .map_or(0.0, |d| {
            height(v3::add(p(fit, LANDMARK_68[62]), *d)).min(0.0)
        });
    let tip = incisors.iter().copied().fold(f32::MAX, f32::min) - lip_edge;
    if tip.is_finite() && tip < f32::MAX / 2.0 {
        out.upper_tip_before = tip / hw;
        // Checked at rest and with the jaw open (the upper gums must not come through the
        // stretched upper lip).
        let skin = TriGrid::new(&fit.positions, &fit.narrow_triangles);
        let jaw_d: Option<Vec<V3>> = jaw_open.as_deref().map(|d| d.to_vec());
        let skin_open = jaw_d.as_ref().map(|d| {
            let o: Vec<V3> = fit
                .positions
                .iter()
                .zip(d)
                .map(|(p, x)| v3::add(*p, *x))
                .collect();
            TriGrid::new(&o, &fit.narrow_triangles)
        });
        let poke_of = |fit_pos: &[V3]| -> f32 {
            let ids = || upper.iter().map(|v| *v as u32);
            let rest = poke_depth(fit_pos, &skin, ids(), forward, 0.3 * hw);
            let open = match (&skin_open, &jaw_d) {
                (Some(g), Some(d)) => {
                    let moved: Vec<V3> = fit_pos
                        .iter()
                        .zip(d)
                        .map(|(p, x)| v3::add(*p, *x))
                        .collect();
                    poke_depth(&moved, g, ids(), forward, 0.3 * hw)
                }
                _ => 0.0,
            };
            rest.max(open)
        };
        let base = poke_of(&fit.positions);
        let mut drop = (tip + INCISAL_SHOW * hw).clamp(0.0, MAX_TEETH_DROP * hw);
        while drop > 0.0005 * hw {
            let mut moved = fit.positions.clone();
            for v in &upper {
                moved[*v] = v3::sub(moved[*v], v3::scale(up, drop));
            }
            if poke_of(&moved) <= base + 0.001 * hw {
                fit.positions = moved;
                break;
            }
            drop *= 0.5;
        }
        if drop > 0.0005 * hw {
            out.teeth_drop = drop / hw;
        }
    }
    // 2. The tongue. ICT's gums and tongue are one connected mesh; the tongue is the part below
    // the lip line that keeps away from the teeth (the gums hug them): weight 0 within 1.2 % of
    // a head width of a tooth, 1 from 3 % (ours).
    let lower_teeth: Vec<V3> = (0..n)
        .filter(|v| tooth[*v] != u32::MAX && !upper_teeth.contains(&tooth[*v]))
        .map(|v| fit.positions[v])
        .collect();
    let lower_tip = lower_teeth
        .iter()
        .copied()
        .filter(|q| across(*q) < 0.04 * hw)
        .map(height)
        .fold(f32::MIN, f32::max);
    // The gums hug the teeth's necks and roots; the tongue's tip lies against the lower
    // incisors' crowns. So the distance is taken to each tooth's root half only (the half away
    // from its biting edge).
    let all_teeth: Vec<V3> = {
        let mut range: std::collections::BTreeMap<u32, (f32, f32)> = Default::default();
        for v in 0..n {
            if tooth[v] != u32::MAX {
                let h = height(fit.positions[v]);
                let e = range.entry(tooth[v]).or_insert((f32::MAX, f32::MIN));
                *e = (e.0.min(h), e.1.max(h));
            }
        }
        (0..n)
            .filter(|v| tooth[*v] != u32::MAX)
            .filter(|v| {
                let (lo, hi) = range[&tooth[*v]];
                let h = height(fit.positions[*v]);
                let mid = 0.5 * (lo + hi);
                if upper_teeth.contains(&tooth[*v]) {
                    h >= mid
                } else {
                    h <= mid
                }
            })
            .map(|v| fit.positions[v])
            .collect()
    };
    let tongue_weight: Vec<(usize, f32)> = (0..n)
        .filter(|v| gum[*v] != u32::MAX && height(fit.positions[*v]) < 0.0)
        .map(|v| {
            let q = fit.positions[v];
            let d = all_teeth
                .iter()
                .map(|t| v3::len(v3::sub(*t, q)))
                .fold(f32::MAX, f32::min);
            (v, v3::smoothstep(0.012 * hw, 0.03 * hw, d))
        })
        .filter(|(_, w)| *w > 0.0)
        .collect();
    if !tongue_weight.is_empty() && lower_tip > f32::MIN {
        let ids: Vec<usize> = tongue_weight
            .iter()
            .filter(|(_, w)| *w > 0.99)
            .map(|(v, _)| *v)
            .collect();
        out.tongue_vertices = ids.len();
        let (front, back) = ids.iter().fold((f32::MIN, f32::MAX), |(f, b), v| {
            let a = ahead(fit.positions[*v]);
            (f.max(a), b.min(a))
        });
        // The tongue's top over its front three quarters (its back hump, seen over the lower
        // teeth from the front, would fill an open mouth).
        let cut = back + 0.25 * (front - back);
        let top = ids
            .iter()
            .map(|v| fit.positions[*v])
            .filter(|q| ahead(*q) > cut)
            .map(height)
            .fold(f32::MIN, f32::max);
        out.tongue_above_before = (top - lower_tip) / hw;
        let drop = (top - (lower_tip - TONGUE_CLEARANCE * hw)).clamp(0.0, MAX_TONGUE_DROP * hw);
        if drop > 0.0 && (front - back) > 1e-9 {
            for (v, tw) in &tongue_weight {
                // Whole over the front three quarters, fading to half at the root (ours).
                let w = tw * (0.5 + 0.5 * v3::smoothstep(back, cut, ahead(fit.positions[*v])));
                fit.positions[*v] = v3::sub(fit.positions[*v], v3::scale(up, drop * w));
            }
            out.tongue_drop = drop / hw;
        }
        let _ = &lower_teeth;
        // 3. With the jaw open the tongue flattens (a corrective on `jawOpen`): its top, hump
        // included, comes down to the lower incisal edge, each vertex by its height in the
        // tongue (the floor stays).
        if let Some(jaw) = jaw_open {
            let open = |fit: &Fit, v: usize| v3::add(fit.positions[v], jaw[v]);
            let lower_open = (0..n)
                .filter(|v| tooth[*v] != u32::MAX && !upper_teeth.contains(&tooth[*v]))
                .map(|v| open(fit, v))
                .filter(|q| across(*q) < 0.04 * hw)
                .map(height)
                .fold(f32::MIN, f32::max);
            let heights: Vec<f32> = ids.iter().map(|v| height(open(fit, *v))).collect();
            let top = heights.iter().copied().fold(f32::MIN, f32::max);
            let bottom = heights.iter().copied().fold(f32::MAX, f32::min);
            let extra =
                (top - (lower_open - TONGUE_CLEARANCE * hw)).clamp(0.0, MAX_TONGUE_FLATTEN * hw);
            if extra > 0.0 && top > bottom {
                // Never through the open lips and chin: the flatten halves until the tongue
                // stands out through the skin no more than before it (ours: 0.1 % of a head
                // width of slack).
                let opened: Vec<V3> = (0..n).map(|v| open(fit, v)).collect();
                let skin = TriGrid::new(&opened, &fit.narrow_triangles);
                let tongue_ids: Vec<u32> = tongue_weight.iter().map(|(v, _)| *v as u32).collect();
                let poke_with = |k: f32| -> f32 {
                    let mut pos = opened.clone();
                    for (v, tw) in &tongue_weight {
                        let frac = v3::smoothstep(bottom, top, height(opened[*v]));
                        pos[*v] = v3::sub(pos[*v], v3::scale(up, k * tw * frac));
                    }
                    poke_depth(&pos, &skin, tongue_ids.iter().copied(), forward, 0.3 * hw)
                };
                let base = poke_with(0.0);
                let mut k = extra;
                while k > 0.002 * hw && poke_with(k) > base + 0.001 * hw {
                    k *= 0.5;
                }
                if k > 0.002 * hw {
                    for (v, tw) in &tongue_weight {
                        let frac = v3::smoothstep(bottom, top, height(opened[*v]));
                        jaw[*v] = v3::sub(jaw[*v], v3::scale(up, k * tw * frac));
                    }
                    out.tongue_flatten = k / hw;
                }
            }
        }
    }
    let _ = NARROW_VERTICES;
    out
}
