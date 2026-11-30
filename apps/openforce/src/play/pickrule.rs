// SPDX-License-Identifier: GPL-3.0-or-later
//! The one pick rule: which entity is under a window pixel, for the hover mark, the click and
//! the box.
//!
//! The original picks with a **ray**: the grid walk along the pixel's ray asks every entity on the
//! way for a hit distance against its drawn mesh and keeps the ones nearer than the terrain
//! (`0x00894FF0`, CAM-01-12); a figure's test widens the ray by `distance x 0.01` clamped to
//! 0.05..0.5 world units (`CDrwFigureObject` vt+0x20, `0x008AC410`). The first candidate nearest
//! the eye that the active tool accepts wins (`0x00A3E630`). We keep that: every hit volume is a
//! **ray test against the entity's own drawn body** (a figure's silhouette bands, a building's
//! footprint cells at its mesh height, a chest's mesh bounds), widened by the same
//! distance-scaled tolerance, and [`nearest`] takes the hit nearest the eye. There is no
//! own-before-foreign order: a body's side never moves it in the order, as in the original.

use sf_render::math::Vec3;
use sf_render::scene::{band_fraction, Solid, BODY_BANDS};

/// The ray's tolerance at a distance: `distance x 0.01`, clamped to 0.05..0.5 world units (the
/// figure ray test's own widening, `0x008AC410`).
pub fn fat_at(distance: f32) -> f32 {
    (distance * 0.01).clamp(0.05, RAY_TOLERANCE_MAX)
}

/// The widest a hit volume is widened for the ray, world units ([`fat_at`]'s upper clamp): a
/// broad test that skips bodies can widen its reach by no less.
pub const RAY_TOLERANCE_MAX: f32 = 0.5;

/// What the pick can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picked {
    /// A figure slot (a live one, or a corpse that still holds loot).
    Figure(u16),
    /// A building's record id.
    Building(u16),
    /// A chest's index in the map's chest list.
    Chest(usize),
}

/// One entity the ray meets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub what: Picked,
    /// The ray distance of the hit, world units.
    pub distance: f32,
}

/// The winner among the hits: the nearest to the eye, the lower id on a tie (a stable order for
/// the replay). This is the original's choose, `0x00A3E630`: the first candidate in distance
/// order that the active tool accepts; every pick of ours (the hover ring, a left click, an
/// order, a cast, the scenario harness's aim) accepts the same bodies, so the nearest hit is
/// the target.
pub fn nearest(hits: &[Hit]) -> Option<Hit> {
    hits.iter().copied().min_by(|a, b| {
        a.distance
            .total_cmp(&b.distance)
            .then(order_key(a.what).cmp(&order_key(b.what)))
    })
}

fn order_key(what: Picked) -> (u8, usize) {
    match what {
        Picked::Figure(s) => (0, usize::from(s)),
        Picked::Building(b) => (1, usize::from(b)),
        Picked::Chest(i) => (2, i),
    }
}

/// Where a ray enters a vertical cylinder slice, game space (z up): the nearest `t > 0` with the
/// point on the side, or on the top or bottom disc. `centre` is the axis's x/y, `z0..z1` the
/// slice.
pub fn ray_cylinder(
    origin: Vec3,
    dir: Vec3,
    centre: (f32, f32),
    radius: f32,
    z0: f32,
    z1: f32,
) -> Option<f32> {
    let (ox, oy) = (origin.x - centre.0, origin.y - centre.1);
    let a = dir.x * dir.x + dir.y * dir.y;
    let mut best: Option<f32> = None;
    let mut keep = |t: f32| {
        if t > 0.0 && best.is_none_or(|b| t < b) {
            best = Some(t);
        }
    };
    if a > 1e-9 {
        let b = dir.x * ox + dir.y * oy;
        let c = ox * ox + oy * oy - radius * radius;
        let disc = b * b - a * c;
        if disc >= 0.0 {
            let root = disc.sqrt();
            for t in [(-b - root) / a, (-b + root) / a] {
                let z = origin.z + dir.z * t;
                if z >= z0 && z <= z1 {
                    keep(t);
                }
            }
        }
    }
    if dir.z.abs() > 1e-9 {
        for plane in [z0, z1] {
            let t = (plane - origin.z) / dir.z;
            let (x, y) = (ox + dir.x * t, oy + dir.y * t);
            if x * x + y * y <= radius * radius {
                keep(t);
            }
        }
    }
    best
}

/// Where a ray enters an axis-aligned box (game space), or `None`; a ray that starts inside
/// meets it at 0.
pub fn ray_box(origin: Vec3, dir: Vec3, min: [f32; 3], max: [f32; 3]) -> Option<f32> {
    let [min_x, min_y, min_z] = min;
    let [max_x, max_y, max_z] = max;
    let (mut near, mut far) = (f32::NEG_INFINITY, f32::INFINITY);
    for (o, d, lo, hi) in [
        (origin.x, dir.x, min_x, max_x),
        (origin.y, dir.y, min_y, max_y),
        (origin.z, dir.z, min_z, max_z),
    ] {
        if d.abs() < 1e-9 {
            if o < lo || o > hi {
                return None;
            }
            continue;
        }
        let (t0, t1) = ((lo - o) / d, (hi - o) / d);
        near = near.max(t0.min(t1));
        far = far.min(t0.max(t1));
    }
    (near <= far && far > 0.0).then_some(near.max(0.0))
}
/// Where a ray meets a triangle (Moeller-Trumbore, both faces), the distance along the unit
/// `dir`, or `None`. Any one space will do as long as the three agree.
pub fn ray_triangle(origin: Vec3, dir: Vec3, tri: [Vec3; 3]) -> Option<f32> {
    let e1 = tri[1] - tri[0];
    let e2 = tri[2] - tri[0];
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let inv = 1.0 / det;
    let s = origin - tri[0];
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = dir.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t > 1e-4).then_some(t)
}

/// The nearest hit of a ray on a set of triangles (an entity's drawn mesh, exactly: no
/// tolerance), `None` when it misses all of them.
pub fn ray_triangles(
    origin: Vec3,
    dir: Vec3,
    triangles: impl Iterator<Item = [Vec3; 3]>,
) -> Option<f32> {
    triangles
        .filter_map(|tri| ray_triangle(origin, dir, tri))
        .min_by(f32::total_cmp)
}

/// The half width and height, world units, of the box the original projects for a figure when
/// it takes the dragged rectangle (`0x00894820`: x and y -0.5..0.5, z 0..2 about the drawn
/// position; a building's is 1.5 and 3.0, any other thing's 1.0 and 2.0).
pub const FIGURE_BOX_HALF: f32 = 0.5;
/// See [`FIGURE_BOX_HALF`].
pub const FIGURE_BOX_HEIGHT: f32 = 2.0;

/// The nearest hit of a ray on triangles grown by `grow`: each corner is pushed straight away
/// from its triangle's centroid by that length before the test, the original's tolerance for a
/// figure's mesh (`0x008B3EE0`). `grow` of zero is the exact test.
pub fn ray_grown_triangles(
    origin: Vec3,
    dir: Vec3,
    triangles: impl Iterator<Item = [Vec3; 3]>,
    grow: f32,
) -> Option<f32> {
    ray_triangles(
        origin,
        dir,
        triangles.map(|tri| {
            let centre = (tri[0] + tri[1] + tri[2]).scale(1.0 / 3.0);
            tri.map(|corner| {
                let out = corner - centre;
                let length = out.length();
                if length > 0.0 {
                    centre + out.scale((length + grow) / length)
                } else {
                    corner
                }
            })
        }),
    )
}

/// The ray against a figure's drawn body: its silhouette bands stacked from the feet
/// (`feet` is the body's base centre x/y and the ground height), each widened by the ray's
/// tolerance at the body's distance.
pub fn ray_body(origin: Vec3, dir: Vec3, feet: Vec3, solid: &Solid) -> Option<f32> {
    let fat = fat_at((feet - origin).length());
    let mut best: Option<f32> = None;
    for band in 0..BODY_BANDS {
        let z0 = feet.z + solid.height * band_fraction(band) - fat;
        let z1 = feet.z + solid.height * band_fraction(band + 1) + fat;
        let radius = solid.profile.get(band).copied().unwrap_or(0.0) + fat;
        if let Some(t) = ray_cylinder(origin, dir, (feet.x, feet.y), radius, z0, z1) {
            if best.is_none_or(|b| t < b) {
                best = Some(t);
            }
        }
    }
    best
}

/// The ray against a flat disc of a lying body (a corpse): `radius` wide, `thickness` tall.
pub fn ray_lying(origin: Vec3, dir: Vec3, feet: Vec3, radius: f32, thickness: f32) -> Option<f32> {
    let fat = fat_at((feet - origin).length());
    ray_cylinder(
        origin,
        dir,
        (feet.x, feet.y),
        radius + fat,
        feet.z - fat,
        feet.z + thickness + fat,
    )
}

/// The ray against an axis-aligned box widened by the ray's tolerance at the box's centre.
pub fn ray_fat_box(origin: Vec3, dir: Vec3, min: [f32; 3], max: [f32; 3]) -> Option<f32> {
    let centre = Vec3::new(
        (min[0] + max[0]) * 0.5,
        (min[1] + max[1]) * 0.5,
        (min[2] + max[2]) * 0.5,
    );
    let fat = fat_at((centre - origin).length());
    ray_box(
        origin,
        dir,
        [min[0] - fat, min[1] - fat, min[2] - fat],
        [max[0] + fat, max[1] + fat, max[2] + fat],
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn hit(what: Picked, distance: f32) -> Hit {
        Hit { what, distance }
    }

    #[test]
    fn the_tolerance_follows_the_original_clamp() {
        assert_eq!(fat_at(1.0), 0.05);
        assert!((fat_at(30.0) - 0.3).abs() < 1e-6);
        assert_eq!(fat_at(500.0), 0.5);
    }

    #[test]
    fn the_nearest_hit_wins_whatever_the_kind() {
        let hits = [
            hit(Picked::Chest(0), 5.0),
            hit(Picked::Building(7), 9.0),
            hit(Picked::Figure(3), 30.0),
            hit(Picked::Figure(4), 2.0),
        ];
        assert_eq!(nearest(&hits).map(|h| h.what), Some(Picked::Figure(4)));
        assert_eq!(
            nearest(&hits[1..3]).map(|h| h.what),
            Some(Picked::Building(7)),
            "a building is the pick when it is what the ray meets first"
        );
        assert_eq!(nearest(&hits[..1]).map(|h| h.what), Some(Picked::Chest(0)));
        assert_eq!(nearest(&[]), None);
    }

    #[test]
    fn a_distance_tie_goes_to_the_lower_id() {
        let hits = [
            hit(Picked::Figure(9), 4.0),
            hit(Picked::Figure(2), 4.0),
            hit(Picked::Figure(5), 6.0),
        ];
        assert_eq!(nearest(&hits).map(|h| h.what), Some(Picked::Figure(2)));
    }

    #[test]
    fn a_ray_meets_a_cylinder_side_and_misses_beside_it() {
        let origin = Vec3::new(0.0, -10.0, 1.0);
        let dir = Vec3::new(0.0, 1.0, 0.0);
        let t = ray_cylinder(origin, dir, (0.0, 0.0), 0.5, 0.0, 2.0).unwrap();
        assert!((t - 9.5).abs() < 1e-4);
        assert!(ray_cylinder(origin, dir, (1.0, 0.0), 0.5, 0.0, 2.0).is_none());
        // Over the top of the slice.
        assert!(ray_cylinder(origin, dir, (0.0, 0.0), 0.5, 2.0, 3.0).is_none());
    }

    #[test]
    fn a_ray_from_above_meets_the_top_disc() {
        let origin = Vec3::new(0.1, 0.0, 10.0);
        let dir = Vec3::new(0.0, 0.0, -1.0);
        let t = ray_cylinder(origin, dir, (0.0, 0.0), 0.5, 0.0, 2.0).unwrap();
        assert!((t - 8.0).abs() < 1e-4);
    }

    #[test]
    fn a_ray_meets_a_box_and_misses_beside_it() {
        let origin = Vec3::new(-5.0, 0.5, 0.5);
        let dir = Vec3::new(1.0, 0.0, 0.0);
        let t = ray_box(origin, dir, [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]).unwrap();
        assert!((t - 5.0).abs() < 1e-5);
        assert!(ray_box(origin, dir, [0.0, 2.0, 0.0], [1.0, 3.0, 1.0]).is_none());
        // Behind the origin.
        assert!(ray_box(origin, dir, [-9.0, 0.0, 0.0], [-8.0, 1.0, 1.0]).is_none());
    }

    #[test]
    fn a_body_is_hit_where_it_is_wide_and_missed_where_it_is_not() {
        // A body that is wide at the feet and thin above (a cloak and a spear).
        let mut profile = [0.1f32; BODY_BANDS];
        profile[0] = 0.8;
        let solid = Solid {
            cx: 0.0,
            cy: 0.0,
            base: 0.0,
            height: 2.0,
            profile,
        };
        let feet = Vec3::new(0.0, 0.0, 0.0);
        let low = Vec3::new(0.0, -10.0, 0.05);
        let dir = Vec3::new(0.0, 1.0, 0.0);
        // Aimed 0.6 off the axis at the feet: inside the wide band.
        let wide = ray_body(Vec3::new(0.6, low.y, low.z), dir, feet, &solid);
        assert!(wide.is_some());
        // The same offset at head height: outside the thin band.
        let high = ray_body(Vec3::new(0.6, low.y, 1.8), dir, feet, &solid);
        assert!(high.is_none());
        // Straight at the head: a hit.
        assert!(ray_body(Vec3::new(0.0, low.y, 1.8), dir, feet, &solid).is_some());
    }

    #[test]
    fn a_grown_triangle_reaches_as_far_as_its_corners_were_pushed() {
        let tri = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(0.0, 2.0, 0.0),
        ];
        let dir = Vec3::new(0.0, 0.0, -1.0);
        // Just past the corner at the origin, on the line from the centroid through it.
        let past = Vec3::new(-0.1, -0.1, 4.0);
        assert!(ray_grown_triangles(past, dir, std::iter::once(tri), 0.0).is_none());
        assert!(ray_grown_triangles(past, dir, std::iter::once(tri), 0.3).is_some());
        // The push is a length, not a scale: far past it stays a miss.
        let far = Vec3::new(-0.5, -0.5, 4.0);
        assert!(ray_grown_triangles(far, dir, std::iter::once(tri), 0.3).is_none());
    }

    #[test]
    fn a_ray_meets_a_triangle_and_misses_beside_it() {
        let tri = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(0.0, 2.0, 0.0),
        ];
        let dir = Vec3::new(0.0, 0.0, -1.0);
        let t = ray_triangle(Vec3::new(0.5, 0.5, 4.0), dir, tri).unwrap();
        assert!((t - 4.0).abs() < 1e-5);
        assert!(ray_triangle(Vec3::new(1.8, 1.8, 4.0), dir, tri).is_none());
        assert!(ray_triangle(Vec3::new(0.5, 0.5, -4.0), dir, tri).is_none());
    }
}
