// SPDX-License-Identifier: GPL-3.0-or-later
//! A direct solver for the sparse symmetric systems of the smooth surface (FACE-02-71).
//!
//! The unknowns are points of a surface, so they are put into a good elimination order by cutting
//! the point cloud in halves (nested dissection by place); then `L D L^T`, row by row. Same input,
//! same bytes out: no hashing, no threads.

// Every index below is a row number smaller than `n`, checked where entries are added.
#![allow(clippy::indexing_slicing)]

/// Entries of `L` beyond which a system is refused (a figure of 25,000 points needs about 3 million).
const MAX_FILL: usize = 60_000_000;

/// A symmetric matrix, collected entry by entry; entries at the same place add up.
#[derive(Default)]
pub struct Symmetric {
    n: usize,
    /// `(row, column, value)` with `row >= column`.
    entries: Vec<(u32, u32, f64)>,
}

impl Symmetric {
    pub fn new(n: usize) -> Symmetric {
        Symmetric {
            n,
            entries: Vec::new(),
        }
    }

    /// Adds `value` at `(a, b)` and at `(b, a)`.
    pub fn add(&mut self, a: usize, b: usize, value: f64) {
        if a < self.n && b < self.n {
            self.entries.push((a.max(b) as u32, a.min(b) as u32, value));
        }
    }

    /// Adds `weight * row^T row`.
    pub fn add_square(&mut self, row: &[(usize, f64)], weight: f64) {
        for (i, &(a, x)) in row.iter().enumerate() {
            for &(b, y) in &row[..=i] {
                self.add(a, b, weight * x * y);
            }
        }
    }

    fn merged(&mut self) {
        self.entries.sort_by_key(|&(a, b, _)| (a, b));
        self.entries.dedup_by(|next, kept| {
            let same = (next.0, next.1) == (kept.0, kept.1);
            if same {
                kept.2 += next.2;
            }
            same
        });
    }

    /// The values on the diagonal.
    pub fn diagonal(&self) -> Vec<f64> {
        let mut out = vec![0.0; self.n];
        for &(a, b, v) in &self.entries {
            if a == b {
                out[a as usize] += v;
            }
        }
        out
    }

    /// Minimises `x^T K x` plus `pull[i] * |x[i] - start[i]|^2` over the points where `free` holds,
    /// the others stay where they are. `None` when the system is too large or not positive.
    pub fn relax(
        mut self,
        x: &mut [[f64; 3]],
        free: &[bool],
        start: Option<(&[[f64; 3]], &[f64])>,
    ) -> Option<()> {
        self.merged();
        let mut slot = vec![u32::MAX; self.n];
        let ids: Vec<usize> = (0..self.n).filter(|&i| free[i]).collect();
        if ids.is_empty() {
            return Some(());
        }
        for (k, &i) in ids.iter().enumerate() {
            slot[i] = k as u32;
        }
        let whole = self.diagonal();
        let mut some: Vec<f64> = ids.iter().map(|&i| whole[i]).collect();
        some.sort_by(f64::total_cmp);
        let half = some.len() / 2;
        let median = if some.len() % 2 == 1 {
            some[half]
        } else {
            (some[half - 1] + some[half]) / 2.0
        };
        // A little hold on every point, so a system without any pull is still positive.
        let hold = (1e-10 * median).max(f64::MIN_POSITIVE);
        let mut a = Symmetric::new(ids.len());
        let mut rhs: Vec<[f64; 3]> = Vec::with_capacity(ids.len());
        for (k, &i) in ids.iter().enumerate() {
            let mut right = x[i].map(|c| c * hold);
            let mut own = hold;
            if let Some((place, pull)) = start {
                own += pull[i];
                for (r, c) in right.iter_mut().zip(place[i]) {
                    *r += pull[i] * c;
                }
            }
            a.add(k, k, own);
            rhs.push(right);
        }
        for &(p, q, v) in &self.entries {
            let (p, q) = (p as usize, q as usize);
            match (slot[p], slot[q]) {
                (u32::MAX, u32::MAX) => {}
                (k, u32::MAX) => take(&mut rhs[k as usize], x[q], v),
                (u32::MAX, k) => take(&mut rhs[k as usize], x[p], v),
                (k, l) => a.add(k as usize, l as usize, v),
            }
        }
        let at: Vec<[f64; 3]> = ids.iter().map(|&i| x[i]).collect();
        a.solve(&at, &mut rhs)?;
        for (&i, to) in ids.iter().zip(rhs) {
            x[i] = to;
        }
        Some(())
    }

    /// Solves `A x = b` in place for three right sides at once. `at` is where every unknown lies in
    /// space, which only decides the order of elimination.
    pub fn solve(mut self, at: &[[f64; 3]], b: &mut [[f64; 3]]) -> Option<()> {
        let n = self.n;
        self.merged();
        // Neighbours of every unknown, for the order.
        let mut start = vec![0usize; n + 1];
        for &(p, q, _) in self.entries.iter().filter(|e| e.0 != e.1) {
            start[p as usize + 1] += 1;
            start[q as usize + 1] += 1;
        }
        for i in 0..n {
            start[i + 1] += start[i];
        }
        let mut fill = start.clone();
        let mut near = vec![0u32; start[n]];
        for &(p, q, _) in self.entries.iter().filter(|e| e.0 != e.1) {
            near[fill[p as usize]] = q;
            fill[p as usize] += 1;
            near[fill[q as usize]] = p;
            fill[q as usize] += 1;
        }
        let mut order = Order {
            at,
            start: &start,
            near: &near,
            side: vec![0; n],
            cuts: 0,
            out: Vec::with_capacity(n),
        };
        order.cut((0..n as u32).collect());
        let order = order.out;
        let mut rank = vec![0u32; n];
        for (k, &i) in order.iter().enumerate() {
            rank[i as usize] = k as u32;
        }
        // Row k of the reordered matrix, left of the diagonal.
        let mut diagonal = vec![0.0; n];
        let mut rows: Vec<(u32, u32, f64)> = Vec::with_capacity(self.entries.len());
        for &(p, q, v) in &self.entries {
            let (p, q) = (rank[p as usize], rank[q as usize]);
            if p == q {
                diagonal[p as usize] = v;
            } else {
                rows.push((p.max(q), p.min(q), v));
            }
        }
        rows.sort_by_key(|&(p, q, _)| (p, q));
        let mut row_start = vec![0usize; n + 1];
        for &(p, _, _) in &rows {
            row_start[p as usize + 1] += 1;
        }
        for i in 0..n {
            row_start[i + 1] += row_start[i];
        }

        // The elimination tree and how many entries every column of L gets.
        let mut parent = vec![u32::MAX; n];
        let mut seen = vec![u32::MAX; n];
        let mut count = vec![0usize; n];
        for k in 0..n {
            seen[k] = k as u32;
            for &(_, q, _) in &rows[row_start[k]..row_start[k + 1]] {
                let mut i = q as usize;
                while seen[i] != k as u32 {
                    if parent[i] == u32::MAX {
                        parent[i] = k as u32;
                    }
                    count[i] += 1;
                    seen[i] = k as u32;
                    i = parent[i] as usize;
                }
            }
        }
        let mut column = vec![0usize; n + 1];
        for i in 0..n {
            column[i + 1] = column[i] + count[i];
        }
        if column[n] > MAX_FILL {
            return None;
        }
        let mut index = vec![0u32; column[n]];
        let mut value = vec![0.0f64; column[n]];
        let mut end: Vec<usize> = column[..n].to_vec();
        let mut d = vec![0.0f64; n];
        let mut work = vec![0.0f64; n];
        let mut reach: Vec<u32> = Vec::new();
        seen.fill(u32::MAX);
        for k in 0..n {
            seen[k] = k as u32;
            reach.clear();
            for &(_, q, v) in &rows[row_start[k]..row_start[k + 1]] {
                work[q as usize] += v;
                let mut i = q as usize;
                while seen[i] != k as u32 {
                    seen[i] = k as u32;
                    reach.push(i as u32);
                    i = parent[i] as usize;
                }
            }
            let mut pivot = diagonal[k];
            // A child before its parents: numbers grow towards the tree's root.
            reach.sort_unstable();
            for &i in &reach {
                let i = i as usize;
                let y = work[i];
                work[i] = 0.0;
                for p in column[i]..end[i] {
                    work[index[p] as usize] -= value[p] * y;
                }
                let l = y / d[i];
                pivot -= l * y;
                index[end[i]] = k as u32;
                value[end[i]] = l;
                end[i] += 1;
            }
            if !(pivot.is_finite() && pivot > 0.0) {
                return None;
            }
            d[k] = pivot;
        }

        let mut y: Vec<[f64; 3]> = order.iter().map(|&i| b[i as usize]).collect();
        for i in 0..n {
            let from = y[i];
            for p in column[i]..column[i + 1] {
                take(&mut y[index[p] as usize], from, value[p]);
            }
        }
        for i in (0..n).rev() {
            let mut own = y[i].map(|c| c / d[i]);
            for p in column[i]..column[i + 1] {
                take(&mut own, y[index[p] as usize], value[p]);
            }
            y[i] = own;
        }
        if y.iter().flatten().any(|c| !c.is_finite()) {
            return None;
        }
        for (&i, to) in order.iter().zip(y) {
            b[i as usize] = to;
        }
        Some(())
    }
}

/// `to -= from * by`.
fn take(to: &mut [f64; 3], from: [f64; 3], by: f64) {
    for (t, f) in to.iter_mut().zip(from) {
        *t -= f * by;
    }
}

/// Nested dissection: the points are cut in halves by place, the points of one half that touch the
/// other are eliminated last.
struct Order<'a> {
    at: &'a [[f64; 3]],
    start: &'a [usize],
    near: &'a [u32],
    /// The cut in which a point was last in the far half.
    side: Vec<u32>,
    cuts: u32,
    out: Vec<u32>,
}

impl Order<'_> {
    fn cut(&mut self, mut ids: Vec<u32>) {
        if ids.len() <= 16 {
            self.out.append(&mut ids);
            return;
        }
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for &i in &ids {
            for c in 0..3 {
                low[c] = low[c].min(self.at[i as usize][c]);
                high[c] = high[c].max(self.at[i as usize][c]);
            }
        }
        let wide = |c: usize| high[c] - low[c];
        let axis = (1..3).fold(0, |best, c| if wide(c) > wide(best) { c } else { best });
        let half = ids.len() / 2;
        ids.select_nth_unstable_by(half, |&a, &b| {
            self.at[a as usize][axis]
                .total_cmp(&self.at[b as usize][axis])
                .then(a.cmp(&b))
        });
        let mut far = ids.split_off(half);
        far.sort_unstable();
        ids.sort_unstable();
        self.cuts += 1;
        for &i in &far {
            self.side[i as usize] = self.cuts;
        }
        let (mut between, near): (Vec<u32>, Vec<u32>) = ids.into_iter().partition(|&i| {
            let i = i as usize;
            self.near[self.start[i]..self.start[i + 1]]
                .iter()
                .any(|&j| self.side[j as usize] == self.cuts)
        });
        self.cut(near);
        self.cut(far);
        self.out.append(&mut between);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square plate of points with springs between neighbours, pulled to a known place.
    #[test]
    fn a_plate_of_springs_is_solved_exactly() {
        let side = 30;
        let n = side * side;
        let id = |i: usize, j: usize| i * side + j;
        let at: Vec<[f64; 3]> = (0..n)
            .map(|k| [(k / side) as f64, (k % side) as f64, 0.0])
            .collect();
        let want: Vec<[f64; 3]> = (0..n)
            .map(|k| {
                let k = k as f64;
                [(k * 0.37).sin(), (k * 0.11).cos(), k * 0.01]
            })
            .collect();
        let mut dense = vec![0.0; n * n];
        let mut a = Symmetric::new(n);
        let mut put = |p: usize, q: usize, v: f64| {
            a.add(p, q, v);
            dense[p * n + q] += v;
            if p != q {
                dense[q * n + p] += v;
            }
        };
        for i in 0..side {
            for j in 0..side {
                put(id(i, j), id(i, j), 0.01);
                for (k, l) in [(i + 1, j), (i, j + 1), (i + 2, j)] {
                    if k < side && l < side {
                        let v = 1.0 + ((i * 7 + j * 3) % 5) as f64;
                        put(id(i, j), id(i, j), v);
                        put(id(k, l), id(k, l), v);
                        put(id(i, j), id(k, l), -v);
                    }
                }
            }
        }
        let mut b: Vec<[f64; 3]> = (0..n)
            .map(|p| {
                let mut sum = [0.0; 3];
                for q in 0..n {
                    for c in 0..3 {
                        sum[c] += dense[p * n + q] * want[q][c];
                    }
                }
                sum
            })
            .collect();
        assert!(a.solve(&at, &mut b).is_some());
        for (x, y) in b.iter().flatten().zip(want.iter().flatten()) {
            assert!((x - y).abs() < 1e-9, "{x} {y}");
        }
    }

    #[test]
    fn a_system_that_is_not_positive_is_refused() {
        let mut a = Symmetric::new(2);
        a.add(0, 0, 1.0);
        a.add(1, 1, 1.0);
        a.add(0, 1, 2.0);
        assert!(a.solve(&[[0.0; 3]; 2], &mut [[1.0; 3]; 2]).is_none());
        let mut nan = Symmetric::new(1);
        nan.add(0, 0, f64::NAN);
        assert!(nan.solve(&[[0.0; 3]], &mut [[1.0; 3]]).is_none());
    }
}
