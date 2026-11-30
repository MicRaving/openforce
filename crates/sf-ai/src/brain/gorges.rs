// SPDX-License-Identifier: GPL-3.0-or-later
//! The narrow passes round a seat's home (AI-02-15, r67, ours): where the seat puts its towers.
//!
//! The original's free-game computer player builds nothing (AI-02-07 addendum r59), so there is
//! no engine rule for where defences go; the owner asked for them at the gorges round the home
//! island. The terrain is open knowledge (AI-02-02: the walk sectors), so a seat may read it
//! whole.
//!
//! The method: a walk flood from the home over the cells a figure can stand on (the grid's
//! `passable`, the same the walks use), out to [`REACH`] steps. Every cell the flood reaches at
//! the rim is the end of a way out; its way back to the home crosses one wavefront per step.
//! A wavefront's cells that lie within [`MERGE`] of each other are one passage (a few trees in
//! a pass do not split it), and a passage's width is its extent. Along each way out, the
//! narrowest passage at least [`FIRST`] steps from home is that way's gorge when it is at most
//! [`GORGE_WIDTH`] wide; a way out with no such passage is open ground and has none.

use sf_game::map::MapGrid;
use sf_game::Cell;

use super::dist;

/// The widest pass that counts as a gorge (cells across, ours).
pub(crate) const GORGE_WIDTH: u16 = 10;
/// How far the flood walks from home (steps, ours: the home island of the multiplayer maps).
const REACH: u16 = 48;
/// The nearest a gorge may lie to home (steps, ours: the base's own buildings stand nearer).
const FIRST: u16 = 10;
/// Wavefront cells this near are one passage (cells, ours).
const MERGE: u16 = 3;

/// A narrow pass on a way out of the home.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gorge {
    /// The middle of the narrowest wavefront.
    pub cell: Cell,
    /// A cell four steps back towards home on the way through it (where a tower stands).
    pub inner: Cell,
    /// Its width in cells.
    pub width: u16,
    /// Its walk distance from home.
    pub steps: u16,
    /// The cells of the narrowest wavefront (a building there would close the pass).
    pub throat: Vec<Cell>,
}

/// The gorges on the ways out of `home` (nearest first). Deterministic: the flood visits the
/// cells in a fixed order.
pub fn find(grid: &MapGrid, home: Cell) -> Vec<Gorge> {
    let size = grid.size();
    let side = usize::from(REACH) * 2 + 1;
    let x0 = i32::from(home.x) - i32::from(REACH);
    let y0 = i32::from(home.y) - i32::from(REACH);
    let index = |c: Cell| -> Option<usize> {
        let lx = i32::from(c.x) - x0;
        let ly = i32::from(c.y) - y0;
        if lx < 0 || ly < 0 || lx >= side as i32 || ly >= side as i32 {
            return None;
        }
        Some(ly as usize * side + lx as usize)
    };
    let cell_at = |i: usize| -> Option<Cell> {
        let x = u16::try_from(x0 + (i % side) as i32).ok()?;
        let y = u16::try_from(y0 + (i / side) as i32).ok()?;
        Some(Cell::new(x, y))
    };
    const NONE: u16 = u16::MAX;
    let mut steps = vec![NONE; side * side];
    let mut parent = vec![usize::MAX; side * side];
    let mut queue = std::collections::VecDeque::new();
    // The home monument blocks its own cells: start from the standing cells next to it.
    for &(dx, dy) in sf_game::spells::spiral().iter().take(49) {
        let (Ok(x), Ok(y)) = (
            u16::try_from(i32::from(home.x) + i32::from(dx)),
            u16::try_from(i32::from(home.y) + i32::from(dy)),
        ) else {
            continue;
        };
        let c = Cell::new(x, y);
        if x < size && y < size && grid.passable(c) {
            if let Some(i) = index(c) {
                if let Some(s) = steps.get_mut(i) {
                    if *s == NONE {
                        *s = 0;
                        queue.push_back(i);
                    }
                }
            }
        }
    }
    while let Some(i) = queue.pop_front() {
        let here = steps.get(i).copied().unwrap_or(NONE);
        if here >= REACH {
            continue;
        }
        let Some(c) = cell_at(i) else { continue };
        for (dx, dy) in [
            (1i32, 0i32),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ] {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(c.x) + dx),
                u16::try_from(i32::from(c.y) + dy),
            ) else {
                continue;
            };
            if x >= size || y >= size {
                continue;
            }
            let n = Cell::new(x, y);
            let Some(j) = index(n) else { continue };
            if steps.get(j).copied() != Some(NONE) || !grid.passable(n) {
                continue;
            }
            // No squeezing between two diagonal blocks.
            if dx != 0
                && dy != 0
                && !grid.passable(Cell::new(x, c.y))
                && !grid.passable(Cell::new(c.x, y))
            {
                continue;
            }
            if let Some(s) = steps.get_mut(j) {
                *s = here + 1;
            }
            if let Some(p) = parent.get_mut(j) {
                *p = i;
            }
            queue.push_back(j);
        }
    }
    // The passages of each wavefront: union of the front's cells within MERGE.
    let mut root: Vec<usize> = (0..side * side).collect();
    fn find_root(root: &mut [usize], mut i: usize) -> usize {
        while let Some(&p) = root.get(i) {
            if p == i {
                break;
            }
            let gp = root.get(p).copied().unwrap_or(p);
            if let Some(r) = root.get_mut(i) {
                *r = gp;
            }
            i = p;
        }
        i
    }
    let m = i32::from(MERGE);
    for i in 0..side * side {
        let s = steps.get(i).copied().unwrap_or(NONE);
        if s == NONE || s < FIRST {
            continue;
        }
        let Some(c) = cell_at(i) else { continue };
        for dy in -m..=m {
            for dx in -m..=m {
                if (dy, dx) <= (0, 0) {
                    continue;
                }
                let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(c.x) + dx),
                    u16::try_from(i32::from(c.y) + dy),
                ) else {
                    continue;
                };
                let Some(j) = index(Cell::new(x, y)) else {
                    continue;
                };
                if steps.get(j).copied() == Some(s) {
                    let (a, b) = (find_root(&mut root, i), find_root(&mut root, j));
                    if a != b {
                        let (lo, hi) = (a.min(b), a.max(b));
                        if let Some(r) = root.get_mut(hi) {
                            *r = lo;
                        }
                    }
                }
            }
        }
    }
    // Each passage's extent (bounding box) and cells.
    let mut extent: std::collections::BTreeMap<usize, (u16, u16, u16, u16, Vec<Cell>)> =
        std::collections::BTreeMap::new();
    for i in 0..side * side {
        let s = steps.get(i).copied().unwrap_or(NONE);
        if s == NONE || s < FIRST {
            continue;
        }
        let Some(c) = cell_at(i) else { continue };
        let r = find_root(&mut root, i);
        let e = extent.entry(r).or_insert((c.x, c.y, c.x, c.y, Vec::new()));
        e.0 = e.0.min(c.x);
        e.1 = e.1.min(c.y);
        e.2 = e.2.max(c.x);
        e.3 = e.3.max(c.y);
        e.4.push(c);
    }
    let width = |r: usize| -> u16 {
        extent
            .get(&r)
            .map_or(u16::MAX, |e| (e.2 - e.0).max(e.3 - e.1) + 1)
    };
    // Along every way out, the narrowest passage.
    let mut chosen: std::collections::BTreeMap<usize, (u16, usize)> =
        std::collections::BTreeMap::new();
    for i in 0..side * side {
        if steps.get(i).copied() != Some(REACH) {
            continue;
        }
        let mut best: Option<(u16, u16, usize, usize)> = None;
        let mut at = i;
        let mut guard = 0;
        while let Some(&p) = parent.get(at) {
            if p == usize::MAX || guard > usize::from(REACH) + 2 {
                break;
            }
            guard += 1;
            let s = steps.get(at).copied().unwrap_or(NONE);
            // (the rim's own fronts are cut by the flood's edge: not a pass)
            if s >= FIRST && s + 4 <= REACH {
                let r = find_root(&mut root, at);
                let w = width(r);
                if best.is_none_or(|(bw, bs, _, _)| (w, s) < (bw, bs)) {
                    best = Some((w, s, r, at));
                }
            }
            at = p;
        }
        if let Some((w, _, r, path_cell)) = best {
            if w <= GORGE_WIDTH {
                chosen.entry(r).or_insert((w, path_cell));
            }
        }
    }
    let mut out: Vec<Gorge> = Vec::new();
    for (r, (w, path_cell)) in chosen {
        let Some(e) = extent.get(&r) else { continue };
        let cells = &e.4;
        let n = cells.len().max(1) as u32;
        let cx = cells.iter().map(|c| u32::from(c.x)).sum::<u32>() / n;
        let cy = cells.iter().map(|c| u32::from(c.y)).sum::<u32>() / n;
        let mid = Cell::new(
            u16::try_from(cx).unwrap_or(0),
            u16::try_from(cy).unwrap_or(0),
        );
        let Some(centre) = cells
            .iter()
            .copied()
            .min_by_key(|c| (dist(*c, mid), c.x, c.y))
        else {
            continue;
        };
        // Four steps back towards home on the way through.
        let Some(mut inner) = cell_at(path_cell) else {
            continue;
        };
        let mut at = path_cell;
        for _ in 0..4 {
            match parent.get(at).copied() {
                Some(p) if p != usize::MAX => {
                    at = p;
                    if let Some(c) = cell_at(p) {
                        inner = c;
                    }
                }
                _ => break,
            }
        }
        let s = steps
            .get(index(centre).unwrap_or(0))
            .copied()
            .unwrap_or(NONE);
        out.push(Gorge {
            cell: centre,
            inner,
            width: w,
            steps: s,
            throat: cells.clone(),
        });
    }
    // Two passes side by side are one gorge: the narrower stays.
    out.sort_by_key(|g| (g.width, g.steps, g.cell.x, g.cell.y));
    let mut kept: Vec<Gorge> = Vec::new();
    for g in out {
        if kept.iter().all(|k| dist(k.cell, g.cell) > 12) {
            kept.push(g);
        }
    }
    kept.sort_by_key(|g| (g.steps, g.cell.x, g.cell.y));
    kept
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A walled home with one 5-wide pass to the east and open ground to the west.
    #[test]
    fn a_narrow_pass_out_of_a_walled_home_is_its_gorge() {
        let size = 160u16;
        let mut blocked = vec![false; usize::from(size) * usize::from(size)];
        // A wall at x = 95, open only for y in 78..=82; and a wall at x = 45, open for y 40..=120.
        for y in 0..size {
            let i = usize::from(y) * usize::from(size);
            if !(78..=82).contains(&y) {
                for x in 95..98u16 {
                    if let Some(b) = blocked.get_mut(i + usize::from(x)) {
                        *b = true;
                    }
                }
            }
            if !(40..=120).contains(&y) {
                for x in 45..48u16 {
                    if let Some(b) = blocked.get_mut(i + usize::from(x)) {
                        *b = true;
                    }
                }
            }
        }
        let mut grid = MapGrid::flat(size);
        for y in 0..size {
            for x in 0..size {
                let i = usize::from(y) * usize::from(size) + usize::from(x);
                if blocked.get(i).copied().unwrap_or(false) {
                    let c = Cell::new(x, y);
                    let flags = grid.flags(c) | sf_game::map::cell_flags::BLOCKED;
                    grid.set_dynamic(c, flags, 0, 0);
                }
            }
        }
        let home = Cell::new(80, 80);
        let gorges = find(&grid, home);
        assert_eq!(gorges.len(), 1, "{gorges:?}");
        let g = gorges.first().unwrap();
        assert!(g.width <= 6, "{g:?}");
        assert!(
            (95..=97).contains(&g.cell.x) && (78..=82).contains(&g.cell.y),
            "{g:?}"
        );
        assert!(g.inner.x < g.cell.x, "the tower side is home's: {g:?}");
    }
}
