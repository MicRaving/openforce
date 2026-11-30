// SPDX-License-Identifier: GPL-3.0-or-later
//! A smooth displacement field over space: Gaussian radial basis functions fitted by kernel
//! ridge regression. The fit moves the template with such fields instead of snapping vertices,
//! so the template keeps its own surface detail (lips, lids, nostrils) and only its proportions
//! change; inner parts (teeth, tongue, eyeballs) sit in the same space and move with the skin
//! around them; and the field's Jacobian is the local linear map the expression deltas are
//! carried through ([`crate::transfer`]).

use sf_core::error::{Error, ErrorKind, R};
use sf_face::v3::{self, V3};

/// A 3 x 3 matrix, row-major.
pub type M3 = [[f32; 3]; 3];

/// The identity matrix.
pub const IDENTITY: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// `m * v`.
pub fn mul_v(m: &M3, v: V3) -> V3 {
    [0, 1, 2].map(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
}

/// `a * b`.
pub fn mul_m(a: &M3, b: &M3) -> M3 {
    let mut out = [[0.0f32; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = (0..3).map(|k| a[r][k] * b[k][c]).sum();
        }
    }
    out
}

/// The determinant of `m` (below 0 the map folds space through itself).
pub fn det(m: &M3) -> f32 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

/// `k * m`.
pub fn scale_m(m: &M3, k: f32) -> M3 {
    m.map(|row| row.map(|v| v * k))
}

/// The displacement `d(x) = sum_i w_i exp(-q(x - c_i) / (2 sigma^2))` with the distance
/// `q(v) = |v|^2 - c (v . axis)^2`, `c = 1 - 1/stretch^2`: the kernel is `stretch` times longer
/// along `axis`. Stretched along the face's forward axis, the field is nearly constant in depth,
/// so a tooth or an eyeball moves with the skin in front of it and depth gaps keep their size.
#[derive(Clone, Debug, Default)]
pub struct Field {
    pub centres: Vec<V3>,
    pub weights: Vec<V3>,
    pub sigma: f32,
    pub axis: V3,
    /// `1 - 1/stretch^2` (0: round kernel).
    pub squash: f32,
}

impl Field {
    /// No displacement anywhere.
    pub fn zero() -> Self {
        Self::default()
    }

    /// Fit the field to `targets` (the displacement wanted at each of `points`). `softness` per
    /// point is the ridge term: 0 interpolates, larger values let the point give way to
    /// smoothness. The kernel width `sigma` sets the shortest wavelength the field carries.
    pub fn fit(points: &[V3], targets: &[V3], softness: &[f32], sigma: f32) -> R<Self> {
        Self::fit_stretched(points, targets, softness, sigma, [0.0, 0.0, 1.0], 1.0)
    }

    /// [`Field::fit`] with the kernel `stretch` times longer along `axis` (unit).
    pub fn fit_stretched(
        points: &[V3],
        targets: &[V3],
        softness: &[f32],
        sigma: f32,
        axis: V3,
        stretch: f32,
    ) -> R<Self> {
        let squash = 1.0 - 1.0 / (stretch * stretch).max(1.0);
        let q = |d: V3| v3::dot(d, d) - squash * v3::dot(d, axis).powi(2);
        let n = points.len();
        if n == 0 {
            return Ok(Self::zero());
        }
        if targets.len() != n || softness.len() != n || sigma.is_nan() || sigma <= 0.0 {
            return Err(Error::new(ErrorKind::Internal).context("field: size mismatch"));
        }
        let inv = 1.0 / (2.0 * f64::from(sigma) * f64::from(sigma));
        let mut a = vec![0.0f64; n * n];
        for i in 0..n {
            for j in 0..=i {
                let d = v3::sub(points[i], points[j]);
                let k = (-f64::from(q(d)) * inv).exp();
                a[i * n + j] = k;
                a[j * n + i] = k;
            }
            a[i * n + i] += f64::from(softness[i].max(1e-6));
        }
        let l = cholesky(n, &a)?;
        let mut weights = vec![[0.0f32; 3]; n];
        for c in 0..3 {
            let b: Vec<f64> = targets.iter().map(|t| f64::from(t[c])).collect();
            let x = cholesky_apply(n, &l, &b);
            for i in 0..n {
                weights[i][c] = x[i] as f32;
            }
        }
        Ok(Self {
            centres: points.to_vec(),
            weights,
            sigma,
            axis,
            squash,
        })
    }

    fn q(&self, d: V3) -> f32 {
        v3::dot(d, d) - self.squash * v3::dot(d, self.axis).powi(2)
    }

    /// The displacement at `x`.
    pub fn at(&self, x: V3) -> V3 {
        let inv = 1.0 / (2.0 * self.sigma * self.sigma).max(1e-20);
        let mut out = [0.0f32; 3];
        for (c, w) in self.centres.iter().zip(&self.weights) {
            let d = v3::sub(x, *c);
            let k = (-self.q(d) * inv).exp();
            out = v3::add(out, v3::scale(*w, k));
        }
        out
    }

    /// `I + grad d` at `x`: how the map `x -> x + d(x)` stretches and turns a small vector.
    pub fn jacobian(&self, x: V3) -> M3 {
        let s2 = (self.sigma * self.sigma).max(1e-20);
        let inv = 1.0 / (2.0 * s2);
        let mut j = IDENTITY;
        for (c, w) in self.centres.iter().zip(&self.weights) {
            let d = v3::sub(x, *c);
            let k = (-self.q(d) * inv).exp();
            // grad q / 2 = d - squash (d . axis) axis
            let g = v3::sub(d, v3::scale(self.axis, self.squash * v3::dot(d, self.axis)));
            for r in 0..3 {
                for col in 0..3 {
                    j[r][col] -= w[r] * k * g[col] / s2;
                }
            }
        }
        j
    }
}

/// Lower Cholesky factor of a symmetric positive definite row-major `n x n` matrix.
fn cholesky(n: usize, a: &[f64]) -> R<Vec<f64>> {
    let mut l = vec![0.0f64; n * n];
    for i in 0..n {
        for j in 0..=i {
            let mut s = a[i * n + j];
            for k in 0..j {
                s -= l[i * n + k] * l[j * n + k];
            }
            if i == j {
                if s <= 1e-14 {
                    return Err(Error::new(ErrorKind::Internal)
                        .context(format!("field: not positive definite at {i}")));
                }
                l[i * n + i] = s.sqrt();
            } else {
                l[i * n + j] = s / l[j * n + j];
            }
        }
    }
    Ok(l)
}

fn cholesky_apply(n: usize, l: &[f64], b: &[f64]) -> Vec<f64> {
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
    x
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_stiff_fit_interpolates_and_the_jacobian_matches_finite_differences() {
        let pts = [
            [0.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        let tgt = [
            [0.1f32, 0.0, 0.0],
            [0.0, 0.2, 0.0],
            [0.0, 0.0, -0.1],
            [0.05, 0.05, 0.05],
        ];
        let f = Field::fit(&pts, &tgt, &[1e-6; 4], 0.8).unwrap();
        for (p, t) in pts.iter().zip(&tgt) {
            let d = f.at(*p);
            assert!(v3::len(v3::sub(d, *t)) < 1e-3, "{d:?} vs {t:?}");
        }
        let x = [0.3f32, 0.4, 0.2];
        let j = f.jacobian(x);
        let h = 1e-3f32;
        for c in 0..3 {
            let mut a = x;
            let mut b = x;
            a[c] -= h;
            b[c] += h;
            let (da, db) = (f.at(a), f.at(b));
            for r in 0..3 {
                let fd = (db[r] - da[r]) / (2.0 * h) + if r == c { 1.0 } else { 0.0 };
                assert!(
                    (fd - j[r][c]).abs() < 2e-2,
                    "J[{r}][{c}] {} vs {fd}",
                    j[r][c]
                );
            }
        }
    }

    #[test]
    fn a_stretched_field_hardly_changes_along_its_axis_and_its_jacobian_is_right() {
        let pts = [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let tgt = [[0.1f32, 0.0, 0.0], [0.0, 0.2, 0.0], [0.0, 0.0, -0.1]];
        let f = Field::fit_stretched(&pts, &tgt, &[1e-4; 3], 0.8, [0.0, 0.0, 1.0], 4.0).unwrap();
        let (a, b) = (f.at([0.3, 0.3, 0.0]), f.at([0.3, 0.3, 0.25]));
        assert!(
            v3::len(v3::sub(a, b)) < 0.01 * v3::len(a).max(1e-3) + 2e-3,
            "{a:?} {b:?}"
        );
        let x = [0.2f32, 0.5, 0.3];
        let j = f.jacobian(x);
        let h = 1e-3f32;
        for c in 0..3 {
            let (mut lo, mut hi) = (x, x);
            lo[c] -= h;
            hi[c] += h;
            let (dl, dh) = (f.at(lo), f.at(hi));
            for r in 0..3 {
                let fd = (dh[r] - dl[r]) / (2.0 * h) + if r == c { 1.0 } else { 0.0 };
                assert!(
                    (fd - j[r][c]).abs() < 2e-2,
                    "J[{r}][{c}] {} vs {fd}",
                    j[r][c]
                );
            }
        }
    }

    #[test]
    fn the_determinant_tells_a_fold() {
        assert!((det(&IDENTITY) - 1.0).abs() < 1e-6);
        let mirror = [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]];
        assert!((det(&mirror) + 1.0).abs() < 1e-6);
        let squeeze = [[1.0, 0.0, 0.0], [0.0, 0.25, 0.0], [0.0, 0.3, 1.0]];
        assert!((det(&squeeze) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn the_zero_field_is_the_identity_map() {
        let f = Field::zero();
        assert_eq!(f.at([1.0, 2.0, 3.0]), [0.0; 3]);
        assert_eq!(f.jacobian([1.0, 2.0, 3.0]), IDENTITY);
    }
}
