// SPDX-License-Identifier: GPL-3.0-or-later
//! The ground's detail normal (ours, `RENDER-01-83`): the light map's **sun** term multiplied by
//! the ratio of the generated `...D` map's `n·L` to the pixel's own smooth normal's, bounded by a
//! cap. The bake keeps its macro shading, its horizon shadow and its sky plane; the map only leans
//! the sun inside it, and the ratio divides the same normal into itself, so:
//!
//! * a flat (neutral) map gives exactly 1 - today's shipped pixel byte for byte;
//! * the mean is 1 (the ratio is linear in the detail normal, so a symmetric map averages out):
//!   no darkening, no energy loss;
//! * the ratio is `n_detail · L / max(n_macro · L, FLOOR)` clamped to `1 ± cap`, where `L` is the
//!   bake's own sun direction (`frame.sun_dir`, `(cos e, sin e, 0)` in world axes - the same
//!   direction `lighting::facing` sweeps with). The floor is the cap's companion: a grazing sun
//!   makes the macro term small and the raw ratio reaches ±90 %, so the floor keeps the divisor
//!   from collapsing and the cap bounds the swing (`RENDER-01-83`, the report's §4.1).
//!
//! SF1's lit terrain pass has no normal term at all (`RENDER-01-74`: the `ps_1_4` bytecode
//! `0x00BED640` mixes the light maps, the shadow and the fog of war), and the ground picture names
//! no normal map (`VEC_Material::Parse_Diffuse` `0x005F71C0`), so this whole rule is **ours**: the
//! map comes from [`sf_convert::normal`] (`RENDER-01-R26-visnorm31-2`) and the switch is the
//! `NormalMaps` row (`[Graphic] NormalMaps`, the Mods tab's "Surface relief").
//!
//! This module is the rule in Rust so it is unit-tested; the terrain shader
//! (`shaders::terrain_source`, `fs_terrain`) mirrors it verbatim.

/// The floor of the macro normal's sun term (ours, `RENDER-01-83`): the divisor never drops below
/// this, so a grazing sun cannot drive the ratio past the cap for every texel.
pub const MACRO_FLOOR: f32 = 0.15;
/// The ratio the shader multiplies the sun term by: `1 + (detail_dot - macro_dot)/max(macro_dot,
/// MACRO_FLOOR)`, clamped to `1 ± cap`.
///
/// Written as the difference over the floored macro term rather than the brief's `f' / max(f,
/// 0.15)`: the two are the same expression wherever `f >= 0.15`, but below the floor the quotient
/// darkens a **flat** map (`f' = f` -> `f / 0.15 < 1`), and a flat map must be exactly 1 at any
/// sun (the brief's own property). This form is exactly 1 when `detail_dot == macro_dot`, and its
/// mean is the map's own: `E[f'] = E[z] * f` (a symmetric tilt keeps the first-order term), so the
/// only bias is the tilt's second order, `E[z] = 1 - RMS^2/2` (0.5 % at the pilot's RMS 0.10).
pub fn ratio(macro_dot: f32, detail_dot: f32, cap: f32) -> f32 {
    let cap = cap.max(0.0);
    let swing = (detail_dot - macro_dot) / macro_dot.max(MACRO_FLOOR);
    (1.0 + swing).clamp(1.0 - cap, 1.0 + cap)
}

/// The world normal a tangent-space sample `xy` (red, green in `-1..=1`) asks for on one
/// projection: `t` the projection's tangent (`+u`), `b` its bitangent (`+v`), `n_macro` the pixel's
/// own smooth normal; `z` is rebuilt from the two channels. A `(0, 0)` sample returns `n_macro`
/// (the neutral texel is exactly the shipped normal).
pub fn bend(n_macro: [f32; 3], t: [f32; 3], b: [f32; 3], xy: [f32; 2]) -> [f32; 3] {
    let [tx, ty] = xy;
    let z = (1.0 - (tx * tx + ty * ty)).max(0.0).sqrt();
    let mut out = [0.0f32; 3];
    for ((o, t), b) in out.iter_mut().zip(t).zip(b) {
        *o = t * tx + b * ty;
    }
    for (o, n) in out.iter_mut().zip(n_macro) {
        *o += n * z;
    }
    normalize(out)
}

/// `v` normalised; the zero vector stays zero (the shader's `normalize` on a normal that cannot
/// be zero, but a test may hand one).
pub fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = v.iter().map(|c| c * c).sum::<f32>().sqrt();
    if len <= 1e-12 {
        return [0.0; 3];
    }
    v.map(|c| c / len)
}

/// `mix(n_macro, mapped, strength)` normalised: the shader's blend of the map's normal into the
/// pixel's own, with the level's strength clamped to `0..=1` (a mix past 1 would extrapolate past
/// the map's own tilt).
pub fn mix_normal(n_macro: [f32; 3], mapped: [f32; 3], strength: f32) -> [f32; 3] {
    let s = strength.clamp(0.0, 1.0);
    let mut out = [0.0f32; 3];
    for ((o, a), b) in out.iter_mut().zip(n_macro).zip(mapped) {
        *o = a + (b - a) * s;
    }
    normalize(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// The dot product of two 3-vectors (the tests' own sun math; the shader has `dot` built in).
    fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    fn sun(elevation_degrees: f32) -> [f32; 3] {
        let e = elevation_degrees.to_radians();
        [e.cos(), e.sin(), 0.0]
    }

    /// A flat map is exactly today's pixel: `n_detail == n_macro`, so the ratio is 1 at any sun.
    #[test]
    fn a_flat_map_is_exactly_one() {
        for elevation in [5.0f32, 10.0, 25.0, 45.0, 70.0] {
            let l = sun(elevation);
            for n in [[0.0, 1.0, 0.0], [0.6, 0.8, 0.0], [0.0, 0.707, 0.707]] {
                let n = normalize(n);
                let f = dot(n, l);
                assert_eq!(ratio(f, f, 0.35), 1.0, "elevation {elevation}, n {n:?}");
            }
        }
    }

    /// No darkening: over a symmetric set of tilts the mean ratio is 1 to the tilt's second order.
    /// The first-order term vanishes (the ratio is linear in the detail normal, so a symmetric
    /// map's tilts cancel); what is left is `E[z] = 1 - RMS^2/2`, the report's "mean is 1" at
    /// 0.5 % for the pilot's RMS 0.10.
    #[test]
    fn the_mean_is_one() {
        let l = sun(45.0);
        let n = normalize([0.0, 1.0, 0.0]);
        let macro_dot = dot(n, l);
        let mean_for = |tilt: f32| {
            let mut sum = 0.0;
            let mut count = 0.0;
            for step in 0..72 {
                let a = step as f32 * 5.0f32.to_radians();
                for radius in [tilt * 0.5, tilt] {
                    let xy = [radius * a.cos(), radius * a.sin()];
                    let mapped = bend(n, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], xy);
                    sum += ratio(macro_dot, dot(mapped, l), 100.0);
                    count += 1.0;
                }
            }
            sum / count
        };
        // A tiny tilt is 1 to the linear order.
        assert!((mean_for(0.02) - 1.0).abs() < 1e-3, "{}", mean_for(0.02));
        // At RMS 0.10 the only loss is 0.5 % (RMS^2/2), never a one-sided darkening.
        let mean = mean_for(0.1);
        assert!((0.994..=1.0).contains(&mean), "mean ratio {mean}");
        // A tilted map does not lose more than its tilts' second order.
        assert!(mean_for(0.3) > 1.0 - 0.3 * 0.3 / 2.0 - 0.01);
    }

    /// The cap bounds both ways, and the floor keeps a grazing sun's divisor finite while a flat
    /// map stays exactly 1 even below it.
    #[test]
    fn the_cap_bounds_the_swing() {
        assert_eq!(ratio(0.1, 0.9, 0.35), 1.35);
        assert_eq!(ratio(0.9, 0.01, 0.35), 0.65);
        // A grazing sun: macro dot 0.02 is floored at 0.15, so a big detail term is capped.
        assert_eq!(ratio(0.02, 0.5, 0.2), 1.2);
        // Flat below the floor: exactly one, not f/0.15 (the brief's flat-map property).
        assert_eq!(ratio(0.02, 0.02, 0.2), 1.0);
        assert_eq!(ratio(0.0, 0.0, 0.35), 1.0);
        assert_eq!(ratio(1.0, 0.0, 0.0), 1.0, "a zero cap is exactly off");
    }

    /// The projections' frames: on the top projection `u` runs along world x and `v` along z; on
    /// the x face `u` along z and `v` along y; on the z face `u` along x and `v` along y. A map
    /// rising along `+u` tilts the normal against it, and the world normal follows the frame.
    #[test]
    fn the_projection_frames_lean_the_right_way() {
        let up = [0.0, 1.0, 0.0];
        // Top: red below 128 (the map's normal leans against +u, i.e. the height rises along
        // +u) leans the world normal towards -x.
        let top = bend(up, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [-0.5, 0.0]);
        assert!(top[0] < 0.0 && top[1] > 0.0 && top[2].abs() < 1e-6);
        // Green below 128 (a rise along +z) leans towards -z on the top projection.
        let top_v = bend(up, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -0.5]);
        assert!(top_v[2] < 0.0 && top_v[0].abs() < 1e-6);
        // The x face: u is world z, v world y. A wall whose normal is +x keeps x; -u leans z.
        let face = normalize([1.0, 0.0, 0.0]);
        let bent = bend(face, [0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-0.5, 0.0]);
        assert!(bent[2] < 0.0 && bent[0] > 0.0 && bent[1].abs() < 1e-6);
        // The z face: u is world x, v world y.
        let face_z = normalize([0.0, 0.0, 1.0]);
        let bent_z = bend(face_z, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -0.5]);
        assert!(bent_z[1] < 0.0 && bent_z[2] > 0.0 && bent_z[0].abs() < 1e-6);
    }

    /// The strength is the level's: 0 is off, and a mix above 1 does not extrapolate.
    #[test]
    fn the_strength_clamps_to_the_maps_own_tilt() {
        let n = [0.0, 1.0, 0.0];
        let mapped = bend(n, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.5, 0.0]);
        let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-6);
        assert_eq!(mix_normal(n, mapped, 0.0), n);
        assert!(close(mix_normal(n, mapped, 1.0), mapped));
        assert!(
            close(mix_normal(n, mapped, 1.5), mapped),
            "1.5 does not overshoot"
        );
        let half = mix_normal(n, mapped, 0.5);
        assert!(half[0] < mapped[0] && half[0] > 0.0);
    }
}
