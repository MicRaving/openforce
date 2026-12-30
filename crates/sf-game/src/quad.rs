// SPDX-License-Identifier: GPL-3.0-or-later
//! The coarse node graph ("quads") that long walks route through (PATH-01-T3).
//!
//! The world keeps a quad tree over the map: the root covers the whole map, every node splits into
//! four equal squares, and the leaves tile the map. A node is a *leaf* once its block lies in one
//! sector (or is fully blocked), so open ground is covered by a few big leaves and the ground
//! around obstacles by small ones, down to single cells. Leaves that touch (by an edge or a corner)
//! are linked. A walk to a far target runs an A* over those leaves, and the grid search then
//! walks toward the centre of the node two steps ahead on that route.
//!
//! Construction follows the engine's map-load pass: the tree is first cut uniformly down to
//! 32-cell squares (breadth first), then every leaf is tested in index order and split further
//! while its block is not uniform.

use crate::figure::Cell;
use crate::map::MapGrid;

/// The uniform cut stops at squares of this size (the loop runs while the child size is >= this).
const COARSE_SIZE: u16 = 32;
/// Cost of entering a node of size `s` is `s * STEP_COST`.
const STEP_COST: u32 = 10;

/// The leaves a node touches, in the order the engine keeps them.
///
/// The lists are short (on the shipped maps a leaf has 7.5 entries on average, 14 at the 99th
/// percentile and 32 at most), and the tree is rebuilt whole on every change of blocking, so
/// the first eight entries live in the node itself (placestutter20): a `Vec` per node was four
/// heap allocations per split and one pointer chase per neighbour visited. Past eight entries
/// the rest spills into `more`; the order is the same either way.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Adjacent {
    inline: [u32; 8],
    len: u8,
    more: Vec<u32>,
}

impl Adjacent {
    /// The entries kept in the node.
    const INLINE: usize = 8;

    pub fn len(&self) -> usize {
        usize::from(self.len).saturating_add(self.more.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0 && self.more.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &u32> {
        self.inline
            .get(..usize::from(self.len))
            .unwrap_or_default()
            .iter()
            .chain(self.more.iter())
    }

    pub fn contains(&self, value: &u32) -> bool {
        self.iter().any(|a| a == value)
    }

    pub fn push(&mut self, value: u32) {
        match usize::from(self.len) {
            len if len < Self::INLINE => {
                if let Some(slot) = self.inline.get_mut(len) {
                    *slot = value;
                    self.len = self.len.saturating_add(1);
                }
            }
            _ => self.more.push(value),
        }
    }

    pub fn clear(&mut self) {
        // The whole value: the unused inline slots take part in the equality.
        *self = Adjacent::default();
    }

    /// Keep the entries `keep` accepts, in order (what `Vec::retain` did).
    ///
    /// The kept sequence is packed back into the node: the inline part full before anything
    /// spills. A freed slot must not be filled by a later push while `more` holds entries, or
    /// that push would jump ahead of them and the list's order - which the routes' ties depend
    /// on - would change.
    pub fn retain(&mut self, mut keep: impl FnMut(&u32) -> bool) {
        let mut kept: [u32; 8] = [0; 8];
        let mut len = 0usize;
        let mut spill: Vec<u32> = Vec::new();
        for &value in self.iter() {
            if !keep(&value) {
                continue;
            }
            match kept.get_mut(len) {
                Some(slot) if len < Self::INLINE => {
                    *slot = value;
                    len += 1;
                }
                _ => spill.push(value),
            }
        }
        self.inline = kept;
        self.len = len as u8;
        self.more = spill;
    }

    /// Remove the first entry equal to `value`, in order (what [`Adjacent::retain`] did for one
    /// value, without the scan and the temporary buffers: a split drops the parent from every
    /// neighbour's list). The packing is `retain`'s: with entries spilled, the first of them
    /// takes the freed inline slot, so the inline part stays full; a list whose inline part
    /// shrinks keeps the tail slot zeroed, the state `retain`'s rebuilt array leaves.
    pub fn remove(&mut self, value: u32) {
        let Some(at) = self.iter().position(|a| *a == value) else {
            return;
        };
        let inline = usize::from(self.len);
        if at < inline {
            if let Some(part) = self.inline.get_mut(at..inline) {
                part.rotate_left(1);
            }
            if let Some(first) = self.more.first().copied() {
                if let Some(slot) = self.inline.get_mut(inline.saturating_sub(1)) {
                    *slot = first;
                }
                self.more.remove(0);
            } else {
                self.len = self.len.saturating_sub(1);
                if let Some(slot) = self.inline.get_mut(inline.saturating_sub(1)) {
                    *slot = 0;
                }
            }
        } else {
            self.more.remove(at - inline);
        }
    }
}

impl<'a> IntoIterator for &'a Adjacent {
    type Item = &'a u32;
    type IntoIter = std::iter::Chain<std::slice::Iter<'a, u32>, std::slice::Iter<'a, u32>>;

    fn into_iter(self) -> Self::IntoIter {
        self.inline
            .get(..usize::from(self.len))
            .unwrap_or_default()
            .iter()
            .chain(self.more.iter())
    }
}

/// One node of the tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuadNode {
    /// Index of the node this one was split from (0 for the root, too).
    pub parent: u32,
    /// Side length in cells (a power of two).
    pub size: u16,
    /// Centre cell. A square of side `s` covers `x - s/2 ..= x + s/2 - 1` (and the same for y);
    /// a single cell is its own centre.
    pub x: u16,
    pub y: u16,
    /// Sector id of the block: 0 when it spans sectors or is blocked.
    pub sector: u16,
    /// The four children (0 = none), in the order top-left, top-right, bottom-left, bottom-right
    /// (y grows upward in this order).
    pub children: [u32; 4],
    /// Touching leaves, in the order the engine keeps them.
    pub adjacent: Adjacent,
}

impl QuadNode {
    pub fn is_leaf(&self) -> bool {
        self.children[0] == 0
    }

    /// Half-open block `(x0, y0, x1, y1)` in cells.
    fn block(&self) -> (i32, i32, i32, i32) {
        block_of(self.size, self.x, self.y)
    }

    /// Whether `cell` lies in the block.
    pub fn contains(&self, cell: Cell) -> bool {
        let (x0, y0, x1, y1) = self.block();
        let (x, y) = (i32::from(cell.x), i32::from(cell.y));
        x >= x0 && x < x1 && y >= y0 && y < y1
    }
}

/// The half-open block `(x0, y0, x1, y1)` in cells of a node of `size` centred at `(x, y)`.
fn block_of(size: u16, x: u16, y: u16) -> (i32, i32, i32, i32) {
    let (x, y) = (i32::from(x), i32::from(y));
    if size == 1 {
        (x, y, x + 1, y + 1)
    } else {
        let h = i32::from(size / 2);
        (x - h, y - h, x + h, y + h)
    }
}

/// Whether the blocks touch or overlap (an edge or a corner in common counts).
fn touching(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    let (ax0, ay0, ax1, ay1) = a;
    let (bx0, by0, bx1, by1) = b;
    ax1.min(bx1) - ax0.max(bx0) >= 0 && ay1.min(by1) - ay0.max(by0) >= 0
}

/// How long a freed node waits before a split may take its number again, in sim ticks (10 a
/// second): 60 s (0x00726540's callers add 600 to the step counter, CORE-01-04). A route that
/// still names the node meanwhile finds a node of size 0, never a new one.
pub const REUSE_DELAY: u32 = 600;

/// A node a collapse freed (PATH-01-13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreedNode {
    pub node: u32,
    /// A split may take it once the step counter is **past** this tick.
    pub after: u32,
}

/// The quad tree of one map.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuadTree {
    nodes: Vec<QuadNode>,
    /// The freed nodes in the order they were freed (the pairs chunk `0x34` stores first).
    free: Vec<FreedNode>,
}

impl QuadTree {
    /// Build the tree the way the engine does after loading a map.
    pub fn build(grid: &MapGrid) -> QuadTree {
        let mut cache = UniformCache::default();
        QuadTree::build_with(grid, &mut cache, None)
    }

    /// [`QuadTree::build`] that keeps every block answer in `cache`, so the changes that follow
    /// (`build_incremental`) only read the region they changed (placestutter20).
    pub fn build_cached(grid: &MapGrid, cache: &mut UniformCache) -> QuadTree {
        *cache = UniformCache::default();
        QuadTree::build_with(grid, cache, None)
    }

    /// [`QuadTree::build`] for a grid that changed only inside `changed` since the last build
    /// with `cache` (placestutter20): a block that lies outside that rectangle keeps the
    /// answer [`uniform`] gave it before, so the map is not read again for it. The tree is
    /// built in the same order from the same answers, so it is the one `build` makes from the
    /// same grid, node for node; `reserve` (the previous tree's node count) only saves the
    /// node array's regrowth.
    pub fn build_incremental(
        grid: &MapGrid,
        cache: &mut UniformCache,
        changed: (Cell, Cell),
        reserve: usize,
    ) -> QuadTree {
        cache.invalidate(grid, changed);
        QuadTree::build_with(grid, cache, Some(reserve))
    }

    fn build_with(grid: &MapGrid, cache: &mut UniformCache, reserve: Option<usize>) -> QuadTree {
        let size = grid.size();
        // The node array's capacity (perf23): a whole build starts from a hint of the tree's
        // size (a Sharrowdale tree has about 0.3 of the map's cells in nodes) instead of
        // doubling from 1, and a rebuild keeps a margin over the previous tree so a placement's
        // few new nodes do not copy the whole 5 MB array. Capacity only: the tree is the same.
        let cells = usize::from(size).saturating_mul(usize::from(size));
        let capacity = reserve.map_or(cells / 2, |n| n + n / 8 + 64).max(1);
        let mut nodes = Vec::with_capacity(capacity);
        nodes.push(QuadNode {
            parent: 0,
            size,
            x: size / 2,
            y: size / 2,
            sector: 1,
            children: [0; 4],
            adjacent: Adjacent::default(),
        });
        let mut tree = QuadTree {
            nodes,
            free: Vec::new(),
        };
        // The uniform cut, level by level, down to COARSE_SIZE squares.
        let mut child = size / 2;
        let mut level_count: u32 = 1;
        let mut next: u32 = 0;
        while child >= COARSE_SIZE {
            for _ in 0..level_count {
                tree.split(next, child, 0);
                next += 1;
            }
            level_count = level_count.saturating_mul(4);
            child /= 2;
        }
        // Every leaf in index order (the table grows while it is walked), split while not uniform.
        let mut i = 0usize;
        while i < tree.nodes.len() {
            let Some(node) = tree.nodes.get(i) else { break };
            if node.is_leaf() && node.sector != 0 {
                let (sector, splittable) = cache.answer(grid, node);
                let size = node.size;
                if let Some(n) = tree.nodes.get_mut(i) {
                    n.sector = sector;
                }
                if sector == 0 && splittable && size > 1 {
                    tree.split(i as u32, size / 2, 0);
                }
            }
            i += 1;
        }
        tree
    }

    /// Keep the tree current **in place** after the cells in `changed` were blocked or freed
    /// (0x00720340, PATH-01-13): only the leaves the rectangle covers are tested, and only they
    /// split or merge. `changed` must hold every cell whose blocking or sector id differs from
    /// the grid the tree was built from - including a sector relabel's cells far outside the
    /// footprint, which is why the caller passes `MapGrid::refresh_region_changed`'s bounds.
    /// `now` is the sim's step counter: it dates the nodes a collapse frees and decides which
    /// freed nodes a split may take.
    ///
    /// For each covered leaf the highest block above it that a whole build keeps as one leaf is
    /// found and its subtree collapsed; if there is none above it, the leaf is stored with its
    /// new sector and split when its block stopped being uniform. The nodes a split makes are
    /// tested after the covered leaves: the reused numbers first, in the order they were taken,
    /// then the appended ones by number. The table is **not** a fresh build's array (a fresh
    /// build re-derives every number); what is preserved is the graph: the leaf partition and
    /// every leaf's neighbour set are a whole build's.
    pub fn update(
        &mut self,
        grid: &MapGrid,
        changed: (Cell, Cell),
        cache: &mut UniformCache,
        now: u32,
    ) {
        cache.invalidate(grid, changed);
        let mut covered = self.leaves_in(changed).into_iter();
        let mut reused = std::collections::VecDeque::new();
        // The first number this update appends.
        let appended = self.nodes.len() as u32;
        let mut cursor = appended;
        loop {
            let id = if let Some(id) = covered.next() {
                id
            } else if let Some(id) = reused.pop_front() {
                id
            } else if (cursor as usize) < self.nodes.len() {
                cursor += 1;
                cursor - 1
            } else {
                break;
            };
            let Some((size, answer)) = self.node(id).and_then(|node| {
                // A hole (size 0), or a leaf another collapse of this update already removed.
                (node.size != 0 && node.is_leaf()).then(|| (node.size, cache.answer(grid, node)))
            }) else {
                continue;
            };
            // The highest block above this leaf (the leaf itself included) that a whole build
            // keeps as **one leaf**: uniform, or dead (sector 0, not splittable). A block
            // answering `(0, may_split)` is one a build splits, so it is skipped - even when a
            // coarser block above it is uniform again (a blocked cell interior to the coarse
            // block can sit on a quadrant's corner or border).
            let mut best: Option<(u32, u16)> =
                (answer.0 != 0 || !answer.1).then_some((id, answer.0));
            let mut at = id;
            while at != 0 {
                let Some(parent) = self.node(at).map(|n| n.parent) else {
                    break;
                };
                let Some(p) = self.node(parent) else { break };
                if p.size == 0 || p.size > COARSE_SIZE {
                    break;
                }
                let a = cache.answer(grid, p);
                if a.0 != 0 || !a.1 {
                    best = Some((parent, a.0));
                }
                at = parent;
            }
            match best {
                Some((top, sector)) if top != id => self.collapse(top, sector, now),
                _ => {
                    if let Some(node) = self.node_mut(id) {
                        node.sector = answer.0;
                    }
                    if answer.0 == 0 && answer.1 && size > 1 {
                        self.split(id, size / 2, now);
                        if let Some(node) = self.node(id) {
                            reused.extend(
                                node.children
                                    .iter()
                                    .copied()
                                    .filter(|c| *c != 0 && *c < appended),
                            );
                        }
                    }
                }
            }
        }
    }

    /// The freed nodes waiting for reuse, in the order they were freed.
    pub fn free_nodes(&self) -> &[FreedNode] {
        &self.free
    }

    /// The leaves whose block overlaps the rectangle, in ascending index (0x00722AF0).
    fn leaves_in(&self, rect: (Cell, Cell)) -> Vec<u32> {
        let (lo, hi) = rect;
        let area = (
            i32::from(lo.x),
            i32::from(lo.y),
            i32::from(hi.x) + 1,
            i32::from(hi.y) + 1,
        );
        let mut out = Vec::new();
        let mut stack = vec![0u32];
        while let Some(id) = stack.pop() {
            let Some(node) = self.node(id) else { continue };
            if node.size == 0 || !touching(node.block(), area) {
                continue;
            }
            if node.is_leaf() {
                out.push(id);
            } else {
                stack.extend(node.children.iter().copied().filter(|c| *c != 0));
            }
        }
        out.sort_unstable();
        out
    }

    /// Merge `parent`'s subtree back into it as one leaf of `sector` (PATH-01-13). The merge goes
    /// one level at a time, deepest first (0x00723E10): a child that is itself split is merged
    /// before its siblings are. The four children's neighbours are then gathered child by child,
    /// each list in its order, the first mention winning; the siblings drop out, every neighbour
    /// loses the children and gets the parent appended, and the gathered list is the parent's
    /// (0x00720340).
    ///
    /// The whole subtree goes: a block can answer `uniform` while a quadrant inside it was split
    /// earlier (a blocked cell interior to the block can sit on a quadrant's corner or border,
    /// which the block's own test does not mind), and a whole build never splits that block.
    fn collapse(&mut self, parent: u32, sector: u16, now: u32) {
        let Some(children) = self.node(parent).map(|p| p.children) else {
            return;
        };
        if children.contains(&0) {
            return;
        }
        for &child in &children {
            if self.node(child).is_some_and(|c| !c.is_leaf()) {
                self.collapse(child, sector, now);
            }
        }
        let mut gathered: Vec<u32> = Vec::new();
        for &child in &children {
            let Some(node) = self.node(child) else {
                continue;
            };
            for &nb in &node.adjacent {
                if !children.contains(&nb) && !gathered.contains(&nb) {
                    gathered.push(nb);
                }
            }
        }
        for &nb in &gathered {
            if let Some(n) = self.node_mut(nb) {
                n.adjacent.retain(|v| !children.contains(v));
                n.adjacent.push(parent);
            }
        }
        for &child in &children {
            if let Some(node) = self.node_mut(child) {
                // A hole until its delay has passed: no live list names it any more.
                *node = QuadNode::default();
                self.free.push(FreedNode {
                    node: child,
                    after: now.saturating_add(REUSE_DELAY),
                });
            }
        }
        if let Some(p) = self.node_mut(parent) {
            p.children = [0; 4];
            p.sector = sector;
            p.adjacent.clear();
            for &nb in &gathered {
                p.adjacent.push(nb);
            }
        }
    }

    fn node_mut(&mut self, index: u32) -> Option<&mut QuadNode> {
        self.nodes.get_mut(usize::try_from(index).ok()?)
    }

    /// A tree from a stored node table and its freed nodes (a save's, PATH-01-14) for a map of
    /// `side` cells. `None` when the table is not usable: no root over the whole map, a child,
    /// parent or neighbour index outside the table, a child that is not half its parent's size
    /// (which also keeps the descent finite), or a freed number that is not a hole or is listed
    /// twice.
    pub fn from_nodes(nodes: Vec<QuadNode>, free: Vec<FreedNode>, side: u16) -> Option<QuadTree> {
        let count = nodes.len();
        let inside = |i: u32| usize::try_from(i).is_ok_and(|i| i < count);
        if nodes.first().is_none_or(|root| root.size != side) {
            return None;
        }
        for node in &nodes {
            if !inside(node.parent) || !node.adjacent.iter().all(|&a| inside(a)) {
                return None;
            }
            for &child in node.children.iter().filter(|c| **c != 0) {
                let halves = nodes
                    .get(usize::try_from(child).ok()?)
                    .is_some_and(|c| c.size != 0 && c.size == node.size / 2);
                if !halves {
                    return None;
                }
            }
        }
        let mut listed = std::collections::BTreeSet::new();
        for entry in &free {
            let hole = usize::try_from(entry.node)
                .ok()
                .and_then(|i| nodes.get(i))
                .is_some_and(|n| n.size == 0);
            if !hole || !listed.insert(entry.node) {
                return None;
            }
        }
        Some(QuadTree { nodes, free })
    }

    pub fn nodes(&self) -> &[QuadNode] {
        &self.nodes
    }

    pub fn node(&self, index: u32) -> Option<&QuadNode> {
        self.nodes.get(usize::try_from(index).ok()?)
    }

    /// Cut node `parent` into four children of side `child_size` and relink the neighbours.
    ///
    /// The result is the tree the engine's pass builds: the children in the order top-left,
    /// top-right, bottom-left, bottom-right, the parent's list replaced by the children each
    /// neighbour touches, appended after the entries it keeps. A neighbour is read once (its
    /// block and the list it gets back are the same cache line, and every read of it is a miss
    /// in a 5 MB node array - the split is where a Sharrowdale rebuild spends its time).
    /// The children take freed numbers whose delay has passed (`after < now`), in the freed
    /// list's order, child by child; the rest are appended (0x00724BD0).
    fn split(&mut self, parent: u32, child_size: u16, now: u32) {
        let Some(index) = usize::try_from(parent).ok() else {
            return;
        };
        // The parent keeps its place and loses its list: what is left of it is the children's
        // (taken, not cloned - a spilled list would be an allocation per split).
        let Some((px, py, parent_adjacent)) = self.nodes.get_mut(index).map(|p| {
            let (x, y) = (p.x, p.y);
            (x, y, std::mem::take(&mut p.adjacent))
        }) else {
            return;
        };
        let mut ids = [0u32; 4];
        let mut ready = self.free.iter().filter(|f| f.after < now).map(|f| f.node);
        let mut next = self.nodes.len() as u32;
        for slot in &mut ids {
            *slot = ready.next().unwrap_or_else(|| {
                next += 1;
                next - 1
            });
        }
        if !self.free.is_empty() {
            self.free.retain(|f| !ids.contains(&f.node));
        }
        // Centres of the four children: (left, upper), (right, upper), (left, lower), (right, lower).
        let offsets: [(i32, i32); 4] = if child_size == 1 {
            [(-1, 0), (0, 0), (-1, -1), (0, -1)]
        } else {
            let q = i32::from(child_size / 2);
            [(-q, q), (q, q), (-q, -q), (q, -q)]
        };
        // Every child's block once, for the neighbour test below (it used to be recomputed for
        // each neighbour and child pair, two node reads each).
        let mut blocks: [(i32, i32, i32, i32); 4] = [(0, 0, 0, 0); 4];
        for (k, (dx, dy)) in offsets.iter().enumerate() {
            let x = (i32::from(px) + dx).clamp(0, 0xFFFF) as u16;
            let y = (i32::from(py) + dy).clamp(0, 0xFFFF) as u16;
            // The three siblings, in creation order, packed inline (a child is created with no
            // spill and nothing else, so the list needs no push).
            let mut adjacent = Adjacent {
                inline: [0; Adjacent::INLINE],
                len: 3,
                more: Vec::new(),
            };
            let mut at = 0usize;
            for (j, id) in ids.iter().enumerate() {
                if j == k {
                    continue;
                }
                if let Some(slot) = adjacent.inline.get_mut(at) {
                    *slot = *id;
                    at += 1;
                }
            }
            let node = QuadNode {
                parent,
                size: child_size,
                x,
                y,
                sector: 1,
                children: [0; 4],
                adjacent,
            };
            let id = ids.get(k).copied().unwrap_or(0);
            match self.node_mut(id) {
                Some(hole) => *hole = node,
                // Appended numbers are handed out in the children's order.
                None => self.nodes.push(node),
            }
            if let Some(slot) = blocks.get_mut(k) {
                *slot = block_of(child_size, x, y);
            }
        }
        if let Some(n) = self.nodes.get_mut(index) {
            n.children = ids;
            n.adjacent.clear();
        }
        // Rewire the parent's neighbours: drop the parent, add every child they touch (appended).
        // A child's id is new, so a neighbour's list cannot hold it yet; a neighbour is in the
        // parent's list once, so no child is pushed a neighbour twice.
        for nb in parent_adjacent.iter().copied() {
            let Some(nb_index) = usize::try_from(nb).ok() else {
                continue;
            };
            // The neighbour is read once: its block and the list the children go into are the
            // same cache line.
            let mut hits: [u32; 4] = [0; 4];
            let mut count = 0usize;
            {
                let Some(n) = self.nodes.get_mut(nb_index) else {
                    continue;
                };
                let nb_block = n.block();
                // Which children `nb` touches, in the children's order: usually one or two.
                for (&c, block) in ids.iter().zip(&blocks) {
                    if !touching(nb_block, *block) {
                        continue;
                    }
                    if let Some(slot) = hits.get_mut(count) {
                        *slot = c;
                        count += 1;
                    }
                }
                n.adjacent.remove(parent);
                for &c in hits.get(..count).unwrap_or_default() {
                    n.adjacent.push(c);
                }
            }
            for &c in hits.get(..count).unwrap_or_default() {
                if let Some(child) = self.nodes.get_mut(c as usize) {
                    child.adjacent.push(nb);
                }
            }
        }
    }

    /// The leaf that holds `cell` (0x00721DD0).
    pub fn leaf_at(&self, cell: Cell) -> Option<u32> {
        let mut at = 0u32;
        loop {
            let node = self.node(at)?;
            if !node.contains(cell) {
                return None;
            }
            if node.is_leaf() {
                return Some(at);
            }
            at = node
                .children
                .iter()
                .copied()
                .find(|&c| self.node(c).is_some_and(|n| n.contains(cell)))?;
        }
    }

    /// The node A* from the leaf of `start` to the leaf of `goal` (0x007225C0): the leaves to
    /// pass, both ends included. `None` when both lie in one leaf, in different sectors, or no
    /// route exists.
    ///
    /// The search's own rules are the engine's (PATH-01-T3): the distance estimate is the cell
    /// count of 0x006C9920, which is ten times smaller than a step's cost, so the search runs
    /// close to Dijkstra and must. What is ours (simstep16) is only the storage: the reached nodes
    /// live in a dense table kept on the thread instead of a hash map, because a whole army
    /// ordered across the map runs 150 of these searches in one tick. The pop order is untouched,
    /// so every route is the same one.
    pub fn route(&self, start: Cell, goal: Cell) -> Option<Vec<u32>> {
        let s = self.leaf_at(start)?;
        let e = self.leaf_at(goal)?;
        if s == e || self.node(s)?.sector != self.node(e)?.sector {
            return None;
        }
        SEEN.with(|cell| {
            let mut slot = cell.borrow_mut();
            let seen = slot.get_or_insert_with(|| Seen::new(self.nodes.len()));
            if seen.nodes.len() != self.nodes.len() {
                *seen = Seen::new(self.nodes.len());
            }
            seen.begin();
            let mut heap = HEAP.with(|h| h.borrow_mut().take()).unwrap_or_default();
            heap.clear();
            let route = self.search(goal, s, e, seen, &mut heap);
            HEAP.with(|h| *h.borrow_mut() = Some(heap));
            route
        })
    }

    /// The A* loop of [`QuadTree::route`] over the kept reached-node table and open heap.
    fn search(
        &self,
        goal: Cell,
        s: u32,
        e: u32,
        seen: &mut Seen,
        heap: &mut Vec<Entry>,
    ) -> Option<Vec<u32>> {
        let goal_h = |n: &QuadNode| node_heuristic(n.x, n.y, goal);
        let start_node = self.node(s)?;
        let first = Entry {
            node: s,
            parent: 0,
            g: u32::from(start_node.size),
            f: goal_h(start_node) + u32::from(start_node.size),
        };
        seen.insert(s, first.parent, first.g);
        heap.push(first);
        while !heap.is_empty() {
            let cur = pop_heap(heap);
            let cur_node = self.node(cur.node)?;
            for &nid in &cur_node.adjacent {
                let nb = self.node(nid)?;
                if nb.sector != cur_node.sector {
                    continue;
                }
                // Entering a node costs its size; a corner contact costs a little more.
                let mut g = cur.g + u32::from(nb.size) * STEP_COST;
                let reach = u32::from(cur_node.size / 2).max(u32::from(nb.size / 2));
                if u32::from(cur_node.x.abs_diff(nb.x)) > reach
                    && u32::from(cur_node.y.abs_diff(nb.y)) > reach
                {
                    g += (u32::from(nb.size) * 130) >> 5;
                }
                let entry = Entry {
                    node: nid,
                    parent: cur.node,
                    g,
                    f: g + goal_h(nb),
                };
                match seen.get(nid) {
                    // The old entry's `f` was its `g` plus the same estimate: comparing the two
                    // costs is the same test, and keeps the table to one entry a node.
                    Some(old) if old.g <= g => {}
                    Some(_) => {
                        decrease_key(heap, entry);
                        seen.insert(nid, entry.parent, entry.g);
                    }
                    None => {
                        push_heap(heap, entry);
                        seen.insert(nid, entry.parent, entry.g);
                    }
                }
                if nid == e {
                    return self.unwind(seen, s, e);
                }
            }
        }
        None
    }

    /// Follow the stored parents back from the goal leaf (0x007212C0).
    fn unwind(&self, seen: &Seen, start: u32, goal: u32) -> Option<Vec<u32>> {
        let mut route = Vec::new();
        let mut at = goal;
        while at != start {
            route.push(at);
            at = seen.get(at)?.parent;
            if route.len() > self.nodes.len() {
                return None;
            }
        }
        route.push(start);
        route.reverse();
        Some(route)
    }
}

/// The reached nodes of one route search (ours, simstep16): one entry a node under a search
/// stamp, kept on the thread. The map's tree has tens of thousands of leaves and a whole army
/// plans in one tick, so the per-node hash lookup and the wider entry were the search's largest
/// cost; the entry holds only what the loop reads again (where the node came from and its cost).
#[derive(Clone, Copy, Default)]
struct Reached {
    /// The search stamp the node was last reached in (0 never is).
    stamp: u32,
    parent: u32,
    g: u32,
}

#[derive(Default)]
struct Seen {
    nodes: Vec<Reached>,
    stamp: u32,
}

thread_local! {
    /// The route search's reached-node table and open heap, for the next search.
    static SEEN: std::cell::RefCell<Option<Seen>> = const { std::cell::RefCell::new(None) };
    static HEAP: std::cell::RefCell<Option<Vec<Entry>>> = const { std::cell::RefCell::new(None) };
}

impl Seen {
    fn new(nodes: usize) -> Seen {
        Seen {
            nodes: vec![Reached::default(); nodes],
            stamp: 0,
        }
    }

    /// Start a search: the next stamp, with the table cleared when it wraps (0 is no search's).
    fn begin(&mut self) {
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            for node in &mut self.nodes {
                node.stamp = 0;
            }
            self.stamp = 1;
        }
    }

    fn get(&self, node: u32) -> Option<Reached> {
        let i = usize::try_from(node).ok()?;
        let entry = self.nodes.get(i)?;
        (entry.stamp == self.stamp).then_some(*entry)
    }

    fn insert(&mut self, node: u32, parent: u32, g: u32) {
        let Ok(i) = usize::try_from(node) else {
            return;
        };
        let stamp = self.stamp;
        if let Some(slot) = self.nodes.get_mut(i) {
            *slot = Reached { stamp, parent, g };
        }
    }
}

/// An open-set entry: the node, where it was reached from and its costs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Entry {
    node: u32,
    parent: u32,
    g: u32,
    f: u32,
}

/// Distance estimate from a node centre to the goal cell: the longer axis plus 13/32 of the
/// shorter, in 16 bits.
fn node_heuristic(x: u16, y: u16, goal: Cell) -> u32 {
    let dx = u32::from(x.abs_diff(goal.x));
    let dy = u32::from(y.abs_diff(goal.y));
    let (long, short) = if dx < dy { (dy, dx) } else { (dx, dy) };
    (long + ((short * 13) >> 5)) & 0xFFFF
}

/// The engine's binary heap on `f` (smallest first); ties keep the parent on top.
fn push_heap(heap: &mut Vec<Entry>, value: Entry) {
    heap.push(value);
    let at = heap.len() - 1;
    sift_up(heap, at, value);
}

fn sift_up(heap: &mut [Entry], mut hole: usize, value: Entry) {
    while hole > 0 {
        let parent = (hole - 1) / 2;
        let Some(p) = heap.get(parent).copied() else {
            break;
        };
        if p.f <= value.f {
            break;
        }
        if let Some(slot) = heap.get_mut(hole) {
            *slot = p;
        }
        hole = parent;
    }
    if let Some(slot) = heap.get_mut(hole) {
        *slot = value;
    }
}

/// Take the smallest entry. The last entry is sifted down from the root, preferring the right
/// child on equal `f`.
fn pop_heap(heap: &mut Vec<Entry>) -> Entry {
    let Some(top) = heap.first().copied() else {
        return Entry {
            node: 0,
            parent: 0,
            g: 0,
            f: 0,
        };
    };
    let Some(last) = heap.pop() else {
        return top;
    };
    let len = heap.len();
    if len == 0 {
        return top;
    }
    let limit = (len as i64 - 1) / 2;
    let f_at = |heap: &[Entry], i: usize| heap.get(i).map_or(u32::MAX, |e| e.f);
    let mut hole = 0usize;
    while (hole as i64) < limit {
        let right = 2 * hole + 2;
        let left = 2 * hole + 1;
        let child = if f_at(heap, right) <= f_at(heap, left) {
            right
        } else {
            left
        };
        if let Some(c) = heap.get(child).copied() {
            if let Some(slot) = heap.get_mut(hole) {
                *slot = c;
            }
        }
        hole = child;
    }
    if hole as i64 == limit && len.is_multiple_of(2) {
        if let Some(c) = heap.get(len - 1).copied() {
            if let Some(slot) = heap.get_mut(hole) {
                *slot = c;
            }
        }
        hole = len - 1;
    }
    sift_up(heap, hole, last);
    top
}

/// Replace the queued entry of the same node by a cheaper one and sift it up.
fn decrease_key(heap: &mut [Entry], value: Entry) {
    let Some(at) = heap.iter().position(|e| e.node == value.node) else {
        return;
    };
    sift_up(heap, at, value);
}

/// The blocks [`uniform`] answered for, kept between two rebuilds of a map's tree
/// (placestutter20).
///
/// A change of blocking (a building placed or gone, an object changed) lies in one rectangle
/// of the map, so every block that does not touch it answers the same as it did, and the map is
/// not read again for it. Only blocks `MEMO_MIN` cells a side and larger are kept: a small
/// block's scan is cheaper than a lookup, and those are most of the leaves.
///
/// A cache is only ever read by key; nothing iterates it for output, so it cannot change the
/// tree, the routes or the sim's order.
#[derive(Clone, Debug, Default)]
pub struct UniformCache {
    /// One dense table a block level, `MEMO_MIN << L` a side: the blocks of a level tile the map
    /// in the tree's own order, so a block's slot is `y / size * cols + x / size` - a read, not
    /// the `BTreeMap` walk a rebuild did 50-80 thousand times (perf23). `None` is a block not
    /// read since the load or since a change forgot it.
    levels: Vec<Level>,
    /// The map size the answers were made for; another grid starts over.
    side: u16,
    /// How many answers are kept (the tests read it).
    kept: usize,
}

/// One level of [`UniformCache`]: its block side, a table row's length and the answers.
#[derive(Clone, Debug)]
struct Level {
    size: u16,
    cols: usize,
    answers: Vec<Option<(u16, bool)>>,
}

/// The smallest side a block is kept at: below it a scan is cheaper than a lookup.
const MEMO_MIN: u16 = 8;

impl UniformCache {
    /// How many block answers are kept (the tests read it).
    pub fn len(&self) -> usize {
        self.kept
    }

    pub fn is_empty(&self) -> bool {
        self.kept == 0
    }

    /// Start the tables for a map of `side` cells.
    fn reset(&mut self, side: u16) {
        self.side = side;
        self.kept = 0;
        self.levels.clear();
        let mut size = MEMO_MIN;
        while size <= side {
            let cols = usize::from(side.div_ceil(size));
            self.levels.push(Level {
                size,
                cols,
                answers: vec![None; cols.saturating_mul(cols)],
            });
            let Some(next) = size.checked_mul(2) else {
                break;
            };
            size = next;
        }
    }

    /// The level and the slot of a block: `None` for a block of a level the map does not have,
    /// or one not aligned to its level (a map side that is no power of two), which is answered
    /// fresh every time.
    fn slot(&self, size: u16, x: u16, y: u16) -> Option<(usize, usize)> {
        if size < MEMO_MIN || !size.is_power_of_two() {
            return None;
        }
        let level = usize::try_from(size.trailing_zeros())
            .ok()?
            .checked_sub(3)?;
        let half = size / 2;
        let (x0, y0) = (x.checked_sub(half)?, y.checked_sub(half)?);
        if x0 % size != 0 || y0 % size != 0 {
            return None;
        }
        let table = self.levels.get(level)?;
        let (col, row) = (usize::from(x0 / size), usize::from(y0 / size));
        (col < table.cols && row < table.cols).then_some((level, row * table.cols + col))
    }

    /// The answer for `node`'s block: this cache's, or a fresh [`uniform`], kept.
    fn answer(&mut self, grid: &MapGrid, node: &QuadNode) -> (u16, bool) {
        if self.side != grid.size() {
            // The first answer of a map (or another map's grid) starts the table.
            self.reset(grid.size());
        }
        let Some((level, slot)) = self.slot(node.size, node.x, node.y) else {
            return uniform(grid, node);
        };
        if let Some(Some(answer)) = self
            .levels
            .get(level)
            .and_then(|t| t.answers.get(slot))
            .copied()
        {
            return answer;
        }
        let answer = uniform(grid, node);
        if let Some(cell) = self
            .levels
            .get_mut(level)
            .and_then(|t| t.answers.get_mut(slot))
        {
            if cell.is_none() {
                *cell = Some(answer);
                self.kept += 1;
            }
        }
        answer
    }

    /// Forget the blocks whose answer cells in `changed` can alter: the block itself and the
    /// ring of cells [`uniform`] reads one step outside it. `changed` must already hold the
    /// whole rectangle whose cells differ from the build the answers came from.
    fn invalidate(&mut self, grid: &MapGrid, changed: (Cell, Cell)) {
        self.invalidate_region(grid.size(), changed);
    }

    /// [`UniformCache::invalidate`] for a grid that changed without a rebuild (a save's cells,
    /// a script's object): the answers for `changed` are stale even where the paths did not move.
    pub fn invalidate_region(&mut self, side: u16, changed: (Cell, Cell)) {
        if self.side != side {
            self.reset(side);
        }
        let (lo, hi) = changed;
        // The block and the ring `uniform` reads (the bounds the `BTreeMap` walk cleared).
        let (c0x, c1x) = (
            i32::from(lo.x).saturating_sub(1),
            i32::from(hi.x).saturating_add(1),
        );
        let (c0y, c1y) = (
            i32::from(lo.y).saturating_sub(1),
            i32::from(hi.y).saturating_add(1),
        );
        for level in 0..self.levels.len() {
            let Some(table) = self.levels.get(level) else {
                continue;
            };
            let size = i32::from(table.size);
            let half = size / 2;
            // A block's centre is `index * size + half`: the blocks whose centre lies in the
            // rectangle, as the walk over the old keys took them.
            let i0 = (c0x - half - 1).div_euclid(size);
            let i1 = (c1x + half).div_euclid(size);
            let j0 = (c0y - half - 1).div_euclid(size);
            let j1 = (c1y + half).div_euclid(size);
            let last = i32::try_from(table.cols).unwrap_or(0) - 1;
            let rows = j0.max(0)..=j1.min(last);
            let cols = i0.max(0)..=i1.min(last);
            let mut forgotten = 0usize;
            if let Some(table) = self.levels.get_mut(level) {
                for row in rows {
                    for col in cols.clone() {
                        let slot = usize::try_from(row.saturating_mul(table.cols as i32) + col)
                            .unwrap_or(0);
                        if let Some(cell) = table.answers.get_mut(slot) {
                            if cell.take().is_some() {
                                forgotten += 1;
                            }
                        }
                    }
                }
            }
            self.kept = self.kept.saturating_sub(forgotten);
        }
    }
}

/// The sector of a node's block and whether it may be split further (0x007230E0).
///
/// A block is uniform when every walkable cell in it has one sector and its blocked cells are few
/// and isolated: fewer than `size` of them, none in a corner, and none on the border with a
/// blocked neighbour. When the centre cell has no sector the first sector found in the block
/// is the reference; a block with no sector at all is a dead leaf (sector 0, not splittable).
fn uniform(grid: &MapGrid, node: &QuadNode) -> (u16, bool) {
    let sector_at = |x: i32, y: i32| -> u16 {
        match (u16::try_from(x), u16::try_from(y)) {
            (Ok(x), Ok(y)) => grid.sector(Cell::new(x, y)),
            _ => 0,
        }
    };
    let open = |x: i32, y: i32| -> bool {
        match (u16::try_from(x), u16::try_from(y)) {
            (Ok(x), Ok(y)) => grid.passable(Cell::new(x, y)),
            _ => false,
        }
    };
    let (cx, cy) = (i32::from(node.x), i32::from(node.y));
    let size = i32::from(node.size);
    let h = size / 2;
    let mut reference = sector_at(cx, cy);
    if reference == 0 {
        let mut found = 0;
        if size != 1 {
            'search: for y in cy - h..cy + h {
                for x in cx - h..cx + h {
                    let s = sector_at(x, y);
                    if s != 0 {
                        found = s;
                        break 'search;
                    }
                }
            }
        }
        if found == 0 {
            return (0, false);
        }
        reference = found;
    }
    let (left, right) = (cx - h, cx - 1 + h);
    let (top, bottom) = (cy - h, cy - 1 + h);
    let mut blocked = 0;
    for y in top..=bottom {
        for x in left..=right {
            let s = sector_at(x, y);
            if s != 0 && s != reference {
                return (0, true);
            }
            if !open(x, y) {
                blocked += 1;
                let corner = (y == top || y == bottom) && (x == left || x == right);
                if corner {
                    return (0, true);
                }
                let border = y == top || y == bottom || x == left || x == right;
                if border {
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            if (dx != 0 || dy != 0) && !open(x + dx, y + dy) {
                                return (0, true);
                            }
                        }
                    }
                }
            }
            if size - 1 < blocked {
                return (0, true);
            }
        }
    }
    (reference, true)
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
    fn open_ground_is_cut_into_coarse_leaves_that_touch_all_round() {
        let tree = QuadTree::build(&MapGrid::flat(128));
        let leaves: Vec<&QuadNode> = tree.nodes().iter().filter(|n| n.is_leaf()).collect();
        assert_eq!(leaves.len(), 16, "4 x 4 squares of 32");
        assert!(leaves.iter().all(|n| n.size == 32 && n.sector != 0));
        // A corner square touches three others, an inner one eight.
        let corner = tree.leaf_at(Cell::new(1, 1)).unwrap();
        assert_eq!(tree.node(corner).unwrap().adjacent.len(), 3);
        let inner = tree.leaf_at(Cell::new(40, 40)).unwrap();
        assert_eq!(tree.node(inner).unwrap().adjacent.len(), 8);
    }

    #[test]
    fn a_route_runs_from_the_start_leaf_to_the_goal_leaf() {
        let tree = QuadTree::build(&MapGrid::flat(128));
        let (a, b) = (Cell::new(2, 2), Cell::new(125, 125));
        let route = tree.route(a, b).unwrap();
        assert_eq!(route.first().copied(), tree.leaf_at(a));
        assert_eq!(route.last().copied(), tree.leaf_at(b));
        // Leaves of 32 touching at corners: a diagonal crossing of the 4 x 4 grid is four leaves.
        assert!(route.len() >= 4);
        assert_eq!(tree.route(a, Cell::new(3, 3)), None, "one leaf holds both");
    }

    #[test]
    fn a_kept_reached_table_routes_like_a_fresh_one_across_stamps_and_the_wrap() {
        let tree = QuadTree::build(&MapGrid::flat(128));
        let (a, b) = (
            (Cell::new(2, 2), Cell::new(125, 125)),
            (Cell::new(60, 4), Cell::new(4, 120)),
        );
        let run = |s: Cell, g: Cell| tree.route(s, g);
        // On a fresh thread, every search starts from its own table.
        let fresh = std::thread::scope(|sc| {
            sc.spawn(|| {
                let first = run(a.0, a.1);
                SEEN.with(|s| *s.borrow_mut() = None);
                (first, run(b.0, b.1))
            })
            .join()
            .unwrap()
        });
        assert_eq!(run(a.0, a.1), fresh.0);
        assert_eq!(run(b.0, b.1), fresh.1);
        assert_eq!(run(a.0, a.1), fresh.0);
        // The stamp wraps: the table is cleared, not misread.
        SEEN.with(|s| {
            if let Some(seen) = s.borrow_mut().as_mut() {
                seen.stamp = u32::MAX;
            }
        });
        assert_eq!(run(b.0, b.1), fresh.1);
        assert_eq!(run(a.0, a.1), fresh.0);
    }

    #[test]
    fn the_heap_pops_in_order_of_f() {
        let mut heap = Vec::new();
        for (i, f) in [9u32, 3, 7, 3, 1, 8, 5].into_iter().enumerate() {
            push_heap(
                &mut heap,
                Entry {
                    node: i as u32,
                    parent: 0,
                    g: 0,
                    f,
                },
            );
        }
        let mut out = Vec::new();
        while !heap.is_empty() {
            out.push(pop_heap(&mut heap).f);
        }
        assert_eq!(out, vec![1, 3, 3, 5, 7, 8, 9]);
    }

    /// perf23: dropping the parent from a neighbour's list leaves the list `retain` left (the
    /// packing and the tail an equality compares included), for every list length either side of
    /// the inline part and every entry.
    #[test]
    fn remove_leaves_the_list_retain_leaves() {
        for len in 0..=12usize {
            let values: Vec<u32> = (0..len as u32).map(|i| i * 3 + 1).collect();
            let mut list = Adjacent::default();
            for &v in &values {
                list.push(v);
            }
            for &value in &values {
                let mut removed = list.clone();
                removed.remove(value);
                let mut kept = list.clone();
                kept.retain(|v| *v != value);
                assert_eq!(removed, kept, "len {len}: remove {value}");
            }
            let mut untouched = list.clone();
            untouched.remove(9999);
            assert_eq!(untouched, list, "len {len}: a value that is not there");
        }
    }
    /// 0x007230E0 (round 2 rest239): the border-neighbour test scans all eight neighbours of
    /// a blocked border cell, including the west cell (x-1, y). With only the west neighbour
    /// blocked the 32 x 32 block is not uniform and splits; with that one cell alone blocked
    /// the block stays uniform.
    #[test]
    fn a_blocked_border_cell_splits_its_block_when_its_west_neighbour_is_blocked_too() {
        let mut grid = MapGrid::flat(64);
        grid.or_flags(Cell::new(32, 16), crate::map::cell_flags::BLOCKED);
        let tree = QuadTree::build(&grid);
        let leaf = tree.leaf_at(Cell::new(40, 16)).unwrap();
        assert_eq!(
            tree.node(leaf).unwrap().size,
            32,
            "a lone blocked border cell with open neighbours is uniform"
        );
        grid.or_flags(Cell::new(31, 16), crate::map::cell_flags::BLOCKED);
        let tree = QuadTree::build(&grid);
        let leaf = tree.leaf_at(Cell::new(40, 16)).unwrap();
        assert!(
            tree.node(leaf).unwrap().size < 32,
            "the block splits when the west neighbour of the blocked border cell is blocked"
        );
    }
}
