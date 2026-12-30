// SPDX-License-Identifier: GPL-3.0-or-later
//! The frame's cached pointer answers (ours, perf16).
//!
//! The hover mark, the tooltip, the context cursor and the marks overlay all ask the same
//! questions about the pointer every frame: what its ray meets (the select pick,
//! [`super::pickrule`]), which ground cell it lands on, and what the world holds there (a
//! building's footprint, a deposit). The answers depend only on the frame's world, camera and
//! pointer, so the first ask in a frame computes an answer and the rest of the frame reuses it
//! instead of walking every figure's silhouette and every building's footprint again.
//!
//! Two more tables are the same shortcut for work that is a pure function of data a frame does
//! not change: the cells a building kind covers at an angle ([`sf_game::World::building_cells`]
//! rasters the outline into a mask on every call) and the height of a building kind's drawn mesh
//! (a read of the scene's node labels and vertices, once for every kind in one pass). Both live
//! for the frame only (auditshell76, REPORT.md:399): the heights used to stay until the scene's
//! node count changed, which served a stale composition after a same-count replacement. A
//! question asked outside a drawn frame (a probe, a click between frames) is answered the long
//! way, as before.
//!
//! Behaviour: every cached value is what the uncached call returns for the same frame (the same
//! pick rule, the same footprint mask of the same kind and angle, the same first node's mesh).

use super::*;

/// One building kind's footprint at an angle: the cells it covers and the bounding box of their
/// offsets from the anchor cell.
pub(super) struct Footprint {
    pub(super) cells: Vec<(i32, i32, u8)>,
    /// `(min dx, max dx, min dy, max dy)` over [`Self::cells`].
    pub(super) bounds: (i32, i32, i32, i32),
}

impl Footprint {
    fn of(cells: Vec<(i32, i32, u8)>) -> Self {
        let (mut lo_x, mut hi_x, mut lo_y, mut hi_y) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
        for &(dx, dy, _) in &cells {
            lo_x = lo_x.min(dx);
            hi_x = hi_x.max(dx);
            lo_y = lo_y.min(dy);
            hi_y = hi_y.max(dy);
        }
        if cells.is_empty() {
            (lo_x, hi_x, lo_y, hi_y) = (0, 0, 0, 0);
        }
        Self {
            cells,
            bounds: (lo_x, hi_x, lo_y, hi_y),
        }
    }
}

/// The pointer pixel and viewport a cached answer belongs to.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Asked {
    at: (f32, f32),
    viewport: (u32, u32),
}

impl Asked {
    fn new(at: (f32, f32), viewport: (u32, u32)) -> Self {
        Self { at, viewport }
    }
}

/// One drawn frame's cached pointer answers. See the module note.
#[derive(Default)]
pub(super) struct FrameCache {
    /// Whether a drawn frame owns the store (opened after the frame's ticks, closed before the
    /// frame is handed to the window).
    active: bool,
    /// The select pick at the pointer: where it was asked and what it answered.
    pick: Option<(Asked, Option<pickrule::Picked>)>,
    /// Every body the ray at a pixel meets this frame ([`Game::pick_hits`]), so the click's own
    /// figure pick (an order, a cast) reuses the hover's walk instead of repeating it.
    hits: Option<(Asked, std::rc::Rc<Vec<pickrule::Hit>>)>,
    /// The vertices a model figure was posed with this frame, by slot: the pick asks the same
    /// pose the frame drew, and several picks at one pixel or two (the hover, the cast tool) pose
    /// it once ([`Game::posed_figure_hit`]).
    posed: BTreeMap<u16, std::rc::Rc<Vec<sf_render::scene::Vertex>>>,
    /// The terrain cell under the pointer.
    cell: Option<(Asked, Option<Cell>)>,
    /// The deposit on or next to a cell.
    resource: Option<(Cell, Option<u16>)>,
    /// The building whose footprint holds a cell.
    building: Option<(Cell, Option<u16>)>,
    /// A building kind's footprint cells at an angle, by (kind, angle).
    cells: BTreeMap<(u8, u16), std::rc::Rc<Footprint>>,
    /// Whether the building heights below were read this frame (they are dropped with
    /// the frame, [`FrameCache::clear`]).
    heights_ready: bool,
    /// The top of a building kind's drawn mesh, by kind (the first node of that kind, as
    /// [`Game::building_height`] reads it).
    heights: BTreeMap<u8, Option<f32>>,
    /// How many picks the store computed (a test holds the frame's one answer to it).
    #[cfg(test)]
    pub(super) computed: usize,
}

impl FrameCache {
    /// The drawn top of a building kind's mesh from this frame's table: `None` when the scene
    /// holds no mesh for the kind's first node.
    pub(super) fn height(&self, kind: u8) -> Option<f32> {
        self.heights.get(&kind).copied().flatten()
    }

    /// A drawn frame starts: the store is empty and answers are kept until [`Self::end`].
    pub(super) fn begin(&mut self) {
        self.clear();
        self.active = true;
    }

    /// The drawn frame ends: the store is dropped, so a question between frames never reads a
    /// previous frame's answer.
    pub(super) fn end(&mut self) {
        self.clear();
    }

    fn clear(&mut self) {
        self.active = false;
        self.pick = None;
        self.hits = None;
        self.posed.clear();
        self.cell = None;
        self.resource = None;
        self.building = None;
        self.cells.clear();
        // The heights go too (auditshell76, REPORT.md:399): keyed on the node count they
        // survived a same-count scene replacement between frames and served the previous
        // composition's heights. Refilling once per drawn frame, on the first ask, is one
        // pass over the node labels.
        self.heights.clear();
        self.heights_ready = false;
        #[cfg(test)]
        {
            self.computed = 0;
        }
    }
}

/// Keeps the frame caches open while a test scans many pixels of one unchanged world; closes
/// them when dropped ([`Game::pixel_scan_caches`]).
#[cfg(test)]
pub(crate) struct PixelScanCaches<'a>(&'a Game);

#[cfg(test)]
impl Drop for PixelScanCaches<'_> {
    fn drop(&mut self) {
        self.0.frame_caches.borrow_mut().end();
    }
}

#[cfg(test)]
impl Game {
    /// Open the frame caches for a scan of window pixels (testspeed28b). A drawn frame does this
    /// itself; a headless test that asks the pick rule for tens of thousands of pixels between
    /// two ticks used to redo every building's footprint raster and mesh-height search for each
    /// of them (about 2 ms a pixel, 234 s for one scan). The caches hold exactly what the
    /// uncached calls return for an unchanged world (see the module note), so a scan answers
    /// the same; the world must not tick while the guard lives.
    pub(crate) fn pixel_scan_caches(&self) -> PixelScanCaches<'_> {
        self.frame_caches.borrow_mut().begin();
        PixelScanCaches(self)
    }
}

impl Game {
    /// The pick this frame already took at this pixel and viewport: `Some` (which may hold
    /// `None`, a pick of nothing) when it was asked, `None` otherwise.
    pub(super) fn cached_pick(
        &self,
        at: (f32, f32),
        viewport: (u32, u32),
    ) -> Option<Option<pickrule::Picked>> {
        let store = self.frame_caches.borrow();
        if !store.active {
            return None;
        }
        match store.pick {
            Some((asked, pick)) if asked == Asked::new(at, viewport) => Some(pick),
            _ => None,
        }
    }

    /// Keep this frame's pick for the frame's other reads.
    pub(super) fn store_pick(
        &self,
        at: (f32, f32),
        viewport: (u32, u32),
        pick: Option<pickrule::Picked>,
    ) {
        let mut store = self.frame_caches.borrow_mut();
        if store.active {
            #[cfg(test)]
            {
                store.computed += 1;
            }
            store.pick = Some((Asked::new(at, viewport), pick));
        }
    }

    /// This frame's hits at a pixel and viewport, when they were walked already.
    pub(super) fn cached_hits(
        &self,
        at: (f32, f32),
        viewport: (u32, u32),
    ) -> Option<std::rc::Rc<Vec<pickrule::Hit>>> {
        let store = self.frame_caches.borrow();
        if !store.active {
            return None;
        }
        match &store.hits {
            Some((asked, hits)) if *asked == Asked::new(at, viewport) => {
                Some(std::rc::Rc::clone(hits))
            }
            _ => None,
        }
    }

    /// Keep this frame's hits for the frame's other asks at the same pixel.
    pub(super) fn store_hits(&self, at: (f32, f32), viewport: (u32, u32), hits: &[pickrule::Hit]) {
        let mut store = self.frame_caches.borrow_mut();
        if store.active {
            store.hits = Some((Asked::new(at, viewport), std::rc::Rc::new(hits.to_vec())));
        }
    }

    /// The posed vertices this frame already made for a figure.
    pub(super) fn cached_posed(
        &self,
        slot: u16,
    ) -> Option<std::rc::Rc<Vec<sf_render::scene::Vertex>>> {
        let store = self.frame_caches.borrow();
        if !store.active {
            return None;
        }
        store.posed.get(&slot).map(std::rc::Rc::clone)
    }

    /// Keep this frame's posed vertices for the figure's next pick.
    pub(super) fn store_posed(
        &self,
        slot: u16,
        vertices: &std::rc::Rc<Vec<sf_render::scene::Vertex>>,
    ) {
        let mut store = self.frame_caches.borrow_mut();
        if store.active {
            store.posed.insert(slot, std::rc::Rc::clone(vertices));
        }
    }

    /// The ground cell this frame already read under this pixel and viewport.
    pub(super) fn cached_cell(&self, at: (f32, f32), viewport: (u32, u32)) -> Option<Option<Cell>> {
        let store = self.frame_caches.borrow();
        if !store.active {
            return None;
        }
        match store.cell {
            Some((asked, cell)) if asked == Asked::new(at, viewport) => Some(cell),
            _ => None,
        }
    }

    /// Keep this frame's ground cell for the frame's other reads.
    pub(super) fn store_cell(&self, at: (f32, f32), viewport: (u32, u32), cell: Option<Cell>) {
        let mut store = self.frame_caches.borrow_mut();
        if store.active {
            store.cell = Some((Asked::new(at, viewport), cell));
        }
    }

    /// The deposit this frame already read for this cell.
    pub(super) fn cached_resource(&self, cell: Cell) -> Option<Option<u16>> {
        let store = self.frame_caches.borrow();
        if !store.active {
            return None;
        }
        match store.resource {
            Some((at, found)) if at == cell => Some(found),
            _ => None,
        }
    }

    /// Keep this frame's deposit for the cell's other reads.
    pub(super) fn store_resource(&self, cell: Cell, found: Option<u16>) {
        let mut store = self.frame_caches.borrow_mut();
        if store.active {
            store.resource = Some((cell, found));
        }
    }

    /// The building this frame already read for this cell's footprint.
    pub(super) fn cached_building_at(&self, cell: Cell) -> Option<Option<u16>> {
        let store = self.frame_caches.borrow();
        if !store.active {
            return None;
        }
        match store.building {
            Some((at, found)) if at == cell => Some(found),
            _ => None,
        }
    }

    /// Keep this frame's building for the cell's other reads.
    pub(super) fn store_building_at(&self, cell: Cell, found: Option<u16>) {
        let mut store = self.frame_caches.borrow_mut();
        if store.active {
            store.building = Some((cell, found));
        }
    }

    /// A building kind's footprint cells at an angle: [`sf_game::World::building_cells`]'s
    /// answer, rasterised once per frame and reused by every building of that kind and angle.
    pub(super) fn footprint_cells(&self, kind: u8, angle: u16) -> std::rc::Rc<Footprint> {
        {
            let store = self.frame_caches.borrow();
            if store.active {
                if let Some(cells) = store.cells.get(&(kind, angle)) {
                    return std::rc::Rc::clone(cells);
                }
            }
        }
        let cells = std::rc::Rc::new(Footprint::of(self.world.building_cells(kind, angle)));
        {
            let mut store = self.frame_caches.borrow_mut();
            if store.active {
                store
                    .cells
                    .insert((kind, angle), std::rc::Rc::clone(&cells));
            }
        }
        cells
    }

    /// This frame's building heights: every kind's first node in the scene, in one pass
    /// ([`building_heights`]). Read once per drawn frame, on the first ask, and dropped
    /// with the frame ([`FrameCache::clear`]) so a same-count scene change between
    /// frames is always seen (auditshell76, REPORT.md:399). `None` outside a drawn
    /// frame.
    pub(super) fn cached_building_heights(&self) -> Option<std::cell::Ref<'_, FrameCache>> {
        {
            let store = self.frame_caches.borrow();
            if !store.active {
                return None;
            }
            if store.heights_ready {
                drop(store);
                return Some(self.frame_caches.borrow());
            }
        }
        let heights = building_heights(self.live.scene.nodes.iter().map(|node| {
            (
                node.label.as_str(),
                self.live
                    .scene
                    .meshes
                    .get(node.mesh)
                    .map(|m| m.vertices.as_slice()),
            )
        }));
        let mut store = self.frame_caches.borrow_mut();
        if store.active {
            store.heights = heights;
            store.heights_ready = true;
        }
        drop(store);
        Some(self.frame_caches.borrow())
    }
}

/// The building heights of a scene: for every kind, the top vertex of the **first** node labelled
/// `building {kind} at ...` (the rule [`Game::building_height`] reads; the node's mesh is `None`
/// when the scene holds none for it). Decal and every other label are not a building.
pub(super) fn building_heights<'a>(
    nodes: impl Iterator<Item = (&'a str, Option<&'a [sf_render::scene::Vertex]>)>,
) -> BTreeMap<u8, Option<f32>> {
    let mut heights: BTreeMap<u8, Option<f32>> = BTreeMap::new();
    for (label, vertices) in nodes {
        let Some(kind) = building_label_kind(label) else {
            continue;
        };
        if heights.contains_key(&kind) {
            continue;
        }
        let top = vertices.map(|vertices| {
            vertices
                .iter()
                .map(|v| v.position[1])
                .fold(0.0f32, f32::max)
        });
        heights.insert(kind, top);
    }
    heights
}

/// The kind a `building {kind} at x,y` scene-node label names, without building the formatted
/// prefix [`Game::building_height`] used to search for (`None` for every other label, a decal's
/// included).
pub(super) fn building_label_kind(label: &str) -> Option<u8> {
    let rest = label.strip_prefix("building ")?;
    let (number, rest) = rest.split_once(' ')?;
    if !rest.starts_with("at ") {
        return None;
    }
    number.parse().ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use sf_render::scene::Vertex;

    fn mesh(heights: &[f32]) -> Vec<Vertex> {
        heights
            .iter()
            .map(|&y| Vertex {
                position: [0.0, y, 0.0],
                normal: [0.0, 1.0, 0.0],
                uv: [0.0, 0.0],
            })
            .collect()
    }

    #[test]
    fn a_building_label_names_its_kind_and_nothing_else_does() {
        assert_eq!(building_label_kind("building 12 at 40,51"), Some(12));
        assert_eq!(building_label_kind("building 0 at 1,2"), Some(0));
        assert_eq!(building_label_kind("building 255 at 1,2"), Some(255));
        assert_eq!(building_label_kind("building decal 12 at 40,51"), None);
        assert_eq!(building_label_kind("building 300 at 1,2"), None);
        assert_eq!(building_label_kind("building 12"), None);
        assert_eq!(building_label_kind("figure 12"), None);
        assert_eq!(building_label_kind(""), None);
    }

    /// The one-pass table holds what the per-kind search `building_height` used to make: for each
    /// kind the **first** node whose label starts with `building {kind} at `, and that node's
    /// mesh top (`None` when it draws no mesh).
    #[test]
    fn the_table_holds_the_first_node_of_each_kind_as_the_per_kind_search_finds_it() {
        let first = mesh(&[0.0, 3.5, 1.0]);
        let later = mesh(&[9.0]);
        let decal = mesh(&[99.0]);
        let nodes: [(&str, Option<&[Vertex]>); 6] = [
            ("building 12 at 40,51", Some(first.as_slice())),
            ("building 12 at 44,51", Some(later.as_slice())),
            ("building decal 12 at 40,51", Some(decal.as_slice())),
            ("building 7 at 1,2", None),
            ("building 7 at 3,4", Some(later.as_slice())),
            ("figure 3", Some(later.as_slice())),
        ];
        let table = building_heights(nodes.iter().copied());
        assert_eq!(table.len(), 2);
        assert_eq!(table.get(&12), Some(&Some(3.5)));
        assert_eq!(table.get(&7), Some(&None), "the first node has no mesh");
        // The old search, for every kind any label names.
        for kind in [0u8, 3, 7, 12] {
            let prefix = format!("building {kind} at ");
            let old = nodes
                .iter()
                .find(|(label, _)| label.starts_with(&prefix))
                .map(|(_, vertices)| {
                    vertices.map(|v| v.iter().map(|v| v.position[1]).fold(0.0f32, f32::max))
                });
            assert_eq!(table.get(&kind).copied(), old, "kind {kind}");
        }
    }

    /// auditshell76 (REPORT.md:399): the heights table must not survive the frame that
    /// filled it. A same-node-count scene change between frames (a building replaced in
    /// place) left `heights_at == Some(nodes)` true, so the next frame served the old
    /// composition's heights. Ending the frame drops the table; a height asked for in
    /// the next frame is refilled from that frame's scene.
    #[test]
    fn heights_do_not_survive_into_the_next_frame() {
        let mut store = FrameCache::default();
        store.begin();
        store.heights.insert(12, Some(3.5));
        assert_eq!(store.height(12), Some(3.5));
        store.end();
        assert_eq!(
            store.height(12),
            None,
            "stale heights were served after the frame ended"
        );
        store.begin();
        assert_eq!(
            store.height(12),
            None,
            "stale heights survived into the next frame"
        );
    }
}
