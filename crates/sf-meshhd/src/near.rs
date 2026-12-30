// SPDX-License-Identifier: GPL-3.0-or-later
//! The nearest of many places: a tree of halves over a fixed set of points (FACE-02-71).

// The tree is a permutation of the points' own numbers.
#![allow(clippy::indexing_slicing)]

type P = [f64; 3];

/// Points sorted into a balanced tree: the middle of every range splits it along `axis[middle]`.
pub struct Tree<'a> {
    at: &'a [P],
    ids: Vec<u32>,
    axis: Vec<u8>,
}

impl<'a> Tree<'a> {
    pub fn new(at: &'a [P]) -> Tree<'a> {
        let mut tree = Tree {
            at,
            ids: (0..at.len() as u32).collect(),
            axis: vec![0; at.len()],
        };
        let mut open = vec![(0, at.len())];
        while let Some((a, b)) = open.pop() {
            if b - a < 2 {
                continue;
            }
            let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for &i in &tree.ids[a..b] {
                for c in 0..3 {
                    low[c] = low[c].min(at[i as usize][c]);
                    high[c] = high[c].max(at[i as usize][c]);
                }
            }
            let wide = |c: usize| high[c] - low[c];
            let axis = (1..3).fold(0, |best, c| if wide(c) > wide(best) { c } else { best });
            let middle = (a + b) / 2;
            tree.ids[a..b].select_nth_unstable_by(middle - a, |&p, &q| {
                at[p as usize][axis]
                    .total_cmp(&at[q as usize][axis])
                    .then(p.cmp(&q))
            });
            tree.axis[middle] = axis as u8;
            open.push((a, middle));
            open.push((middle + 1, b));
        }
        tree
    }

    /// The `many` points nearest to `p`, nearest first; equally near ones by their number.
    pub fn nearest(&self, p: P, many: usize, out: &mut Vec<(f64, u32)>) {
        out.clear();
        if many > 0 {
            self.look(p, many, 0, self.ids.len(), out);
        }
    }

    fn look(&self, p: P, many: usize, a: usize, b: usize, out: &mut Vec<(f64, u32)>) {
        if a >= b {
            return;
        }
        let middle = (a + b) / 2;
        let id = self.ids[middle];
        let q = self.at[id as usize];
        let axis = self.axis[middle] as usize;
        let gap = p[axis] - q[axis];
        let (near, far) = if gap < 0.0 {
            ((a, middle), (middle + 1, b))
        } else {
            ((middle + 1, b), (a, middle))
        };
        self.look(p, many, near.0, near.1, out);
        let away = (0..3).map(|c| (p[c] - q[c]).powi(2)).sum::<f64>();
        let before = |x: &(f64, u32)| x.0.total_cmp(&away).then(x.1.cmp(&id)).is_lt();
        let slot = out.partition_point(before);
        if slot < many {
            out.insert(slot, (away, id));
            out.truncate(many);
        }
        if out.len() < many || out.last().is_some_and(|x| gap * gap <= x.0) {
            self.look(p, many, far.0, far.1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_finds_what_a_full_search_finds() {
        let at: Vec<P> = (0..500)
            .map(|i| {
                let i = f64::from(i);
                [
                    (i * 1.7).sin(),
                    (i * 0.9).cos(),
                    ((i * 0.31).sin() * 4.0).round(),
                ]
            })
            .collect();
        let tree = Tree::new(&at);
        let mut found = Vec::new();
        for p in at
            .iter()
            .step_by(7)
            .map(|p| [p[0] + 0.01, p[1], p[2] - 0.2])
        {
            tree.nearest(p, 12, &mut found);
            let mut all: Vec<(f64, u32)> = at
                .iter()
                .zip(0u32..)
                .map(|(q, i)| ((0..3).map(|c| (p[c] - q[c]).powi(2)).sum(), i))
                .collect();
            all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            assert_eq!(found, all[..12]);
        }
        tree.nearest([0.0; 3], 0, &mut found);
        assert!(found.is_empty());
    }
}
