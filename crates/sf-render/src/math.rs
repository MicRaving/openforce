// SPDX-License-Identifier: GPL-3.0-or-later
//! The renderer's own linear algebra: `Vec3`, `Quat`, `Mat4`.
//!
//! Hand-rolled rather than delegated (`docs/ARCHITECTURE.md` section 7: prefer the standard library and
//! justify every crate). `sf-core` deliberately carries no math (`crates/sf-core/src/lib.rs`),
//! and the four operations a renderer needs — a transform, a look-at and a perspective — are a
//! few dozen lines that can be read and checked, so no matrix crate enters the graph.
//!
//! **Handedness.** The engine's data is **left-handed** (`docs/FORMATS.md` §8), so the view is
//! built left-handed here and the projection maps depth into `wgpu`'s `[0, 1]` clip range. No
//! winding is "fixed" in the data (98.45 % left-handed, 1.50 % inverted —
//! `evidence/wave-d-05a-report.md` §3.3). Culling follows the engine per material (RENDER-01-29
//! 4d, r68): a material whose flag bit 2 is set culls its back faces with the left-handed front
//! face (clockwise on screen, `gpu.rs`'s culling pipeline set, `Material::cull_back`); every other
//! material and the terrain draw both sides.

/// The exponent that takes a script or fog colour (display-referred) to the linear value the
/// sRGB target expects (ours, the engine's 2.2 light curve; RENDER-02).
pub const DISPLAY_GAMMA: f32 = 2.2;

/// The Rec. 709 luminance weights (red, green, blue): the one set every brightness measure in the
/// renderer uses (ours; a standard, not an engine value).
pub const LUMA_WEIGHTS: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// The luminance of a colour by [`LUMA_WEIGHTS`].
pub fn luminance(rgb: [f32; 3]) -> f32 {
    LUMA_WEIGHTS[0] * rgb[0] + LUMA_WEIGHTS[1] * rgb[1] + LUMA_WEIGHTS[2] * rgb[2]
}

/// Linear interpolation from `a` to `b` by `t`.
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The smooth ramp from 0 at `edge0` to 1 at `edge1`; it also takes `edge0 > edge1` (the reversed
/// form is a fade-in), like the shader language's.
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A 3-component vector of `f32`.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    pub const ONE: Vec3 = Vec3 {
        x: 1.0,
        y: 1.0,
        z: 1.0,
    };
    pub const Y: Vec3 = Vec3 {
        x: 0.0,
        y: 1.0,
        z: 0.0,
    };

    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn from_array(a: [f32; 3]) -> Self {
        Self {
            x: a[0],
            y: a[1],
            z: a[2],
        }
    }

    pub fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }

    pub fn scale(self, s: f32) -> Vec3 {
        Vec3::new(self.x * s, self.y * s, self.z * s)
    }

    pub fn dot(self, o: Vec3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    /// The right-handed cross product. The engine's left-handed *front face* is decided by the
    /// sign of `dot(normal, cross(e1, e2))` and is not changed here (`msb::MeshAudit`).
    pub fn cross(self, o: Vec3) -> Vec3 {
        Vec3::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    /// Unit length, or `Vec3::Y` when the vector is degenerate or non-finite. Never NaN.
    pub fn normalize_or(self, fallback: Vec3) -> Vec3 {
        let len = self.length();
        if len.is_finite() && len > 1e-12 {
            self.scale(1.0 / len)
        } else {
            fallback
        }
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    /// Component-wise minimum / maximum, used for bounds.
    pub fn min(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x.min(o.x), self.y.min(o.y), self.z.min(o.z))
    }

    pub fn max(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x.max(o.x), self.y.max(o.y), self.z.max(o.z))
    }
}

impl std::ops::Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl std::ops::Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

/// A unit quaternion.
///
/// **Component order is `(w, x, y, z)`** — the order the `.bob` file stores in. This is a
/// measurement, not the doc comment `crates/sf-assets/src/bob.rs` carries: the first rotation
/// key of every `.bob` track equals the same-stem `.bor` bone's `(Rre, Rim)` reference rotation
/// only when the four stored floats are read as `(real, ix, iy, iz)` (`crates/sf-render/src/anim.rs`
/// states the measurement and its denominator).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub w: f32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Quat {
    pub const IDENTITY: Quat = Quat {
        w: 1.0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    pub const fn new(w: f32, x: f32, y: f32, z: f32) -> Self {
        Self { w, x, y, z }
    }

    /// From the `.bob`'s stored `[f32; 4]`, which the corpus shows is `(real, ix, iy, iz)`.
    pub fn from_file_components(v: [f32; 4]) -> Self {
        Self {
            w: v[0],
            x: v[1],
            y: v[2],
            z: v[3],
        }
    }

    /// From a `.bor`'s separate `Rre` (real) and `Rim` (imaginary) records.
    pub fn from_bor(re: f32, im: [f32; 3]) -> Self {
        Self {
            w: re,
            x: im[0],
            y: im[1],
            z: im[2],
        }
    }

    pub fn to_array(self) -> [f32; 4] {
        [self.w, self.x, self.y, self.z]
    }

    /// Unit length, or the identity when degenerate or non-finite.
    pub fn normalize_or_identity(self) -> Self {
        let len = (self.w * self.w + self.x * self.x + self.y * self.y + self.z * self.z).sqrt();
        if len.is_finite() && len > 1e-12 {
            let inv = 1.0 / len;
            Quat::new(self.w * inv, self.x * inv, self.y * inv, self.z * inv)
        } else {
            Quat::IDENTITY
        }
    }

    pub fn is_finite(self) -> bool {
        self.w.is_finite() && self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    /// Normalised linear interpolation. The corpus quaternions are already unit length and the
    /// tracks are dense, so nlerp is enough and avoids the shortest-arc branch of a slerp; the
    /// sign is flipped to take the short arc.
    pub fn nlerp(a: Quat, b: Quat, t: f32) -> Quat {
        let dot = a.w * b.w + a.x * b.x + a.y * b.y + a.z * b.z;
        let (bw, bx, by, bz) = if dot < 0.0 {
            (-b.w, -b.x, -b.y, -b.z)
        } else {
            (b.w, b.x, b.y, b.z)
        };
        Quat::new(
            a.w + (bw - a.w) * t,
            a.x + (bx - a.x) * t,
            a.y + (by - a.y) * t,
            a.z + (bz - a.z) * t,
        )
        .normalize_or_identity()
    }

    /// The rotation matrix this quaternion represents, column-major.
    pub fn to_mat4(self) -> Mat4 {
        let q = self.normalize_or_identity();
        let (w, x, y, z) = (q.w, q.x, q.y, q.z);
        let (xx, yy, zz) = (x * x, y * y, z * z);
        let (xy, xz, yz) = (x * y, x * z, y * z);
        let (wx, wy, wz) = (w * x, w * y, w * z);
        Mat4([
            [1.0 - 2.0 * (yy + zz), 2.0 * (xy + wz), 2.0 * (xz - wy), 0.0],
            [2.0 * (xy - wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz + wx), 0.0],
            [2.0 * (xz + wy), 2.0 * (yz - wx), 1.0 - 2.0 * (xx + yy), 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }
}

/// A 4×4 matrix in **column-major** order (`m[column][row]`), the layout `wgpu` and the shader
/// expect, so the uniform buffer is the struct's bytes with no transpose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4(pub [[f32; 4]; 4]);

impl Default for Mat4 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Mat4 {
    pub const IDENTITY: Mat4 = Mat4([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]);

    pub fn to_arrays(self) -> [[f32; 4]; 4] {
        self.0
    }

    pub fn is_finite(self) -> bool {
        self.0.iter().flatten().all(|v| v.is_finite())
    }
}

impl std::ops::Mul for Mat4 {
    type Output = Mat4;

    /// The product `self · o`, spelled out so the column-major layout is unambiguous and no
    /// data-driven index can panic. `out[c][r] = Σₖ self[k][r] · o[c][k]`.
    fn mul(self, o: Mat4) -> Mat4 {
        let [[a00, a10, a20, a30], [a01, a11, a21, a31], [a02, a12, a22, a32], [a03, a13, a23, a33]] =
            self.0;
        let [[b00, b10, b20, b30], [b01, b11, b21, b31], [b02, b12, b22, b32], [b03, b13, b23, b33]] =
            o.0;
        Mat4([
            [
                a00 * b00 + a01 * b10 + a02 * b20 + a03 * b30,
                a10 * b00 + a11 * b10 + a12 * b20 + a13 * b30,
                a20 * b00 + a21 * b10 + a22 * b20 + a23 * b30,
                a30 * b00 + a31 * b10 + a32 * b20 + a33 * b30,
            ],
            [
                a00 * b01 + a01 * b11 + a02 * b21 + a03 * b31,
                a10 * b01 + a11 * b11 + a12 * b21 + a13 * b31,
                a20 * b01 + a21 * b11 + a22 * b21 + a23 * b31,
                a30 * b01 + a31 * b11 + a32 * b21 + a33 * b31,
            ],
            [
                a00 * b02 + a01 * b12 + a02 * b22 + a03 * b32,
                a10 * b02 + a11 * b12 + a12 * b22 + a13 * b32,
                a20 * b02 + a21 * b12 + a22 * b22 + a23 * b32,
                a30 * b02 + a31 * b12 + a32 * b22 + a33 * b32,
            ],
            [
                a00 * b03 + a01 * b13 + a02 * b23 + a03 * b33,
                a10 * b03 + a11 * b13 + a12 * b23 + a13 * b33,
                a20 * b03 + a21 * b13 + a22 * b23 + a23 * b33,
                a30 * b03 + a31 * b13 + a32 * b23 + a33 * b33,
            ],
        ])
    }
}

impl Mat4 {
    pub fn from_translation(t: Vec3) -> Mat4 {
        Mat4([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [t.x, t.y, t.z, 1.0],
        ])
    }

    pub fn from_scale(s: f32) -> Mat4 {
        Mat4([
            [s, 0.0, 0.0, 0.0],
            [0.0, s, 0.0, 0.0],
            [0.0, 0.0, s, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    /// Translation ∘ rotation (no scale).
    pub fn from_translation_rotation(t: Vec3, r: Quat) -> Mat4 {
        let rot = r.to_mat4();
        let mut m = rot.0;
        m[3] = [t.x, t.y, t.z, 1.0];
        Mat4(m)
    }

    pub fn transform_point(self, p: Vec3) -> Vec3 {
        let [x, y, z, _w] = self.transform_point4(p);
        Vec3::new(x, y, z)
    }

    /// Transform a point and keep the clip-space `w`, so a projection can be divided through.
    pub fn transform_point4(self, p: Vec3) -> [f32; 4] {
        let m = self.0;
        let x = m[0][0] * p.x + m[1][0] * p.y + m[2][0] * p.z + m[3][0];
        let y = m[0][1] * p.x + m[1][1] * p.y + m[2][1] * p.z + m[3][1];
        let z = m[0][2] * p.x + m[1][2] * p.y + m[2][2] * p.z + m[3][2];
        let w = m[0][3] * p.x + m[1][3] * p.y + m[2][3] * p.z + m[3][3];
        [x, y, z, w]
    }

    pub fn transform_vector(self, p: Vec3) -> Vec3 {
        let m = self.0;
        let x = m[0][0] * p.x + m[1][0] * p.y + m[2][0] * p.z;
        let y = m[0][1] * p.x + m[1][1] * p.y + m[2][1] * p.z;
        let z = m[0][2] * p.x + m[1][2] * p.y + m[2][2] * p.z;
        Vec3::new(x, y, z)
    }

    /// The inverse of a **rigid** transform (rotation + translation, no scale): `Rᵀ | −Rᵀt`.
    ///
    /// The skinning matrix of a bone is `pose · inverse(reference)`, and every bone transform
    /// here is rigid, so the general 4×4 inverse is never needed. `inverse(reference)` is only
    /// the identity when the reference rotation is the identity, so the transposed translation
    /// matters: a reference bone's world transform carries its accumulated rotation.
    pub fn inverse_rigid(self) -> Mat4 {
        // Column-major: `m[column][row]`, so the rotation's row `r` is `(m[0][r], m[1][r], m[2][r])`.
        let [[r00, r10, r20, _], [r01, r11, r21, _], [r02, r12, r22, _], [tx, ty, tz, _]] = self.0;
        Mat4([
            [r00, r01, r02, 0.0],
            [r10, r11, r12, 0.0],
            [r20, r21, r22, 0.0],
            [
                -(r00 * tx + r10 * ty + r20 * tz),
                -(r01 * tx + r11 * ty + r21 * tz),
                -(r02 * tx + r12 * ty + r22 * tz),
                1.0,
            ],
        ])
    }

    /// A **left-handed** look-at view matrix: `forward = normalize(target − eye)`, `x = up × forward`.
    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Mat4 {
        let forward = (target - eye).normalize_or(Vec3::new(0.0, 0.0, 1.0));
        let right = up.cross(forward).normalize_or(Vec3::new(1.0, 0.0, 0.0));
        let true_up = forward.cross(right);
        let eye_dot = |v: Vec3| -(v.dot(eye));
        Mat4([
            [right.x, true_up.x, forward.x, 0.0],
            [right.y, true_up.y, forward.y, 0.0],
            [right.z, true_up.z, forward.z, 0.0],
            [eye_dot(right), eye_dot(true_up), eye_dot(forward), 1.0],
        ])
    }

    /// The mirror across the horizontal plane `y = height` (a planar reflection's view transform;
    /// ours, RENDER-01-23).
    pub fn reflect_y(height: f32) -> Mat4 {
        Mat4([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, -1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 2.0 * height, 0.0, 1.0],
        ])
    }

    /// The mirror pass's oblique near plane (ours, RENDER-01-23/-26): the reflected world is
    /// drawn with `P·V·reflect_y`, and the rasterizer's own near plane must stand at the water
    /// plane, so nothing below it is ever drawn (a per-fragment discard of the same rule sits
    /// badly at grazing angles and the mirrored eye's own near plane cut the shore's reflections).
    ///
    /// `self` is the mirror chain `P·V·reflect_y(height)`; the basis and the two tangents are
    /// the **drawn** frustum's (the camera's, grown by the guard band — pass `tan * guard`).
    /// The picture's rows (x, y and the depth row's `w`) keep the chain's own mapping;
    /// the depth row becomes the water plane's signed distance, scaled so that nothing the
    /// drawn frustum holds above the water reaches the far clip (`z <= w`).
    ///
    /// The bound. A point above the water is drawn on the pixel of the camera ray its mirror
    /// image lies on: `R(p) = eye + t F`, with `F = forward + x right + y up` and so the view
    /// depth `w = t`. Its height over the plane is `-(eye.y - plane) - t F.y`, so `z / w` of
    /// `s (p.y - plane)` stays under `1` for every `t` exactly when `s (-F.y) <= 1`: only the
    /// rays that look **down** matter, and the steepest of them is a corner of the frustum
    /// (`F.y` is linear in `x` and `y`). The earlier fit (water2, round 48) sampled the
    /// upward rays instead: with the top edge just over the horizon the scale came out far too
    /// large and only a thin strip above the water was reflected.
    #[allow(clippy::too_many_arguments)]
    pub fn oblique_near_row(
        self,
        eye: Vec3,
        forward: Vec3,
        right: Vec3,
        up: Vec3,
        tan_half_h: f32,
        tan_half_v: f32,
        plane_height: f32,
    ) -> Mat4 {
        let steepest_down = -forward.y + (right.y * tan_half_h).abs() + (up.y * tan_half_v).abs();
        if !steepest_down.is_finite() || !eye.y.is_finite() || steepest_down <= 1e-6 {
            // No ray of this drawn frustum looks down at the water: keep the chain as it is,
            // the fragment rule alone excludes what lies below.
            return self;
        }
        // The small margin keeps the corner pixel's own depth inside the clip.
        let scale = 0.999 / steepest_down;
        let mut m = self;
        m.0[0][2] = 0.0;
        m.0[1][2] = scale;
        m.0[2][2] = 0.0;
        m.0[3][2] = -scale * plane_height;
        m
    }

    /// A **left-handed** perspective projection mapping depth into `wgpu`'s `[0, 1]` clip range.
    pub fn perspective_lh(fov_y_radians: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
        let f = 1.0 / (fov_y_radians * 0.5).tan();
        let aspect = if aspect.is_finite() && aspect > 1e-6 {
            aspect
        } else {
            1.0
        };
        let (near, far) = if far > near && near > 0.0 {
            (near, far)
        } else {
            (0.1, 1000.0)
        };
        let range = far - near;
        Mat4([
            [f / aspect, 0.0, 0.0, 0.0],
            [0.0, f, 0.0, 0.0],
            [0.0, 0.0, far / range, 1.0],
            [0.0, 0.0, -near * far / range, 0.0],
        ])
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    // The mirror pass rests on the camera's own view build; the test mirrors it piece for piece.
    use crate::Camera;

    #[test]
    fn identity_transforms_a_point_unchanged() {
        let p = Vec3::new(1.0, -2.0, 3.0);
        assert_eq!(Mat4::IDENTITY.transform_point(p), p);
    }

    #[test]
    fn translation_and_rotation_compose() {
        let m = Mat4::from_translation_rotation(Vec3::new(2.0, 0.0, 0.0), Quat::IDENTITY);
        assert_eq!(m.transform_point(Vec3::ZERO), Vec3::new(2.0, 0.0, 0.0));
        // A 180° rotation about Y (w=0, y=1) maps +Z to -Z.
        let half_turn = Quat::new(0.0, 0.0, 1.0, 0.0);
        let r = half_turn.to_mat4();
        let v = r.transform_vector(Vec3::new(0.0, 0.0, 1.0));
        assert!((v.z + 1.0).abs() < 1e-5, "{v:?}");
    }

    #[test]
    fn nlerp_short_arc_stays_unit() {
        let a = Quat::IDENTITY;
        let b = Quat::new(0.0, 0.0, 1.0, 0.0);
        for i in 0..=4 {
            let t = i as f32 / 4.0;
            let q = Quat::nlerp(a, b, t);
            let len = (q.w * q.w + q.x * q.x + q.y * q.y + q.z * q.z).sqrt();
            assert!((len - 1.0).abs() < 1e-4, "{q:?} len {len}");
        }
    }

    #[test]
    fn look_at_puts_the_target_on_the_forward_axis() {
        let view = Mat4::look_at(Vec3::new(0.0, 0.0, -5.0), Vec3::ZERO, Vec3::Y);
        let t = view.transform_point(Vec3::ZERO);
        // Left-handed: the target sits at +z in view space.
        assert!(
            (t.x).abs() < 1e-5 && (t.y).abs() < 1e-5 && (t.z - 5.0).abs() < 1e-4,
            "{t:?}"
        );
    }

    #[test]
    fn a_planar_reflection_fixes_the_plane_and_mirrors_the_scene() {
        let height = 0.55;
        let r = Mat4::reflect_y(height);
        for p in [
            Vec3::new(2.0, height, 7.0),
            Vec3::new(-3.0, height, -1.0),
            Vec3::new(0.0, height, 0.0),
        ] {
            assert!((r.transform_point(p) - p).length() < 1e-6, "{p:?}");
        }
        let above = Vec3::new(1.0, height + 3.0, -2.0);
        let below = r.transform_point(above);
        assert!((below - Vec3::new(1.0, height - 3.0, -2.0)).length() < 1e-6);
        // A point on the plane projects to the same pixel under the mirror camera
        // (`V R`): the mirror image is sampled at the water's own screen position.
        let camera = crate::camera::Camera::look_at(
            Vec3::new(0.0, 6.0, -9.0),
            Vec3::new(0.0, 0.0, 4.0),
            Vec3::Y,
        );
        let aspect = 16.0 / 9.0;
        let main = camera.view_projection(aspect);
        let mirror = camera.projection(aspect) * camera.view() * r;
        for p in [
            Vec3::new(0.0, height, 3.0),
            Vec3::new(-2.0, height, -1.0),
            Vec3::new(4.0, height, 8.0),
        ] {
            let a = main.transform_point4(p);
            let b = mirror.transform_point4(p);
            let (a, b) = ([a[0] / a[3], a[1] / a[3]], [b[0] / b[3], b[1] / b[3]]);
            assert!(
                (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4,
                "{p:?}: {a:?} vs {b:?}"
            );
        }
    }

    /// The mirrored picture is never cut above the water (the owner's 2026-11-30 report: the
    /// reeds reflected only in a band). At every pitch, every point above the plane that the
    /// mirror's drawn frustum holds must pass the depth row's far clip (`z <= w`). The old fit
    /// sampled the frustum's **upward** rays; the far clip is decided by the **downward** ones,
    /// so with the top edge just over the horizon (about 22..25 degrees of RPG pitch) only a
    /// strip above the water survived. The earlier test above held three low points at one
    /// pitch, far from the camera, and never met the bound.
    #[test]
    fn the_oblique_near_row_never_cuts_the_reflection_above_the_water() {
        let plane = 0.58_f32;
        let aspect = 16.0 / 9.0;
        let guard = crate::fluid::gpu::MIRROR_GUARD;
        let mut checked = 0;
        for pitch_deg in [
            2.0_f32, 8.0, 15.0, 20.0, 22.5, 23.5, 24.5, 25.2, 26.0, 30.0, 40.0, 45.0, 60.0, 80.0,
        ] {
            let pitch = pitch_deg.to_radians();
            let eye = Vec3::new(20.0, plane + 6.0, -20.0);
            let aim = eye + Vec3::new(0.0, -pitch.sin(), pitch.cos()).scale(20.0);
            let camera = Camera::look_at(eye, aim, Vec3::Y).with_clip(0.2, 2_000.0);
            let forward = (camera.target - camera.eye).normalize_or(Vec3::Y);
            let right = Vec3::Y
                .cross(forward)
                .normalize_or(Vec3::new(1.0, 0.0, 0.0));
            let up = forward.cross(right);
            let tan_v = (camera.fov_y_radians() * 0.5).tan();
            let tan_h = tan_v * aspect;
            let chain = camera.projection(aspect) * camera.view() * Mat4::reflect_y(plane);
            let clipped = chain.oblique_near_row(
                camera.eye,
                forward,
                right,
                up,
                tan_h * guard,
                tan_v * guard,
                plane,
            );
            // The points are found through the camera's own rays: a point whose mirror image
            // lies on the ray `eye + t F` is the one the mirror pass draws on that pixel.
            for iy in 0..=8 {
                for ix in 0..=4 {
                    for t in [1.0_f32, 5.0, 15.0, 40.0, 150.0, 900.0] {
                        let px = (ix as f32 / 2.0 - 1.0) * 0.999;
                        let py = (iy as f32 / 4.0 - 1.0) * 0.999;
                        let f = forward
                            + right.scale(px * tan_h * guard)
                            + up.scale(py * tan_v * guard);
                        let seen = camera.eye + f.scale(t);
                        let point = Mat4::reflect_y(plane).transform_point(seen);
                        if point.y <= plane + 1e-3 {
                            continue;
                        }
                        checked += 1;
                        let clip = clipped.transform_point4(point);
                        assert!(
                            clip[3] > 0.0 && clip[2] >= -1e-4 && clip[2] <= clip[3] * (1.0 + 1e-4),
                            "pitch {pitch_deg}: the reflection of {point:?} ({:.1} over the water, \
                             depth {:.1}) is cut: z {} w {}",
                            point.y - plane,
                            clip[3],
                            clip[2],
                            clip[3]
                        );
                    }
                }
            }
        }
        assert!(checked > 1_000, "the sweep must meet points: {checked}");
    }

    #[test]
    fn perspective_maps_near_to_zero_and_far_to_one() {
        let proj = Mat4::perspective_lh(1.0, 1.0, 1.0, 101.0);
        let [_, _, nz, nw] = proj.transform_point4(Vec3::new(0.0, 0.0, 1.0));
        let [_, _, fz, fw] = proj.transform_point4(Vec3::new(0.0, 0.0, 101.0));
        assert!((nz / nw).abs() < 1e-4, "{nz}/{nw}");
        assert!(((fz / fw) - 1.0).abs() < 1e-4, "{fz}/{fw}");
    }

    #[test]
    fn a_rigid_inverse_undoes_a_rotation_and_a_translation() {
        // A non-trivial rigid transform: a quarter turn about z, then a translation. The inverse
        // must send every point back, which only holds when the transposed translation is used —
        // the identity-rotation case cannot tell the two apart, so this is the discriminating
        // check.
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let m = Mat4::from_translation_rotation(
            Vec3::new(3.0, -2.0, 1.0),
            Quat::new(half, 0.0, 0.0, half),
        );
        let inv = m.inverse_rigid();
        for p in [
            Vec3::new(1.0, 2.0, 3.0),
            Vec3::new(-4.0, 0.5, 0.25),
            Vec3::ZERO,
        ] {
            let back = inv.transform_point(m.transform_point(p));
            assert!(
                (back - p).length() < 1e-5,
                "inverse_rigid did not undo the transform: {p:?} -> {back:?}"
            );
        }
        // The product is the identity.
        let product = m * inv;
        let p = Vec3::new(7.0, -1.0, 2.0);
        assert!((product.transform_point(p) - p).length() < 1e-5);
    }

    #[test]
    fn a_degenerate_normalize_is_the_fallback_never_nan() {
        let n = Vec3::ZERO.normalize_or(Vec3::Y);
        assert_eq!(n, Vec3::Y);
        let n = Vec3::new(f32::NAN, 0.0, 0.0).normalize_or(Vec3::Y);
        assert_eq!(n, Vec3::Y);
    }

    /// The mirror pass's clipped depth row (see [`Mat4::oblique_near_row`]): above the water
    /// plane the picture must keep the chain's own x, y and depth anchors, below it the depth
    /// row goes under zero so nothing there is ever drawn, and the far plane of the drawn
    /// frustum's steepest direction survives.
    #[test]
    fn the_oblique_near_row_clips_at_the_plane_and_keeps_the_picture() {
        // A shallow camera like the game's own: at the water plane's south side, 12 above it,
        // pitched a bit down towards the north shore.
        let plane = 0.58_f32;
        let camera = Camera::look_at(
            Vec3::new(20.0, 12.0 + plane, -20.0),
            Vec3::new(20.0, plane, 40.0),
            Vec3::Y,
        )
        .with_clip(0.2, 2_000.0);
        let aspect = 16.0 / 9.0;
        let chain = camera.projection(aspect) * camera.view() * Mat4::reflect_y(plane);
        let (right, up, forward) = {
            let forward = (camera.target - camera.eye).normalize_or(Vec3::Y);
            let right = Vec3::Y
                .cross(forward)
                .normalize_or(Vec3::new(1.0, 0.0, 0.0));
            (right, forward.cross(right), forward)
        };
        let tan_v = (camera.fov_y_radians() * 0.5).tan();
        let clipped =
            chain.oblique_near_row(camera.eye, forward, right, up, tan_v * aspect, tan_v, plane);
        // The x, y and w rows are untouched: a point above the plane keeps every anchor the
        // chain gave it, pixel for pixel, and stays drawn (inside the frame's sweep).
        for point in [
            Vec3::new(30.0, plane + 1.0, 20.0),
            Vec3::new(12.0, plane + 2.0, 40.0),
            Vec3::new(8.0, plane + 6.0, 55.0),
        ] {
            let base = chain.transform_point4(point);
            let got = clipped.transform_point4(point);
            for (o, g) in [base[0], base[1], base[3]]
                .iter()
                .zip([got[0], got[1], got[3]].iter())
            {
                let d = (o - g).abs() / o.abs().max(1.0);
                assert!(d < 1e-4, "the x/y/w row moved: {o} vs {g}");
            }
            // Depth grows with the view depth, and its clip holds: above the plane inside.
            assert!(
                got[2] > 0.0 && got[2] <= got[3],
                "depth anchors at {point:?}"
            );
        }
        // Below the plane the new depth row is negative: the rasterizer clips there.
        let under = Vec3::new(20.0, plane - 1.0, 30.0);
        let clip = clipped.transform_point4(under);
        assert!(clip[2] < 0.0, "below the plane must clip: {:?}", clip);
        // On the plane it clips exactly (the boundary itself).
        let on = Vec3::new(20.0, plane, 30.0);
        let chip = clipped.transform_point4(on);
        assert!(
            chip[2].abs() < 1e-3,
            "on the plane must sit at the clip: {:?}",
            chip
        );
        // The far plane of the drawn frustum's steepest direction survives: a point straight
        // ahead of the camera's own pitch, at the far plane's depth, stays drawn.
        let far_point = camera.eye
            + (camera.target - camera.eye)
                .normalize_or(Vec3::Y)
                .scale(1990.0);
        let afar = clipped.transform_point4(far_point);
        assert!(
            afar[3] > 0.0 && afar[2] <= afar[3],
            "the far end must hold: {:?}",
            afar
        );
    }
}
