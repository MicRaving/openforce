// SPDX-License-Identifier: GPL-3.0-or-later
//! The small sized linear algebra the fit needs: a 4x4 symmetric eigensolver (Horn's closed-form
//! similarity transform), a dense Cholesky for the 100 identity coefficients, and a Jacobi
//! preconditioned conjugate gradient for the sparse systems of the non-rigid fit and the
//! deformation transfer. No external dependency; every loop is bounded by the vector length.

use sf_core::error::{Error, ErrorKind, R};
use sf_face::v3::{self, V3};

/// A symmetric 4x4 eigen-decomposition by cyclic Jacobi rotations.
/// Returns the eigenvalues and the eigenvectors as columns.
pub fn jacobi_eigen4(mut a: [[f64; 4]; 4]) -> ([f64; 4], [[f64; 4]; 4]) {
    let mut v = [[0.0f64; 4]; 4];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    // Ours: 40 sweeps are far more than a 4x4 needs; the tolerance stops early.
    for _ in 0..40 {
        let mut off = 0.0;
        for p in 0..4 {
            for q in p + 1..4 {
                off += a[p][q] * a[p][q];
            }
        }
        if off < 1e-18 {
            break;
        }
        for p in 0..4 {
            for q in p + 1..4 {
                if a[p][q].abs() < 1e-18 {
                    continue;
                }
                let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for k in 0..4 {
                    let (akp, akq) = (a[k][p], a[k][q]);
                    a[k][p] = c * akp - s * akq;
                    a[k][q] = s * akp + c * akq;
                }
                for k in 0..4 {
                    let (apk, aqk) = (a[p][k], a[q][k]);
                    a[p][k] = c * apk - s * aqk;
                    a[q][k] = s * apk + c * aqk;
                }
                for row in v.iter_mut() {
                    let (vkp, vkq) = (row[p], row[q]);
                    row[p] = c * vkp - s * vkq;
                    row[q] = s * vkp + c * vkq;
                }
            }
        }
    }
    let mut d = [0.0f64; 4];
    for i in 0..4 {
        d[i] = a[i][i];
    }
    (d, v)
}

/// Solve `A x = b` for a symmetric positive definite row-major `n x n` `a` (Cholesky).
pub fn cholesky_solve(n: usize, a: &[f64], b: &[f64]) -> R<Vec<f64>> {
    if a.len() != n * n || b.len() != n {
        return Err(Error::new(ErrorKind::Internal).context("cholesky: size mismatch"));
    }
    let mut l = vec![0.0f64; n * n];
    for i in 0..n {
        for j in 0..=i {
            let mut s = a[i * n + j];
            for k in 0..j {
                s -= l[i * n + k] * l[j * n + k];
            }
            if i == j {
                if s <= 1e-20 {
                    return Err(Error::new(ErrorKind::Internal)
                        .context(format!("cholesky: not positive definite at {i} ({s})")));
                }
                l[i * n + i] = s.sqrt();
            } else {
                l[i * n + j] = s / l[j * n + j];
            }
        }
    }
    let mut y = vec![0.0f64; n];
    for i in 0..n {
        let mut s = b[i];
        for k in 0..i {
            s -= l[i * n + k] * y[k];
        }
        y[i] = s / l[i * n + i];
    }
    let mut x = vec![0.0f64; n];
    for i in (0..n).rev() {
        let mut s = y[i];
        for k in i + 1..n {
            s -= l[k * n + i] * x[k];
        }
        x[i] = s / l[i * n + i];
    }
    Ok(x)
}

fn dot3(a: &[[f64; 3]], b: &[[f64; 3]]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(p, q)| p[0] * q[0] + p[1] * q[1] + p[2] * q[2])
        .sum()
}

/// Solve a symmetric positive definite system whose unknowns are 3-vectors sharing one scalar
/// matrix (`mul` applies that matrix to each coordinate). Jacobi preconditioned CG, started from
/// zero. Returns the solution; `iters` bounds the work, and the tolerance is relative to `|b|`.
pub fn pcg3(
    diag: &[f64],
    b: &[[f64; 3]],
    mul: impl Fn(&[[f64; 3]], &mut [[f64; 3]]),
    iters: usize,
    tolerance: f64,
) -> Vec<[f64; 3]> {
    let n = b.len();
    let mut x = vec![[0.0f64; 3]; n];
    let mut r = b.to_vec();
    let mut z = vec![[0.0f64; 3]; n];
    let mut p = vec![[0.0f64; 3]; n];
    let mut ap = vec![[0.0f64; 3]; n];
    let apply_precond = |r: &[[f64; 3]], z: &mut [[f64; 3]]| {
        for i in 0..n {
            let d = diag[i].max(1e-12);
            z[i] = [r[i][0] / d, r[i][1] / d, r[i][2] / d];
        }
    };
    apply_precond(&r, &mut z);
    p.copy_from_slice(&z);
    let mut rz = dot3(&r, &z);
    let target = tolerance * tolerance * dot3(b, b).max(1e-30);
    for _ in 0..iters {
        mul(&p, &mut ap);
        let denom = dot3(&p, &ap);
        if denom.abs() < 1e-30 {
            break;
        }
        let alpha = rz / denom;
        for i in 0..n {
            for c in 0..3 {
                x[i][c] += alpha * p[i][c];
                r[i][c] -= alpha * ap[i][c];
            }
        }
        if dot3(&r, &r) < target {
            break;
        }
        apply_precond(&r, &mut z);
        let rz_new = dot3(&r, &z);
        let beta = rz_new / rz.max(1e-30);
        rz = rz_new;
        for i in 0..n {
            for c in 0..3 {
                p[i][c] = z[i][c] + beta * p[i][c];
            }
        }
    }
    x
}

/// The nearest of `points` to `p` (index and squared distance). Brute force: a game head has
/// 200-700 head vertices, which is cheaper than a tree at this size.
pub fn nearest_vertex(points: &[V3], p: V3) -> Option<(usize, f32)> {
    let mut best: Option<(usize, f32)> = None;
    for (i, q) in points.iter().enumerate() {
        let d = v3::len(v3::sub(*q, p));
        if best.is_none_or(|b| d < b.1) {
            best = Some((i, d));
        }
    }
    best
}

/// The closest point of the triangle `(a, b, c)` to `p`: position and barycentrics.
pub fn closest_on_triangle(p: V3, a: V3, b: V3, c: V3) -> (V3, [f32; 3]) {
    let ab = v3::sub(b, a);
    let ac = v3::sub(c, a);
    let ap = v3::sub(p, a);
    let d1 = v3::dot(ab, ap);
    let d2 = v3::dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = v3::sub(p, b);
    let d3 = v3::dot(ab, bp);
    let d4 = v3::dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let t = d1 / (d1 - d3);
        return (v3::lerp(a, b, t), [1.0 - t, t, 0.0]);
    }
    let cp = v3::sub(p, c);
    let d5 = v3::dot(ab, cp);
    let d6 = v3::dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let t = d2 / (d2 - d6);
        return (v3::lerp(a, c, t), [1.0 - t, 0.0, t]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let t = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (v3::lerp(b, c, t), [0.0, 1.0 - t, t]);
    }
    let sum = va + vb + vc;
    if sum.abs() < 1e-20 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let inv = 1.0 / sum;
    let w = [va * inv, vb * inv, vc * inv];
    (
        [
            a[0] * w[0] + b[0] * w[1] + c[0] * w[2],
            a[1] * w[0] + b[1] * w[1] + c[1] * w[2],
            a[2] * w[0] + b[2] * w[1] + c[2] * w[2],
        ],
        w,
    )
}

/// The closest point of a triangle soup to `p`: `(triangle, barycentrics, distance)`.
pub fn nearest_surface(
    positions: &[V3],
    triangles: &[[u32; 3]],
    p: V3,
) -> Option<(usize, [f32; 3], f32)> {
    let mut best: Option<(usize, [f32; 3], f32)> = None;
    for (t, tri) in triangles.iter().enumerate() {
        let (Some(&a), Some(&b), Some(&c)) = (
            positions.get(tri[0] as usize),
            positions.get(tri[1] as usize),
            positions.get(tri[2] as usize),
        ) else {
            continue;
        };
        let (q, w) = closest_on_triangle(p, a, b, c);
        let d = v3::len(v3::sub(q, p));
        if best.is_none_or(|x| d < x.2) {
            best = Some((t, w, d));
        }
    }
    best
}

/// Umeyama's similarity transform from `from` to `to` by Horn's quaternion method:
/// `to ~= scale * R * from + translation`.
pub fn similarity(from: &[V3], to: &[V3]) -> Option<(f32, [[f32; 3]; 3], V3)> {
    let n = from.len().min(to.len());
    if n < 3 {
        return None;
    }
    let mut mu_x = [0.0f64; 3];
    let mut mu_y = [0.0f64; 3];
    for i in 0..n {
        for c in 0..3 {
            mu_x[c] += f64::from(from[i][c]);
            mu_y[c] += f64::from(to[i][c]);
        }
    }
    for c in 0..3 {
        mu_x[c] /= n as f64;
        mu_y[c] /= n as f64;
    }
    let mut s = [[0.0f64; 3]; 3];
    let mut var_x = 0.0f64;
    for i in 0..n {
        let x = [
            f64::from(from[i][0]) - mu_x[0],
            f64::from(from[i][1]) - mu_x[1],
            f64::from(from[i][2]) - mu_x[2],
        ];
        let y = [
            f64::from(to[i][0]) - mu_y[0],
            f64::from(to[i][1]) - mu_y[1],
            f64::from(to[i][2]) - mu_y[2],
        ];
        for r in 0..3 {
            for c in 0..3 {
                s[r][c] += x[r] * y[c];
            }
        }
        var_x += x[0] * x[0] + x[1] * x[1] + x[2] * x[2];
    }
    if var_x < 1e-20 {
        return None;
    }
    let (sxx, sxy, sxz) = (s[0][0], s[0][1], s[0][2]);
    let (syx, syy, syz) = (s[1][0], s[1][1], s[1][2]);
    let (szx, szy, szz) = (s[2][0], s[2][1], s[2][2]);
    let n_mat = [
        [sxx + syy + szz, syz - szy, szx - sxz, sxy - syx],
        [syz - szy, sxx - syy - szz, sxy + syx, szx + sxz],
        [szx - sxz, sxy + syx, -sxx + syy - szz, syz + szy],
        [sxy - syx, szx + sxz, syz + szy, -sxx - syy + szz],
    ];
    let (values, vectors) = jacobi_eigen4(n_mat);
    let mut best = 0;
    for k in 1..4 {
        if values[k] > values[best] {
            best = k;
        }
    }
    let q = [
        vectors[0][best],
        vectors[1][best],
        vectors[2][best],
        vectors[3][best],
    ];
    let norm = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if norm < 1e-20 {
        return None;
    }
    let (w, x, y, z) = (q[0] / norm, q[1] / norm, q[2] / norm, q[3] / norm);
    let r = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    // scale = trace(R S) / variance (the least-squares scale for this rotation). Horn's
    // quaternion can come out as the inverse rotation depending on the S convention, so take
    // the orientation whose trace is larger: that is the one that orients `from` onto `to`.
    let mut r = r;
    let mut trace = 0.0f64;
    let mut trace_transposed = 0.0f64;
    for i in 0..3 {
        for j in 0..3 {
            // trace(R S) = sum R_ij S_ji with S stored as S[r][c] = sum x_r y_c.
            trace += r[i][j] * s[j][i];
            trace_transposed += r[i][j] * s[i][j];
        }
    }
    if trace_transposed > trace {
        r = [
            [r[0][0], r[1][0], r[2][0]],
            [r[0][1], r[1][1], r[2][1]],
            [r[0][2], r[1][2], r[2][2]],
        ];
        trace = trace_transposed;
    }
    let scale = trace / var_x;
    let mut t = [0.0f64; 3];
    for c in 0..3 {
        t[c] = mu_y[c] - scale * (r[c][0] * mu_x[0] + r[c][1] * mu_x[1] + r[c][2] * mu_x[2]);
    }
    Some((
        scale as f32,
        r.map(|row| row.map(|v| v as f32)),
        [t[0] as f32, t[1] as f32, t[2] as f32],
    ))
}

/// Apply a similarity transform.
pub fn apply_similarity(scale: f32, r: &[[f32; 3]; 3], t: V3, p: V3) -> V3 {
    let q = [
        r[0][0] * p[0] + r[0][1] * p[1] + r[0][2] * p[2],
        r[1][0] * p[0] + r[1][1] * p[1] + r[1][2] * p[2],
        r[2][0] * p[0] + r[2][1] * p[1] + r[2][2] * p[2],
    ];
    [
        scale * q[0] + t[0],
        scale * q[1] + t[1],
        scale * q[2] + t[2],
    ]
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_eigensolver_returns_the_eigenvalues_of_a_diagonal_matrix() {
        let (d, v) = jacobi_eigen4([
            [3.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 2.0, 0.0],
            [0.0, 0.0, 0.0, 0.5],
        ]);
        let mut sorted = d;
        sorted.sort_by(f64::total_cmp);
        assert!((sorted[0] - 0.5).abs() < 1e-9);
        assert!((sorted[3] - 3.0).abs() < 1e-9);
        // Eigenvectors are orthonormal columns.
        for i in 0..4 {
            let n: f64 = (0..4).map(|k| v[k][i] * v[k][i]).sum();
            assert!((n - 1.0).abs() < 1e-9);
        }
    }

    #[test]
    fn cholesky_solves_a_two_by_two() {
        // [[4, 1], [1, 3]] x = [1, 2]
        let x = cholesky_solve(2, &[4.0, 1.0, 1.0, 3.0], &[1.0, 2.0]).expect("solve");
        assert!((4.0 * x[0] + x[1] - 1.0).abs() < 1e-12);
        assert!((x[0] + 3.0 * x[1] - 2.0).abs() < 1e-12);
        assert!(cholesky_solve(2, &[1.0, 0.0, 0.0, -1.0], &[1.0, 1.0]).is_err());
    }

    #[test]
    fn the_cg_solves_a_small_laplacian() {
        // The path graph Laplacian of 4 vertices plus the identity: (L + I) x = b.
        let n = 4;
        let mut diag = vec![2.0f64; n];
        for d in diag.iter_mut().take(n) {
            *d += 1.0;
        }
        // L's diagonal is degree, so L + I has 2,3,3,2.
        diag = vec![2.0, 3.0, 3.0, 2.0];
        let b: Vec<[f64; 3]> = (0..n).map(|i| [i as f64, 1.0, -1.0]).collect();
        let mul = |x: &[[f64; 3]], out: &mut [[f64; 3]]| {
            for i in 0..n {
                for c in 0..3 {
                    let mut s = diag[i] * x[i][c];
                    if i > 0 {
                        s -= x[i - 1][c];
                    }
                    if i + 1 < n {
                        s -= x[i + 1][c];
                    }
                    out[i][c] = s;
                }
            }
        };
        let x = pcg3(&diag, &b, mul, 200, 1e-12);
        // Check the residual.
        let mut ax = vec![[0.0f64; 3]; n];
        let mul2 = |x: &[[f64; 3]], out: &mut [[f64; 3]]| {
            for i in 0..n {
                for c in 0..3 {
                    let mut s = diag[i] * x[i][c];
                    if i > 0 {
                        s -= x[i - 1][c];
                    }
                    if i + 1 < n {
                        s -= x[i + 1][c];
                    }
                    out[i][c] = s;
                }
            }
        };
        mul2(&x, &mut ax);
        for i in 0..n {
            for c in 0..3 {
                assert!((ax[i][c] - b[i][c]).abs() < 1e-8, "residual at {i},{c}");
            }
        }
    }

    #[test]
    fn a_similarity_recovers_a_known_transform() {
        // A rotated, scaled and moved copy of four points.
        let from = vec![
            [0.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
        ];
        let (scale, r, t) = (
            2.5f32,
            [[0.0f32, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            [4.0f32, -2.0, 7.0],
        );
        let to: Vec<V3> = from
            .iter()
            .map(|&p| apply_similarity(scale, &r, t, p))
            .collect();
        let (s, rr, tt) = similarity(&from, &to).expect("fit");
        eprintln!("scale {s} r {rr:?} t {tt:?}");
        assert!((s - scale).abs() < 1e-4, "scale {s}");
        for i in 0..3 {
            for j in 0..3 {
                assert!((rr[i][j] - r[i][j]).abs() < 1e-4, "rotation {i},{j}");
            }
            assert!((tt[i] - t[i]).abs() < 1e-3, "translation {i}");
        }
    }

    #[test]
    fn the_closest_point_of_a_triangle_is_inside_or_on_its_border() {
        let (a, b, c) = ([0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let (p, w) = closest_on_triangle([0.2, 0.2, 1.0], a, b, c);
        assert!((p[2]).abs() < 1e-6);
        assert!((w[0] + w[1] + w[2] - 1.0).abs() < 1e-6);
        let (p, _) = closest_on_triangle([-1.0, -1.0, 0.0], a, b, c);
        assert!((p[0]).abs() < 1e-6 && (p[1]).abs() < 1e-6);
    }
}
