// SPDX-License-Identifier: GPL-3.0-or-later
//! The small numerical tools of the cut head: painted lines through points, blurs, nearest
//! points and a smooth warp. Lengths are metres in the head's own axes: ahead, up, across.

pub type P = [f64; 3];
pub const MM: f64 = 0.001;

pub fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: P, s: f64) -> P {
    a.map(|x| x * s)
}

pub fn mix(a: P, b: P, t: f64) -> P {
    add(scale(a, 1.0 - t), scale(b, t))
}

pub fn len(a: P) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

pub fn unit(a: P) -> P {
    scale(a, 1.0 / len(a).max(1e-15))
}

pub fn cross(a: P, b: P) -> P {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The smooth step from 0 at 0 to 1 at 1.
pub fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// `n` numbers from `a` to `b`, both included.
pub fn steps(a: f64, b: f64, n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| a + (b - a) * i as f64 / (n.max(2) - 1) as f64)
        .collect()
}

/// A line `y(x)` through points: straight between them, or bent without ever overshooting one
/// (Fritsch and Carlson's monotone cubic).
#[derive(Clone, Debug)]
pub struct Line {
    pub from: f64,
    pub to: f64,
    points: Vec<[f64; 2]>,
    /// The slope at every point; `None` for a straight line.
    slopes: Option<Vec<f64>>,
}

impl Line {
    /// Through `points` in millimetres, ascending (at least two).
    pub fn new(points: &[[f64; 2]], straight: bool) -> Line {
        let p: Vec<[f64; 2]> = points.iter().map(|q| q.map(|x| x * MM)).collect();
        let slopes = (!straight && p.len() > 2).then(|| slopes(&p));
        Line {
            from: p.first().map_or(0.0, |q| q[0]),
            to: p.last().map_or(0.0, |q| q[0]),
            points: p,
            slopes,
        }
    }

    pub fn at(&self, x: f64) -> f64 {
        let p = &self.points;
        let x = x.clamp(self.from, self.to);
        let i = p.partition_point(|q| q[0] <= x).clamp(1, p.len() - 1) - 1;
        let (a, b) = (p[i], p[i + 1]);
        let h = b[0] - a[0];
        let t = (x - a[0]) / h;
        match &self.slopes {
            None => a[1] + (b[1] - a[1]) * t,
            Some(d) => {
                let u = 1.0 - t;
                a[1] * (1.0 + 2.0 * t) * u * u
                    + d[i] * h * t * u * u
                    + b[1] * t * t * (3.0 - 2.0 * t)
                    - d[i + 1] * h * t * t * u
            }
        }
    }

    /// Whether `x` lies strictly between the ends.
    pub fn spans(&self, x: f64) -> bool {
        x > self.from && x < self.to
    }

    pub fn middle(&self) -> f64 {
        (self.from + self.to) / 2.0
    }
}

fn slopes(p: &[[f64; 2]]) -> Vec<f64> {
    let n = p.len();
    let h: Vec<f64> = p.windows(2).map(|w| w[1][0] - w[0][0]).collect();
    let m: Vec<f64> = p
        .windows(2)
        .map(|w| (w[1][1] - w[0][1]) / (w[1][0] - w[0][0]))
        .collect();
    let end = |h0: f64, h1: f64, m0: f64, m1: f64| {
        let d = ((2.0 * h0 + h1) * m0 - h0 * m1) / (h0 + h1);
        if d * m0 <= 0.0 {
            0.0
        } else if m0 * m1 <= 0.0 && d.abs() > 3.0 * m0.abs() {
            3.0 * m0
        } else {
            d
        }
    };
    let mut d = vec![0.0; n];
    d[0] = end(h[0], h[1], m[0], m[1]);
    d[n - 1] = end(h[n - 2], h[n - 3], m[n - 2], m[n - 3]);
    for k in 1..n - 1 {
        if m[k - 1] * m[k] > 0.0 {
            let (a, b) = (2.0 * h[k] + h[k - 1], h[k] + 2.0 * h[k - 1]);
            d[k] = (a + b) / (a / m[k - 1] + b / m[k]);
        }
    }
    d
}

/// A Gaussian blur of a row, cut off at four deviations; past an end stands the end's value.
pub fn blur(v: &[f64], sigma: f64) -> Vec<f64> {
    let r = (4.0 * sigma + 0.5) as i64;
    let k: Vec<f64> = (-r..=r)
        .map(|i| (-0.5 * (i as f64 / sigma).powi(2)).exp())
        .collect();
    let total: f64 = k.iter().sum();
    let last = v.len() as i64 - 1;
    (0..=last)
        .map(|i| {
            let near = k.iter().zip(-r..=r);
            let sum: f64 = near
                .map(|(w, j)| w * v[(i + j).clamp(0, last) as usize])
                .sum();
            sum / total
        })
        .collect()
}

/// [`blur`] of a row of colours or directions.
pub fn blur3(v: &[P], sigma: f64) -> Vec<P> {
    let of = |c: usize| {
        let row: Vec<f64> = v.iter().map(|p| p[c]).collect();
        blur(&row, sigma)
    };
    let (a, b, c) = (of(0), of(1), of(2));
    (0..v.len()).map(|i| [a[i], b[i], c[i]]).collect()
}

/// [`blur`] of a table along its columns and its rows.
pub fn blur_table(v: &[Vec<f64>], down: f64, across: f64) -> Vec<Vec<f64>> {
    let mut out: Vec<Vec<f64>> = v.iter().map(|r| blur(r, across)).collect();
    for c in 0..out.first().map_or(0, Vec::len) {
        let column: Vec<f64> = out.iter().map(|r| r[c]).collect();
        for (r, x) in out.iter_mut().zip(blur(&column, down)) {
            r[c] = x;
        }
    }
    out
}

/// The value below which the share `q` of `v` lies, between two values linearly.
pub fn quantile(v: &[f64], q: f64) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    let at = q * (v.len().max(1) - 1) as f64;
    let i = at as usize;
    let a = v.get(i).copied().unwrap_or(0.0);
    let b = v.get(i + 1).copied().unwrap_or(a);
    a + (b - a) * (at - i as f64)
}

/// Nearest points among many (a k-d tree kept in one list).
pub struct Near<const D: usize> {
    points: Vec<[f64; D]>,
    order: Vec<u32>,
}

/// What a search has found: the `most` nearest within `reach`, nearest first (squared distances).
struct Found {
    most: usize,
    reach: f64,
    best: Vec<(f64, usize)>,
}

impl Found {
    fn limit(&self) -> f64 {
        match self.best.last() {
            Some(b) if self.best.len() >= self.most => b.0.min(self.reach),
            _ => self.reach,
        }
    }

    fn take(&mut self, d: f64, i: usize) {
        if d > self.reach {
            return;
        }
        let at = self.best.partition_point(|b| (b.0, b.1) < (d, i));
        if at < self.most {
            self.best.insert(at, (d, i));
            self.best.truncate(self.most);
        }
    }
}

fn arrange<const D: usize>(p: &[[f64; D]], order: &mut [u32], axis: usize) {
    if order.len() < 2 {
        return;
    }
    let mid = order.len() / 2;
    order.select_nth_unstable_by(mid, |a, b| {
        let (x, y) = (p[*a as usize][axis], p[*b as usize][axis]);
        x.total_cmp(&y).then(a.cmp(b))
    });
    let (low, high) = order.split_at_mut(mid);
    arrange(p, low, (axis + 1) % D);
    arrange(p, &mut high[1..], (axis + 1) % D);
}

impl<const D: usize> Near<D> {
    pub fn new(points: Vec<[f64; D]>) -> Near<D> {
        let mut order: Vec<u32> = (0..points.len() as u32).collect();
        arrange(&points, &mut order, 0);
        Near { points, order }
    }

    /// The `k` nearest points to `q`: distance and index, nearest first.
    pub fn some(&self, q: [f64; D], k: usize) -> Vec<(f64, usize)> {
        self.search(q, k, f64::INFINITY)
    }

    /// The nearest point (`None` among none).
    pub fn one(&self, q: [f64; D]) -> Option<(f64, usize)> {
        self.some(q, 1).first().copied()
    }

    /// Every point within `reach` of `q`.
    pub fn within(&self, q: [f64; D], reach: f64) -> Vec<usize> {
        let all = self.search(q, usize::MAX, reach * reach);
        all.into_iter().map(|x| x.1).collect()
    }

    fn search(&self, q: [f64; D], most: usize, reach: f64) -> Vec<(f64, usize)> {
        let mut found = Found {
            most,
            reach,
            best: Vec::new(),
        };
        self.visit(q, &self.order, 0, &mut found);
        found.best.iter().map(|(d, i)| (d.sqrt(), *i)).collect()
    }

    fn visit(&self, q: [f64; D], order: &[u32], axis: usize, found: &mut Found) {
        let mid = order.len() / 2;
        let Some(i) = order.get(mid) else { return };
        let p = self.points[*i as usize];
        let d: f64 = p.iter().zip(q).map(|(a, b)| (a - b) * (a - b)).sum();
        found.take(d, *i as usize);
        let off = q[axis] - p[axis];
        let (low, high) = (&order[..mid], &order[mid + 1..]);
        let (first, second) = if off < 0.0 { (low, high) } else { (high, low) };
        self.visit(q, first, (axis + 1) % D, found);
        if off * off <= found.limit() {
            self.visit(q, second, (axis + 1) % D, found);
        }
    }
}

/// A smooth map of the plane that carries points to others (thin plate splines).
pub struct Warp {
    from: Vec<[f64; 2]>,
    /// Per point, then for the plane's `1, x, y`, the two results' factors.
    factors: Vec<[f64; 2]>,
}

fn plate(a: [f64; 2], b: [f64; 2]) -> f64 {
    let r2 = (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);
    if r2 > 0.0 {
        0.5 * r2 * r2.ln()
    } else {
        0.0
    }
}

impl Warp {
    pub fn new(from: Vec<[f64; 2]>, to: &[[f64; 2]]) -> Warp {
        let n = from.len();
        let mut a = vec![vec![0.0; n + 5]; n + 3];
        for i in 0..n {
            for j in 0..n {
                a[i][j] = plate(from[i], from[j]);
            }
            for (k, v) in [1.0, from[i][0], from[i][1]].into_iter().enumerate() {
                a[i][n + k] = v;
                a[n + k][i] = v;
            }
            a[i][n + 3] = to[i][0] - from[i][0];
            a[i][n + 4] = to[i][1] - from[i][1];
        }
        Warp {
            factors: eliminate(a),
            from,
        }
    }

    /// Where `p` goes, as a way from `p`.
    pub fn way(&self, p: [f64; 2]) -> [f64; 2] {
        let kernels = self.from.iter().map(|q| plate(p, *q));
        let mut out = [0.0; 2];
        for (k, f) in kernels.chain([1.0, p[0], p[1]]).zip(&self.factors) {
            out[0] += k * f[0];
            out[1] += k * f[1];
        }
        out
    }
}

/// Solves the square system whose rows end in two right sides (a singular one gives zeros).
fn eliminate(mut a: Vec<Vec<f64>>) -> Vec<[f64; 2]> {
    let n = a.len();
    for c in 0..n {
        let pivot = (c..n)
            .max_by(|x, y| a[*x][c].abs().total_cmp(&a[*y][c].abs()))
            .unwrap_or(c);
        a.swap(c, pivot);
        if a[c][c].abs() < 1e-14 {
            return vec![[0.0; 2]; n];
        }
        let row = a[c].clone();
        for (r, other) in a.iter_mut().enumerate() {
            let f = other[c] / row[c];
            if r != c && f != 0.0 {
                for (x, y) in other.iter_mut().zip(&row).skip(c) {
                    *x -= f * y;
                }
            }
        }
    }
    (0..n)
        .map(|i| [a[i][n] / a[i][i], a[i][n + 1] / a[i][i]])
        .collect()
}

/// The parabola nearest to points `(x, y)`: its factors, lowest first.
pub fn parabola(points: &[[f64; 2]]) -> [f64; 3] {
    // Measured from the points' middle and in their own width: metres squared are near nothing.
    let n = points.len().max(1) as f64;
    let m = points.iter().map(|p| p[0]).sum::<f64>() / n;
    let w = points.iter().map(|p| (p[0] - m).abs()).fold(1e-9, f64::max);
    let mut a = vec![vec![0.0; 5]; 3];
    for [x, y] in points {
        let u = (x - m) / w;
        let k = [1.0, u, u * u];
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] += k[i] * k[j];
            }
            a[i][3] += y * k[i];
        }
    }
    let s = eliminate(a);
    let (c, b, a) = (s[0][0], s[1][0] / w, s[2][0] / (w * w));
    [c - b * m + a * m * m, b - 2.0 * a * m, a]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_goes_through_its_points_and_never_past_them() {
        let p = [[0.0, 0.0], [10.0, 5.0], [20.0, 5.0], [30.0, 1.0]];
        let line = Line::new(&p, false);
        for [x, y] in p {
            assert!((line.at(x * MM) - y * MM).abs() < 1e-12);
        }
        assert!((line.at(15.0 * MM) - 5.0 * MM).abs() < 1e-12, "flat");
        assert!((0..300).all(|i| line.at(f64::from(i) * 1e-4) <= 5.0 * MM + 1e-12));
        assert_eq!(line.at(-1.0), line.at(0.0));
        assert!((Line::new(&p, true).at(5.0 * MM) - 2.5 * MM).abs() < 1e-12);
    }

    #[test]
    fn a_blur_keeps_a_level_and_a_sum() {
        assert!(blur(&[2.0; 7], 3.0).iter().all(|x| (x - 2.0).abs() < 1e-12));
        let mut one = vec![0.0; 41];
        one[20] = 1.0;
        let sum: f64 = blur(&one, 1.2).iter().sum();
        assert!((sum - 1.0).abs() < 1e-12);
        assert!((quantile(&[3.0, 1.0, 2.0], 0.75) - 2.5).abs() < 1e-12);
    }

    #[test]
    fn the_tree_finds_what_a_search_through_all_finds() {
        let p: Vec<[f64; 3]> = (0..500)
            .map(|i| [7, 13, 29].map(|k| f64::from(i * k % 101)))
            .collect();
        let near = Near::new(p.clone());
        for q in [[3.0, 50.0, 90.0], [-5.0, 0.0, 0.5], [100.0, 7.0, 44.0]] {
            let mut all: Vec<(f64, usize)> = p
                .iter()
                .enumerate()
                .map(|(i, a)| (len(sub(*a, q)), i))
                .collect();
            all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            assert_eq!(near.some(q, 10), all[..10]);
            let mut within = near.within(q, 30.3);
            within.sort_unstable();
            let mut want: Vec<usize> = all.iter().filter(|a| a.0 <= 30.3).map(|a| a.1).collect();
            want.sort_unstable();
            assert_eq!(within, want);
        }
        assert!(Near::<2>::new(Vec::new()).one([0.0; 2]).is_none());
    }

    #[test]
    fn a_warp_carries_its_points_and_a_parabola_is_found() {
        let from = vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0], [0.4, 0.5]];
        let to = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0], [0.5, 0.7]];
        let warp = Warp::new(from.clone(), &to);
        for (a, b) in from.iter().zip(to) {
            let way = warp.way(*a);
            assert!((a[0] + way[0] - b[0]).abs() < 1e-9 && (a[1] + way[1] - b[1]).abs() < 1e-9);
        }
        let p: Vec<[f64; 2]> = (0..9)
            .map(f64::from)
            .map(|x| [x, 2.0 - x + 0.5 * x * x])
            .collect();
        let f = parabola(&p);
        assert!(f
            .iter()
            .zip([2.0, -1.0, 0.5])
            .all(|(a, b)| (a - b).abs() < 1e-8));
    }
}
