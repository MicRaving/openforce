// SPDX-License-Identifier: GPL-3.0-or-later
//! The handful of matrix and quaternion operations skeletal animation needs.
//!
//! Row-major 4×4 matrices in an `[[f32; 4]; 4]`, a quaternion as `[x, y, z, w]`, and no
//! dependencies: the renderer takes the result as plain arrays.

/// A row-major 4×4 matrix.
pub type Mat4 = [[f32; 4]; 4];

/// The identity matrix.
#[must_use]
pub const fn identity() -> Mat4 {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// `a * b`, both row-major; the result applies `b` first, then `a`.
#[must_use]
pub fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [[0.0f32; 4]; 4];
    for (row_index, row) in out.iter_mut().enumerate() {
        for (column, cell) in row.iter_mut().enumerate() {
            let mut sum = 0.0f32;
            for k in 0..4 {
                let left = a
                    .get(row_index)
                    .and_then(|row| row.get(k))
                    .copied()
                    .unwrap_or(0.0);
                let right = b
                    .get(k)
                    .and_then(|row| row.get(column))
                    .copied()
                    .unwrap_or(0.0);
                sum += left * right;
            }
            *cell = sum;
        }
    }
    out
}

/// A matrix from three rotation rows and a translation.
#[must_use]
pub fn from_rows_translation(rows: &[[f32; 3]; 3], translation: [f32; 3]) -> Mat4 {
    let [r0, r1, r2] = *rows;
    [
        [r0[0], r0[1], r0[2], translation[0]],
        [r1[0], r1[1], r1[2], translation[1]],
        [r2[0], r2[1], r2[2], translation[2]],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Transform a point (the matrix's fourth column is the translation, no perspective).
#[must_use]
pub fn transform_point(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    for (row, slot) in out.iter_mut().enumerate() {
        let mut sum = 0.0f32;
        for (k, value) in p.iter().enumerate() {
            sum += m.get(row).and_then(|r| r.get(k)).copied().unwrap_or(0.0) * value;
        }
        *slot = sum + m.get(row).and_then(|r| r.get(3)).copied().unwrap_or(0.0);
    }
    out
}

/// Transform a direction (the translation is ignored).
#[must_use]
pub fn transform_direction(m: &Mat4, d: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    for (row, slot) in out.iter_mut().enumerate() {
        let mut sum = 0.0f32;
        for (k, value) in d.iter().enumerate() {
            sum += m.get(row).and_then(|r| r.get(k)).copied().unwrap_or(0.0) * value;
        }
        *slot = sum;
    }
    out
}

/// The inverse of a rotation-plus-translation matrix (the rotation part is orthonormal, which is
/// what a bind pose from [`crate::skeleton`] gives).
#[must_use]
pub fn inverse_rigid(m: &Mat4) -> Mat4 {
    let mut rows = [[0.0f32; 3]; 3];
    for (i, row) in rows.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            // Transpose the rotation.
            *cell = m.get(j).and_then(|r| r.get(i)).copied().unwrap_or(0.0);
        }
    }
    let t = [m[0][3], m[1][3], m[2][3]];
    let mut translation = [0.0f32; 3];
    for (i, slot) in translation.iter_mut().enumerate() {
        let mut sum = 0.0f32;
        for (j, value) in t.iter().enumerate() {
            sum -= rows.get(i).and_then(|r| r.get(j)).copied().unwrap_or(0.0) * value;
        }
        *slot = sum;
    }
    from_rows_translation(&rows, translation)
}

/// A matrix from a quaternion `[x, y, z, w]` and a translation.
#[must_use]
pub fn from_quaternion_translation(q: [f32; 4], translation: [f32; 3]) -> Mat4 {
    let [x, y, z, w] = q;
    let (xx, yy, zz) = (x * x, y * y, z * z);
    let (xy, xz, yz) = (x * y, x * z, y * z);
    let (wx, wy, wz) = (w * x, w * y, w * z);
    [
        [
            1.0 - 2.0 * (yy + zz),
            2.0 * (xy - wz),
            2.0 * (xz + wy),
            translation[0],
        ],
        [
            2.0 * (xy + wz),
            1.0 - 2.0 * (xx + zz),
            2.0 * (yz - wx),
            translation[1],
        ],
        [
            2.0 * (xz - wy),
            2.0 * (yz + wx),
            1.0 - 2.0 * (xx + yy),
            translation[2],
        ],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Normalise a quaternion, returning the identity when it has no length.
#[must_use]
pub fn normalize_quaternion(q: [f32; 4]) -> [f32; 4] {
    let norm = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if norm <= f32::EPSILON || !norm.is_finite() {
        return [0.0, 0.0, 0.0, 1.0];
    }
    [q[0] / norm, q[1] / norm, q[2] / norm, q[3] / norm]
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

    #[test]
    fn identity_leaves_a_point_alone() {
        assert_eq!(
            transform_point(&identity(), [1.0, 2.0, 3.0]),
            [1.0, 2.0, 3.0]
        );
    }

    #[test]
    fn a_translation_moves_a_point() {
        let mut m = identity();
        m[0][3] = 5.0;
        assert_eq!(transform_point(&m, [1.0, 2.0, 3.0]), [6.0, 2.0, 3.0]);
    }

    #[test]
    fn an_inverse_undoes_the_transform() {
        let m = from_quaternion_translation(
            normalize_quaternion([0.0, 0.3, 0.0, 0.95]),
            [1.0, 2.0, 3.0],
        );
        let back = mul(&inverse_rigid(&m), &m);
        for (row, want) in back.iter().zip(identity().iter()) {
            for (got, expected) in row.iter().zip(want.iter()) {
                assert!((got - expected).abs() < 1e-4, "{got} vs {expected}");
            }
        }
    }

    #[test]
    fn a_quarter_turn_maps_x_to_y() {
        // 90° about z: x -> y.
        let m = from_quaternion_translation(
            normalize_quaternion([
                0.0,
                0.0,
                core::f32::consts::FRAC_1_SQRT_2,
                core::f32::consts::FRAC_1_SQRT_2,
            ]),
            [0.0; 3],
        );
        let p = transform_point(&m, [1.0, 0.0, 0.0]);
        assert!((p[0]).abs() < 1e-5, "{p:?}");
        assert!((p[1] - 1.0).abs() < 1e-5, "{p:?}");
    }
}
