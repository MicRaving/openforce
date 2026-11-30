// SPDX-License-Identifier: GPL-3.0-or-later
//! Carrying ICT's expression shapes onto a fitted face (`FACE-02-02` step 6, as settled in
//! `FACE-02-10`).
//!
//! The fit is a chain of smooth maps (similarity, identity, proportion field, rim field), so
//! its derivative at each vertex is a well-defined local linear map `J`. A template delta `d`
//! at a vertex becomes `J d` there: deformation transfer in closed form, with no solve. It
//! keeps what a per-triangle solve kept losing:
//!
//! - no free translation per connected piece (teeth, eyeballs, gums are separate pieces in ICT;
//!   each moves exactly as the template moves it, scaled and turned by the fit);
//! - the deltas are in the fit's units (ICT is centimetres; `J` carries the scale);
//! - a rigid motion stays rigid wherever `J` is constant, which it nearly is across a tooth row.
//!
//! On the skin, the deltas fade to zero over the last rings before the outer border, so the
//! stitch to the host never moves.

use std::collections::BTreeMap;

use sf_face::v3::{self, V3};

use crate::field::{mul_v, M3};
use crate::fit::Fit;
use crate::ict::{Template, NARROW_VERTICES};

/// Rings over which the skin's deltas fade in from the outer border: none. FACE-02-02 step 7
/// faded them over two rings so the seam never moves; measured, a fade folds the skin under the
/// jaw (`jawOpen` moves that border by centimetres: 55 crossings with three rings on the bald
/// hero) and, worse, holds the under-chin skin still while the mouth's interior behind it moves,
/// so the gums came out through the chin (0.2 head widths on the bearded NPC). The seam moves
/// instead, and the host around it follows the insert by its wrap bindings
/// ([`crate::insert::Wrap`]).
pub const FADE_RINGS: f32 = 0.0;

/// The per-vertex maps and fades of one fit, computed once for all shapes.
#[derive(Clone, Debug)]
pub struct Carrier {
    pub maps: Vec<M3>,
    pub fade: Vec<f32>,
}

impl Carrier {
    /// Build from a fit, with the skin fading in over [`FADE_RINGS`].
    pub fn new(fit: &Fit) -> Self {
        Self::with_fade(fit, FADE_RINGS)
    }

    /// Build from a fit, with the skin fading in over `rings` rings from the outer border.
    pub fn with_fade(fit: &Fit, rings: f32) -> Self {
        let n = fit.positions.len();
        let maps = (0..n).map(|v| fit.linear_map(v)).collect();
        let fade = (0..n)
            .map(|v| {
                if v >= NARROW_VERTICES {
                    return 1.0;
                }
                let r = fit.rings.get(v).copied().unwrap_or(u32::MAX);
                if r == u32::MAX || rings <= 0.0 {
                    1.0
                } else {
                    sf_face::v3::smoothstep(0.0, rings, r as f32)
                }
            })
            .collect();
        Self { maps, fade }
    }

    /// Carry one shape's template deltas.
    pub fn carry(&self, deltas: &[V3]) -> Vec<V3> {
        carry(&self.maps, &self.fade, deltas)
    }
}

/// `out[v] = fade[v] * maps[v] * deltas[v]`.
pub fn carry(maps: &[M3], fade: &[f32], deltas: &[V3]) -> Vec<V3> {
    deltas
        .iter()
        .enumerate()
        .map(|(v, d)| {
            let m = maps.get(v).copied().unwrap_or(crate::field::IDENTITY);
            let f = fade.get(v).copied().unwrap_or(1.0);
            v3::scale(mul_v(&m, *d), f)
        })
        .collect()
}

/// The exact transfer: `moved(v, d)` is where the fit puts vertex `v` when its template
/// position moves by `d`; the carried delta is that minus the fitted rest position. Vertices
/// `keep` refuses, and those the shape does not move, get no delta.
pub fn carry_through(
    moved: &(dyn Fn(usize, V3) -> V3 + Sync),
    rest: &[V3],
    deltas: &[V3],
    keep: &(dyn Fn(usize) -> bool + Sync),
) -> Vec<V3> {
    deltas
        .iter()
        .enumerate()
        .map(|(v, d)| {
            if v3::dot(*d, *d) < 1e-14 || !keep(v) {
                return [0.0; 3];
            }
            let r = rest.get(v).copied().unwrap_or([0.0; 3]);
            v3::sub(moved(v, *d), r)
        })
        .collect()
}

/// Every loaded shape of `template`, carried exactly through `fit` (FACE-02-10: the linear
/// [`Carrier`] is the first-order form; for the jaw's centimetres of motion through a bent
/// proportion field it let the lower teeth leave the chin). Vertices `keep` refuses are
/// skipped (the parts an insert does not draw). Three threads (ours).
pub fn transfer_all(
    template: &Template,
    fit: &Fit,
    keep: &(dyn Fn(usize) -> bool + Sync),
) -> BTreeMap<String, Vec<V3>> {
    let names: Vec<&String> = template.shapes.keys().collect();
    let moved = |v: usize, d: V3| fit.moved(v, d);
    let mut out = BTreeMap::new();
    std::thread::scope(|s| {
        let handles: Vec<_> = names
            .chunks(names.len().div_ceil(3).max(1))
            .map(|chunk| {
                let moved = &moved;
                s.spawn(move || {
                    chunk
                        .iter()
                        .map(|name| {
                            let d = template.shapes.get(*name).map_or(&[][..], Vec::as_slice);
                            (
                                (*name).clone(),
                                carry_through(moved, &fit.positions, d, keep),
                            )
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for h in handles {
            if let Ok(list) = h.join() {
                out.extend(list);
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;
    use crate::field::{mul_m, scale_m, Field, IDENTITY};

    /// Three separate "components" (a skin patch, a tooth, an eyeball) as point sets.
    fn components() -> Vec<Vec<V3>> {
        let mut out = Vec::new();
        for (cx, cy, cz) in [(0.0f32, 0.0, 0.0), (0.0, -2.0, -1.0), (3.0, 1.0, -0.5)] {
            let mut c = Vec::new();
            for i in 0..5 {
                for j in 0..5 {
                    c.push([
                        cx + i as f32 * 0.2,
                        cy + j as f32 * 0.2,
                        cz + (i * j) as f32 * 0.01,
                    ]);
                }
            }
            out.push(c);
        }
        out
    }

    fn maps_of(points: &[V3], scale: f32, rot: &M3, field: &Field) -> Vec<M3> {
        points
            .iter()
            .map(|p| mul_m(&field.jacobian(*p), &scale_m(rot, scale)))
            .collect()
    }

    #[test]
    fn the_identity_fit_carries_every_delta_unchanged() {
        for comp in components() {
            let maps = maps_of(&comp, 1.0, &IDENTITY, &Field::zero());
            let deltas: Vec<V3> = comp
                .iter()
                .map(|p| [p[1] * 0.1, -p[0] * 0.05, 0.02])
                .collect();
            let out = carry(&maps, &vec![1.0; comp.len()], &deltas);
            assert_eq!(out, deltas);
        }
    }

    #[test]
    fn a_translation_stays_that_translation_for_every_component() {
        // A similarity fit (scale 2.5, a quarter turn about z): every component's rigid
        // translation comes out as the same, scaled and turned translation - no per-component
        // drift, no free translation.
        let rot: M3 = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let shift = [0.3f32, -0.1, 0.2];
        let want = v3::scale(mul_v(&rot, shift), 2.5);
        for comp in components() {
            let maps = maps_of(&comp, 2.5, &rot, &Field::zero());
            let out = carry(&maps, &vec![1.0; comp.len()], &vec![shift; comp.len()]);
            for d in out {
                assert!(v3::len(v3::sub(d, want)) < 1e-5, "{d:?} vs {want:?}");
            }
        }
    }

    #[test]
    fn a_smooth_field_keeps_a_translation_nearly_rigid_and_bounded() {
        // A proportion field of up to a tenth of its width bends a translation by a few
        // percent at most: no shard, no part leaving its neighbours.
        let pts = [
            [0.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.5],
        ];
        let tgt = [
            [0.05f32, 0.0, 0.0],
            [0.0, -0.05, 0.0],
            [0.0, 0.0, 0.08],
            [-0.05, 0.05, 0.0],
        ];
        let field = Field::fit(&pts, &tgt, &[0.01; 4], 1.0).unwrap();
        let shift = [0.0f32, 0.0, -0.4];
        for comp in components() {
            let maps = maps_of(&comp, 1.0, &IDENTITY, &field);
            let out = carry(&maps, &vec![1.0; comp.len()], &vec![shift; comp.len()]);
            for d in &out {
                assert!(v3::len(v3::sub(*d, shift)) < 0.1 * v3::len(shift), "{d:?}");
                assert!(v3::len(*d) < 1.2 * v3::len(shift));
            }
        }
    }

    /// The exact transfer through a map `W`: each component of three (skin patch, tooth,
    /// eyeball) at rest `W(x)`, moved `W(x + d)`.
    fn exact(map: &(dyn Fn(V3) -> V3 + Sync), comp: &[V3], deltas: &[V3]) -> Vec<V3> {
        let rest: Vec<V3> = comp.iter().map(|p| map(*p)).collect();
        let moved = |v: usize, d: V3| map(v3::add(comp[v], d));
        carry_through(&moved, &rest, deltas, &|_| true)
    }

    #[test]
    fn the_exact_transfer_of_identity_is_identity_and_of_a_translation_that_translation() {
        let rot: M3 = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let similarity = move |p: V3| v3::add(v3::scale(mul_v(&rot, p), 2.5), [1.0, 2.0, 3.0]);
        let shift = [0.3f32, -0.1, 0.2];
        let want = v3::scale(mul_v(&rot, shift), 2.5);
        for comp in components() {
            let deltas: Vec<V3> = comp
                .iter()
                .map(|p| [p[1] * 0.1, -p[0] * 0.05, 0.02])
                .collect();
            let same = exact(&|p| p, &comp, &deltas);
            for (a, b) in same.iter().zip(&deltas) {
                assert!(v3::len(v3::sub(*a, *b)) < 1e-6);
            }
            for d in exact(&similarity, &comp, &vec![shift; comp.len()]) {
                assert!(v3::len(v3::sub(d, want)) < 1e-5, "{d:?} vs {want:?}");
            }
        }
    }

    #[test]
    fn the_exact_transfer_through_a_field_keeps_every_delta_bounded() {
        // A proportion field of up to a tenth of its width: every carried delta stays within a
        // few tenths of the template's (no shard), on every component.
        let pts = [
            [0.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.5],
        ];
        let tgt = [
            [0.05f32, 0.0, 0.0],
            [0.0, -0.05, 0.0],
            [0.0, 0.0, 0.08],
            [-0.05, 0.05, 0.0],
        ];
        let field = Field::fit(&pts, &tgt, &[0.01; 4], 1.0).unwrap();
        let map = |p: V3| v3::add(p, field.at(p));
        for comp in components() {
            let deltas: Vec<V3> = comp.iter().map(|p| [0.0, -0.3, 0.1 * p[0]]).collect();
            for (out, d) in exact(&map, &comp, &deltas).iter().zip(&deltas) {
                assert!(
                    v3::len(v3::sub(*out, *d)) < 0.15 * v3::len(*d),
                    "{out:?} {d:?}"
                );
            }
        }
    }

    #[test]
    fn the_fade_holds_the_border_still() {
        let maps = vec![IDENTITY; 3];
        let out = carry(&maps, &[0.0, 0.5, 1.0], &[[1.0, 0.0, 0.0]; 3]);
        assert_eq!(out[0], [0.0; 3]);
        assert_eq!(out[1], [0.5, 0.0, 0.0]);
        assert_eq!(out[2], [1.0, 0.0, 0.0]);
    }
}
