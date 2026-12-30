// SPDX-License-Identifier: GPL-3.0-or-later
//! Object and building footprints on the world grid (MAP-01-06 step 5, MAP-01-07).
//!
//! A footprint is a 61 x 61 cell mask centred on the anchor cell, rasterised from the outline
//! polygons in `GameData.cff` (objects: chunk 2057, buildings: chunk 2030 with the rotation centre
//! from chunk 2029), rotated by the placement angle in whole degrees. The map places its objects
//! first (chunks `0x1D`, `0x23`, `0x1E`, `0x14`, in that order) and its buildings after them (chunk
//! `0x0B`); each one marks its cells on the grid.

use std::collections::BTreeMap;

use sf_data::Database;
use sf_map::MapDocument;

use crate::figure::Cell;
use crate::map::{cell_flags as cf, MapGrid};

/// Cells per side of a footprint mask.
pub const MASK_SIDE: usize = 61;
/// Offset of the anchor inside the mask.
const HALF: i32 = 30;
/// Outlines per object or building type.
const OUTLINES: usize = 5;
/// One cell in the 16.16 fixed point the rasteriser works in.
const ONE: i32 = 1 << 16;

/// Footprint mask bits (MAP-01-07).
pub mod mask_bits {
    /// Inside an outline.
    pub const SOLID: u8 = 0x01;
    /// Buildings: next to a solid cell (or the anchor).
    pub const FIELD: u8 = 0x02;
    /// Inside an apron outline.
    pub const APRON: u8 = 0x10;
}

use mask_bits as mb;

/// `sin(a) * 1000` for whole degrees `0..=90`, as the engine's table holds it (0x00BC81F0). The
/// values are truncated, not rounded (`sin 30` is 499).
const SIN_1000: [i16; 91] = [
    0, 17, 34, 52, 69, 87, 104, 121, 139, 156, 173, 190, 207, 224, 241, 258, 275, 292, 309, 325,
    342, 358, 374, 390, 406, 422, 438, 453, 469, 484, 499, 515, 529, 544, 559, 573, 587, 601, 615,
    629, 642, 656, 669, 681, 694, 707, 719, 731, 743, 754, 766, 777, 788, 798, 809, 819, 829, 838,
    848, 857, 866, 874, 882, 891, 898, 906, 913, 920, 927, 933, 939, 945, 951, 956, 961, 965, 970,
    974, 978, 981, 984, 987, 990, 992, 994, 996, 997, 998, 999, 999, 1000,
];

fn table(i: u16) -> i32 {
    SIN_1000.get(usize::from(i)).map_or(0, |&v| i32::from(v))
}

/// Integer sine of a whole-degree angle, times 1000 (0x006BC510). 360 and above give 0.
pub fn sin_1000(deg: u16) -> i32 {
    match deg {
        0..=90 => table(deg),
        91..=180 => table(180 - deg),
        181..=270 => -table(deg - 180),
        271..=359 => -table(360 - deg),
        _ => 0,
    }
}

/// Integer cosine of a whole-degree angle, times 1000 (0x006BBEE0). 360 and above give 0.
pub fn cos_1000(deg: u16) -> i32 {
    match deg {
        0..=90 => table(90 - deg),
        91..=180 => -table(deg - 90),
        181..=270 => -table(270 - deg),
        271..=359 => table(deg - 270),
        _ => 0,
    }
}

/// A database outline coordinate (1/140 cell) in 16.16 cell units (MAP-01-04).
fn to_fixed(v: i16) -> i32 {
    let v = i32::from(v);
    v * ONE / 140 + v / 32769
}

/// Rotate a 16.16 point by a whole-degree angle; each product is divided on its own, as the
/// engine does.
fn rotate(p: (i32, i32), deg: u16) -> (i32, i32) {
    let (s, c) = (sin_1000(deg), cos_1000(deg));
    let x = c.wrapping_mul(p.0) / 1000 - s.wrapping_mul(p.1) / 1000;
    let y = c.wrapping_mul(p.1) / 1000 + s.wrapping_mul(p.0) / 1000;
    (x, y)
}

/// The 61 x 61 footprint mask. Index `(dx + 30) * 61 + (dy + 30)` for the cell at
/// `anchor + (dx, dy)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    bits: Vec<u8>,
}

impl Default for Mask {
    fn default() -> Self {
        Mask {
            bits: vec![0; MASK_SIDE * MASK_SIDE],
        }
    }
}

impl Mask {
    fn slot(dx: i32, dy: i32) -> Option<usize> {
        let (i, j) = (
            usize::try_from(dx + HALF).ok()?,
            usize::try_from(dy + HALF).ok()?,
        );
        (i < MASK_SIDE && j < MASK_SIDE).then_some(i * MASK_SIDE + j)
    }

    /// The bits at the cell `anchor + (dx, dy)`; 0 outside the mask.
    pub fn get(&self, dx: i32, dy: i32) -> u8 {
        Self::slot(dx, dy)
            .and_then(|i| self.bits.get(i).copied())
            .unwrap_or(0)
    }

    fn or(&mut self, dx: i32, dy: i32, bits: u8) {
        if let Some(b) = Self::slot(dx, dy).and_then(|i| self.bits.get_mut(i)) {
            *b |= bits;
        }
    }

    /// Every non-empty mask cell as `(dx, dy, bits)`, `dx` outer and `dy` inner (the engine's
    /// order).
    pub fn cells(&self) -> impl Iterator<Item = (i32, i32, u8)> + '_ {
        (-HALF..=HALF).flat_map(move |dx| {
            (-HALF..=HALF).filter_map(move |dy| {
                let b = self.get(dx, dy);
                (b != 0).then_some((dx, dy, b))
            })
        })
    }

    /// The slot cells of a special object (bindstone, monument) as offsets from its anchor, in
    /// the engine's list order (0x006B8140 over the raster 0x006B8250, SAVE-01 `0x33`): a cell
    /// outside the solid outline with a solid 4-neighbour is on the ring; the ring is thinned in
    /// grid order (`dx` outer, `dy` inner), a cell kept when none of its 4-neighbours was kept;
    /// the list runs `dx` from +30 down to -29 and `dy` upwards. A figure approaching the
    /// object goes to one of these (0x006BBC60).
    pub fn slot_offsets(&self) -> Vec<(i32, i32)> {
        let solid = |dx: i32, dy: i32| self.get(dx, dy) & mb::SOLID != 0;
        let near = |f: &dyn Fn(i32, i32) -> bool, dx: i32, dy: i32| {
            f(dx + 1, dy) || f(dx - 1, dy) || f(dx, dy + 1) || f(dx, dy - 1)
        };
        let mut kept = vec![false; MASK_SIDE * MASK_SIDE];
        for (dx, dy) in Self::offsets() {
            let is_kept = |x: i32, y: i32| {
                Self::slot(x, y).is_some_and(|i| kept.get(i).copied().unwrap_or(false))
            };
            let keep = !solid(dx, dy) && near(&solid, dx, dy) && !near(&is_kept, dx, dy);
            if let Some(k) = Self::slot(dx, dy).and_then(|i| kept.get_mut(i)) {
                *k = keep;
            }
        }
        let mut out = Vec::new();
        for dx in (1 - HALF..=HALF).rev() {
            for dy in -HALF..=HALF {
                if Self::slot(dx, dy).is_some_and(|i| kept.get(i).copied().unwrap_or(false)) {
                    out.push((dx, dy));
                }
            }
        }
        out
    }

    /// The entry cells of a building as offsets from its anchor, with their side byte, in the
    /// engine's list order (0x006D7380 over the raster 0x006D74A0): the field ring outside the
    /// solid outline, thinned in grid order (a cell is kept when none of its 4-neighbours was
    /// kept; the anchor never is), listed with `dx` from +30 down to -29 and `dy` upwards. The
    /// side byte says which neighbour is solid: 0 east (`dx + 1`) or none, 2 `dy - 1`, 4
    /// `dx - 1`, 6 `dy + 1`, tested in that order.
    pub fn building_entries(&self) -> Vec<(i32, i32, u8)> {
        let solid = |dx: i32, dy: i32| self.get(dx, dy) & mb::SOLID != 0;
        let near = |f: &dyn Fn(i32, i32) -> bool, dx: i32, dy: i32| {
            f(dx + 1, dy) || f(dx - 1, dy) || f(dx, dy + 1) || f(dx, dy - 1)
        };
        let mut kept = vec![false; MASK_SIDE * MASK_SIDE];
        for (dx, dy) in Self::offsets() {
            let is_kept = |x: i32, y: i32| {
                Self::slot(x, y).is_some_and(|i| kept.get(i).copied().unwrap_or(false))
            };
            let keep = (dx, dy) != (0, 0)
                && !solid(dx, dy)
                && near(&solid, dx, dy)
                && !near(&is_kept, dx, dy);
            if let Some(k) = Self::slot(dx, dy).and_then(|i| kept.get_mut(i)) {
                *k = keep;
            }
        }
        let mut out = Vec::new();
        for dx in (1 - HALF..=HALF).rev() {
            for dy in -HALF..=HALF {
                if !Self::slot(dx, dy).is_some_and(|i| kept.get(i).copied().unwrap_or(false)) {
                    continue;
                }
                let side = if solid(dx + 1, dy) {
                    0
                } else if solid(dx, dy - 1) {
                    2
                } else if solid(dx - 1, dy) {
                    4
                } else if solid(dx, dy + 1) {
                    6
                } else {
                    0
                };
                out.push((dx, dy, side));
            }
        }
        out
    }

    /// Every offset the mask covers, `dx` outer.
    fn offsets() -> impl Iterator<Item = (i32, i32)> {
        (-HALF..=HALF).flat_map(|dx| (-HALF..=HALF).map(move |dy| (dx, dy)))
    }

    pub fn is_empty(&self) -> bool {
        self.bits.iter().all(|&b| b == 0)
    }
}

/// Per-row crossing lists of the scanline fill: row `r` (cell `dy = r - 30`) holds the 16.16 `x`
/// of every polygon edge that crosses `y = dy`.
struct Crossings {
    rows: Vec<Vec<i32>>,
}

impl Crossings {
    fn new() -> Self {
        Crossings {
            rows: vec![Vec::new(); MASK_SIDE],
        }
    }

    /// Add the crossings of the edge `a`-`b`: every whole row `y` with `lo < y <= hi`, where `lo`
    /// and `hi` are the edge's lower and upper `y`; horizontal edges add nothing. The crossing's
    /// `x` is interpolated from the lower end in 8-bit steps (0x006B8250).
    fn add_edge(&mut self, a: (i32, i32), b: (i32, i32)) {
        let (lo, hi) = if a.1 < b.1 { (a, b) } else { (b, a) };
        let first = lo.1.div_euclid(ONE) + 1;
        let last = hi.1.div_euclid(ONE);
        if first > last {
            return;
        }
        let dy = hi.1.wrapping_sub(lo.1) / 256;
        let dx = hi.0.wrapping_sub(lo.0) / 256;
        let mut num = last.wrapping_mul(ONE).wrapping_sub(lo.1).wrapping_mul(256);
        let mut row = last;
        while row >= first {
            // The engine divides without a check; an edge spanning a row is never this short.
            let t = num.checked_div(dy).unwrap_or(0);
            num = num.wrapping_sub(ONE * 256);
            let x = (t / 256).wrapping_mul(dx).wrapping_add(lo.0);
            if let Some(list) = usize::try_from(row + HALF)
                .ok()
                .and_then(|r| self.rows.get_mut(r))
            {
                list.push(x);
            }
            row -= 1;
        }
    }

    /// Add every edge of a closed polygon.
    fn add_polygon(&mut self, points: &[(i32, i32)]) {
        let Some(&first) = points.first() else {
            return;
        };
        for (i, &p) in points.iter().enumerate() {
            let next = points.get(i + 1).copied().unwrap_or(first);
            self.add_edge(p, next);
        }
    }

    fn sort(&mut self) {
        for row in &mut self.rows {
            row.sort_unstable();
        }
    }

    fn count(&self, row: usize) -> usize {
        self.rows.get(row).map_or(0, Vec::len)
    }

    /// Even-odd fill of row `row` into `mask`: columns `ceil(x0) ..= floor(x1)` for each pair of
    /// crossings.
    fn fill_row(&self, row: usize, mask: &mut Mask, bits: u8) {
        let Some(list) = self.rows.get(row) else {
            return;
        };
        let dy = i32::try_from(row).unwrap_or(0) - HALF;
        for &[x0, x1] in list.as_chunks::<2>().0 {
            let start = x0.div_euclid(ONE) + i32::from(x0.rem_euclid(ONE) != 0);
            let end = x1.div_euclid(ONE);
            for dx in start..=end {
                mask.or(dx, dy, bits);
            }
        }
    }
}

/// What the object table (chunk 2050) and the outline table (chunk 2057) say about one object type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectShape {
    /// Chunk 2050 `Flags`: bit 0 blocks the anchor cell, bit 1 flattens the footprint.
    pub flags: u8,
    /// Chunk 2050 `OutlineCount`: non-zero means the outlines are rasterised.
    pub outline_count: u8,
    /// Chunk 2050 `Height` (record offset 50): how far the object rises above the ground where
    /// it blocks its anchor, for the line of sight (0x0066CA20 in 0x0075083D, AI-01-21).
    pub height: u16,
    /// The outlines by index (2057 `OutlineID - 1`), in 16.16 cell units; `None` = no record.
    pub outlines: [Option<Vec<(i32, i32)>>; OUTLINES],
    /// Some outline record had kind (`bCastShadow`) 1: every outline is also an apron outline.
    pub apron: bool,
    /// The type has outline records at all.
    pub has_outlines: bool,
}

impl ObjectShape {
    pub fn blocks_anchor(&self) -> bool {
        self.flags & 1 != 0
    }
    pub fn flattens(&self) -> bool {
        self.flags & 2 != 0
    }

    /// `ObjectOutlineIsValid` (0x0066CD70): every outline present has at least 3 points.
    fn outlines_valid(&self) -> bool {
        self.has_outlines
            && self
                .outlines
                .iter()
                .all(|o| o.as_ref().is_none_or(|p| p.len() > 2))
    }

    /// The rasterised mask at `angle` degrees (0x006B8250): solid bit from all outlines, apron bit
    /// from the same outlines when the type has an apron. The outlines stop at the first missing
    /// index.
    pub fn mask(&self, angle: u16) -> Mask {
        let mut mask = Mask::default();
        if !self.outlines_valid() {
            return mask;
        }
        let mut solid = Crossings::new();
        let mut apron = Crossings::new();
        for outline in &self.outlines {
            let Some(points) = outline else { break };
            if points.is_empty() {
                break;
            }
            let rotated: Vec<(i32, i32)> = points.iter().map(|&p| rotate(p, angle)).collect();
            solid.add_polygon(&rotated);
            if self.apron {
                apron.add_polygon(&rotated);
            }
        }
        solid.sort();
        apron.sort();
        for row in 0..MASK_SIDE {
            if solid.count(row) > 1 {
                solid.fill_row(row, &mut mask, mb::SOLID);
            }
        }
        for row in 0..MASK_SIDE {
            // The engine fills an apron row only where the solid row has crossings.
            if solid.count(row) != 0 && apron.count(row) > 1 {
                apron.fill_row(row, &mut mask, mb::APRON);
            }
        }
        mask
    }
}

/// What chunks 2029 and 2030 say about one building type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildingShape {
    /// The rotation centre (2029 `CenterOfRotationX/Y`) in 16.16 cell units.
    pub origin: (i32, i32),
    /// The outlines by index (2030 `OutlineID - 1`), in 16.16 cell units.
    pub outlines: [Vec<(i32, i32)>; OUTLINES],
    /// Per outline: it is also an apron outline (2030 kind byte non-zero).
    pub apron: [bool; OUTLINES],
    /// The **last** outline record read had at least 3 points (0x00669590).
    pub valid: bool,
}

impl BuildingShape {
    /// Where the building's mesh origin lies from its anchor, in cells: the outlines are in the
    /// mesh's own ground plan and the anchor is their rotation centre (the mask is the points
    /// minus the origin, turned), so the outline point (0, 0) sits at `anchor + turn(-origin)`.
    /// RTS-01-18: drawing the mesh on the anchor put it 2.5 cells off its footprint (the
    /// woodcutter's hut, origin (0, -2.5)).
    pub fn mesh_offset(&self, angle: u16) -> (f32, f32) {
        let (x, y) = rotate(
            (self.origin.0.wrapping_neg(), self.origin.1.wrapping_neg()),
            angle,
        );
        (x as f32 / 65536.0, y as f32 / 65536.0)
    }

    /// The rasterised mask at `angle` degrees (0x006D74A0): points minus the origin, rotated;
    /// solid bit from all outlines, apron bit from the apron outlines, the anchor marked, then the
    /// field bit on every non-solid cell 4-adjacent to a solid one.
    pub fn mask(&self, angle: u16) -> Mask {
        let mut mask = Mask::default();
        let mut solid = Crossings::new();
        let mut apron = Crossings::new();
        for (points, &is_apron) in self.outlines.iter().zip(&self.apron) {
            let rotated: Vec<(i32, i32)> = points
                .iter()
                .map(|&(x, y)| {
                    rotate(
                        (x.wrapping_sub(self.origin.0), y.wrapping_sub(self.origin.1)),
                        angle,
                    )
                })
                .collect();
            solid.add_polygon(&rotated);
            if is_apron {
                apron.add_polygon(&rotated);
            }
        }
        solid.sort();
        apron.sort();
        // The anchor is always part of the field (mask byte |= 0x0A; bit 3 is internal).
        mask.or(0, 0, mb::FIELD);
        for row in 0..MASK_SIDE {
            if solid.count(row) > 1 {
                solid.fill_row(row, &mut mask, mb::SOLID);
            }
            if apron.count(row) > 1 {
                apron.fill_row(row, &mut mask, mb::APRON);
            }
        }
        let mut field = Vec::new();
        for (dx, dy) in Mask::offsets() {
            if mask.get(dx, dy) & mb::SOLID != 0 {
                continue;
            }
            let next_to_solid = [(1, 0), (0, 1), (-1, 0), (0, -1)]
                .iter()
                .any(|&(ox, oy)| mask.get(dx + ox, dy + oy) & mb::SOLID != 0);
            if next_to_solid {
                field.push((dx, dy));
            }
        }
        for (dx, dy) in field {
            mask.or(dx, dy, mb::FIELD);
        }
        mask
    }
}

/// The footprint data of every object and building type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FootprintCatalog {
    pub objects: BTreeMap<u16, ObjectShape>,
    pub buildings: BTreeMap<u8, BuildingShape>,
}

impl FootprintCatalog {
    /// Read chunks 2050, 2057, 2029 and 2030 the way the engine's loaders do (0x0066A920,
    /// 0x00669590). Missing tables give an empty catalogue.
    pub fn from_database(db: &Database) -> Self {
        let mut objects: BTreeMap<u16, ObjectShape> = BTreeMap::new();
        if let Some(t) = db.table(2050) {
            for r in t.iter() {
                let Some(id) = r.u16("ObjectID") else {
                    continue;
                };
                let shape = objects.entry(id).or_default();
                shape.flags = r.u8("Flags").unwrap_or(0);
                shape.outline_count = r.u8("OutlineCount").unwrap_or(0);
                shape.height = r.u16("Height").unwrap_or(0);
            }
        }
        if let Some(t) = db.table(2057) {
            for r in t.iter() {
                let (Some(id), Some(outline), Some(kind)) =
                    (r.u16("ObjectID"), r.u8("OutlineID"), r.u8("bCastShadow"))
                else {
                    continue;
                };
                let points = r.points();
                // Outline ids are 1-based; 0 wraps to 255 and is dropped, like any index >= 5.
                let index = usize::from(outline.wrapping_sub(1));
                if index >= OUTLINES {
                    continue;
                }
                let shape = objects.entry(id).or_default();
                shape.has_outlines = true;
                if let Some(slot) = shape.outlines.get_mut(index) {
                    // 0x0066A920: a repeated (ObjectID, OutlineID - 1) key resets the stored
                    // points (`puVar3[1] = *puVar3`) before the new record's points are appended,
                    // so the later row replaces the earlier outline rather than adding to it.
                    let slot = slot.get_or_insert_with(Vec::new);
                    slot.clear();
                    slot.extend(points.iter().map(|&(x, y)| (to_fixed(x), to_fixed(y))));
                }
                if kind == 1 {
                    shape.apron = true;
                }
            }
        }
        let mut buildings: BTreeMap<u8, BuildingShape> = BTreeMap::new();
        if let Some(t) = db.table(2029) {
            for r in t.iter() {
                let Some(id) = r.u16("BuildingID") else {
                    continue;
                };
                // The engine keys buildings by the low byte.
                let shape = buildings.entry(id.to_le_bytes()[0]).or_default();
                shape.origin = (
                    to_fixed(r.i16("CenterOfRotationX").unwrap_or(0)),
                    to_fixed(r.i16("CenterOfRotationY").unwrap_or(0)),
                );
            }
        }
        if let Some(t) = db.table(2030) {
            for r in t.iter() {
                let (Some(id), Some(outline), Some(kind)) =
                    (r.u16("BuildingID"), r.u8("OutlineID"), r.u8("bCastShadow"))
                else {
                    continue;
                };
                let points = r.points();
                let shape = buildings.entry(id.to_le_bytes()[0]).or_default();
                let index = usize::from(outline.wrapping_sub(1));
                if let Some(slot) = shape.outlines.get_mut(index) {
                    *slot = points
                        .iter()
                        .map(|&(x, y)| (to_fixed(x), to_fixed(y)))
                        .collect();
                }
                if let Some(a) = shape.apron.get_mut(index) {
                    *a = kind != 0;
                }
                shape.valid = points.len() >= 3;
            }
        }
        FootprintCatalog { objects, buildings }
    }
}

/// Whether the map's `0x1D` loader places an object of this type (0x006BC980, chunk v6; the
/// older versions dispatch alike but are not modelled separately). The small types `0x01..=0x7F`
/// are placed only under a loader flag that the campaign load leaves off: measured on Greyfell,
/// where the 1,714 other `0x1D` records plus 3 portals and 4 specials give exactly the engine's
/// 1,721 Object anchors, and the 3,785 records of types `0x41`/`0x42` add none.
pub fn world_object_placed(t: u16) -> bool {
    let in_range = |lo: u16, len: u16| t.wrapping_sub(lo) < len;
    let generic = (in_range(0x300, 0x100) || in_range(0x780, 0x100) || in_range(0x980, 0x680))
        && t != 0x30A
        && t != 0xB2B
        && t != 0x301
        && !(0x303..=0x309).contains(&t)
        && !in_range(0x580, 0x80)
        && !in_range(0x500, 0x80);
    in_range(0x200, 0x100)
        || in_range(0x100, 0x100)
        || generic
        || in_range(0x500, 0x100)
        || in_range(0x80, 0x80)
        || in_range(0x600, 0x180)
}

/// The special objects chunk `0x1E` places.
pub fn special_placed(t: u16) -> bool {
    crate::rts::objects::special_kind(t)
}

fn grid_cell(grid: &MapGrid, x: i32, y: i32) -> Option<Cell> {
    let size = i32::from(grid.size());
    if (0..size).contains(&x) && (0..size).contains(&y) {
        Some(Cell::new(u16::try_from(x).ok()?, u16::try_from(y).ok()?))
    } else {
        None
    }
}

/// Mean height over the given cells, each counted as often as it appears.
fn mean_height(grid: &MapGrid, cells: &[Cell]) -> Option<u16> {
    let n = u32::try_from(cells.len()).ok().filter(|&n| n > 0)?;
    let sum: u32 = cells.iter().map(|&c| u32::from(grid.height(c))).sum();
    u16::try_from(sum / n).ok()
}

/// Add one object (0x006C0260): nothing if the anchor already holds an object; a blocking-point
/// type blocks the anchor; an outline type blocks its solid cells (and sets bit 3), marks its
/// apron, and flattens the solid cells to their mean height when the type says so. The anchor
/// gets the Object bit.
pub(crate) fn add_object(
    grid: &mut MapGrid,
    catalog: &FootprintCatalog,
    anchor: Cell,
    kind: u16,
    angle: u16,
) {
    if kind == 0 || grid.flags(anchor) & cf::OBJECT != 0 {
        return;
    }
    if let Some(shape) = catalog.objects.get(&kind) {
        if shape.blocks_anchor() {
            grid.or_flags(anchor, cf::BLOCKED);
            grid.set_object_top(anchor, shape.height);
        } else if shape.outline_count != 0 {
            let mask = shape.mask(angle);
            let mut solid = Vec::new();
            for (dx, dy, bits) in mask.cells() {
                let Some(cell) =
                    grid_cell(grid, i32::from(anchor.x) + dx, i32::from(anchor.y) + dy)
                else {
                    continue;
                };
                if bits & mb::SOLID != 0 {
                    grid.or_flags(cell, cf::BLOCKED | cf::BIT3);
                    solid.push(cell);
                }
                if bits & mb::APRON != 0 {
                    grid.or_flags(cell, cf::APRON);
                }
            }
            if shape.flattens() {
                if let Some(h) = mean_height(grid, &solid) {
                    for &cell in &solid {
                        grid.set_height(cell, h);
                    }
                }
            }
        }
    }
    grid.or_flags(anchor, cf::OBJECT);
}

impl crate::World {
    /// The cells a map object of `kind` at `cell`, `angle` **draws on the ground**: the solid
    /// cells of its outline (chunk 2050 `OutlineCount` and 2057's outlines, rasterised by
    /// [`ObjectShape::mask`]), or the anchor cell alone for a type that blocks its anchor or has
    /// no outline (MAP-01-07). This is the footprint the renderer darkens (RENDER-01-02x), so a
    /// click that lands on the object's drawn model needs no radius of ours (INPUT-01-31).
    pub fn object_cells(&self, kind: u16, cell: Cell, angle: u16) -> Vec<Cell> {
        let Some(shape) = self
            .rts
            .footprints
            .as_ref()
            .and_then(|c| c.objects.get(&kind))
            .filter(|s| s.outline_count != 0 && !s.blocks_anchor())
        else {
            return vec![cell];
        };
        let mut out = Vec::new();
        for (dx, dy, bits) in shape.mask(angle).cells() {
            if bits & mb::SOLID == 0 {
                continue;
            }
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(cell.x) + dx),
                u16::try_from(i32::from(cell.y) + dy),
            ) else {
                continue;
            };
            out.push(Cell::new(x, y));
        }
        if out.is_empty() {
            out.push(cell);
        }
        out
    }

    /// Chunk 2050 `Height` of an object type: how far its model rises above the ground (the line
    /// of sight reads it, 0x0066CA20 in 0x0075083D, AI-01-21). 0 without a row.
    pub fn object_shape_height(&self, kind: u16) -> f32 {
        self.rts
            .footprints
            .as_ref()
            .and_then(|c| c.objects.get(&kind))
            .map_or(0.0, |s| f32::from(s.height))
    }
}

/// One entry cell of a building (the 7-byte entries of the record's vector at `+0x1D`, RACE-01-10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryCell {
    pub cell: Cell,
    /// Which side of the cell the building lies on (0, 2, 4, 6).
    pub side: u8,
    /// The claim on the entry: the claiming figure's slot, 0 when free (the entry's `u16` at +5).
    /// Filled by `World::building_entry_cells`; stale claims already read as 0.
    pub occupant: u16,
}

/// The entry cells the engine lists for a building placed at `anchor` (0x006D7380 at placement):
/// see [`Mask::building_entries`]. An invalid type has none; cells off the grid are dropped.
pub(crate) fn entry_cells(
    grid: &MapGrid,
    catalog: &FootprintCatalog,
    anchor: Cell,
    kind: u8,
    angle: u16,
) -> Vec<EntryCell> {
    let Some(shape) = catalog.buildings.get(&kind).filter(|s| s.valid) else {
        return Vec::new();
    };
    shape
        .mask(angle)
        .building_entries()
        .into_iter()
        .filter_map(|(dx, dy, side)| {
            grid_cell(grid, i32::from(anchor.x) + dx, i32::from(anchor.y) + dy).map(|cell| {
                EntryCell {
                    cell,
                    side,
                    occupant: 0,
                }
            })
        })
        .collect()
}

/// Add one building (0x006D6A80 / 0x006D6FB0): an invalid type places nothing; otherwise solid
/// cells get Blocked and BuildingField, field cells BuildingField, apron cells the apron bit, all
/// field and solid cells are flattened to their mean height, and the anchor gets the Building bit.
pub(crate) fn add_building(
    grid: &mut MapGrid,
    catalog: &FootprintCatalog,
    anchor: Cell,
    kind: u8,
    angle: u16,
) {
    let Some(shape) = catalog.buildings.get(&kind).filter(|s| s.valid) else {
        return;
    };
    let mask = shape.mask(angle);
    let mut weighed = Vec::new();
    let mut flattened = Vec::new();
    for (dx, dy, bits) in mask.cells() {
        let Some(cell) = grid_cell(grid, i32::from(anchor.x) + dx, i32::from(anchor.y) + dy) else {
            continue;
        };
        if bits & mb::SOLID != 0 {
            grid.or_flags(cell, cf::BLOCKED | cf::BUILDING_FIELD);
            weighed.push(cell);
        }
        if bits & mb::FIELD != 0 {
            grid.or_flags(cell, cf::BUILDING_FIELD);
            weighed.push(cell);
        }
        if bits & mb::APRON != 0 {
            grid.or_flags(cell, cf::APRON);
        }
        if bits & (mb::SOLID | mb::FIELD) != 0 {
            flattened.push(cell);
        }
    }
    if let Some(h) = mean_height(grid, &weighed) {
        for &cell in &flattened {
            grid.set_height(cell, h);
        }
    }
    grid.or_flags(anchor, cf::BUILDING);
}

/// Clear one building's footprint again (the teardown 0x006DAA30 -> 0x006DB260): the anchor's
/// Building bit goes and every cell of the footprint clears Blocked and BuildingField. The
/// **apron bit** (`0x2000`, mask bit 4) goes too: 0x006DB260 touches a mask cell only while it
/// still carries BuildingField (the flag word's bit 1), and on such a cell it applies the mask's
/// bits - solid and field clear BuildingField (the solid one unblocked through 0x007502E0), the
/// apron bit clears `0x2000`. `cells` are the footprint's solid and field cells the add stamped,
/// which are exactly the cells that carry that flag. Heights stay flattened (the engine flattens
/// and never raises again).
pub(crate) fn remove_building(grid: &mut MapGrid, anchor: Cell, cells: &[Cell]) {
    for &cell in cells {
        if cell == anchor {
            continue;
        }
        if grid.flags(cell) & cf::BUILDING_FIELD == 0 {
            continue;
        }
        grid.and_flags(cell, !(cf::BLOCKED | cf::BUILDING_FIELD | cf::APRON));
    }
    grid.and_flags(
        anchor,
        !(cf::BLOCKED | cf::BUILDING_FIELD | cf::BUILDING | cf::APRON),
    );
}

fn le_u16(p: &[u8], at: usize) -> Option<u16> {
    let b = p.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
}

/// Place everything the map places at load (MAP-01-06 step 5): the `0x1D` world objects, the
/// `0x23` portals (object `0x30A`), the `0x1E` special objects, the `0x14` resource objects, then
/// the `0x0B` buildings.
pub(crate) fn place_from_map(grid: &mut MapGrid, doc: &MapDocument, catalog: &FootprintCatalog) {
    for o in &doc.views.world_objects {
        if world_object_placed(o.object_type) {
            add_object(
                grid,
                catalog,
                Cell::new(o.id_low, o.id_high),
                o.object_type,
                o.pos,
            );
        }
    }
    for p in &doc.views.portals {
        let cell = Cell::new(p.cell.x(), p.cell.y());
        add_object(grid, catalog, cell, 0x30A, p.x);
    }
    for s in &doc.views.specials {
        if special_placed(s.object_id()) {
            add_object(
                grid,
                catalog,
                Cell::new(s.id_low, s.id_high),
                s.object_id(),
                s.x,
            );
        }
    }
    // Chunk 0x14: the count is `len / 8` but each record reads five words.
    for chunk in doc.chunks_with(0x14) {
        let p = &chunk.payload;
        for i in 0..p.len() / 8 {
            let at = i * 10;
            let (Some(x), Some(y), Some(kind), Some(angle), Some(_)) = (
                le_u16(p, at),
                le_u16(p, at + 2),
                le_u16(p, at + 4),
                le_u16(p, at + 6),
                le_u16(p, at + 8),
            ) else {
                break;
            };
            if kind.wrapping_sub(0x500) < 0x100 {
                add_object(grid, catalog, Cell::new(x, y), kind, angle);
            }
        }
    }
    // Chunk 0x0B: the map's buildings, read by the one reader the world's table uses
    // (0x006DA6E0: version 3, else 2, else 1; whole records only).
    for b in crate::buildings::map_buildings(doc).buildings {
        add_building(grid, catalog, b.cell, b.kind, b.angle);
    }
}

/// The cells an object of `kind` at `anchor` facing `angle` covers with a flag bit, exactly as
/// [`add_object`] stamps them: the anchor for a shape that blocks by anchor, the outline's solid
/// and apron cells otherwise. The change path clears these before the new kind is stamped.
pub(crate) fn covered_cells(
    grid: &MapGrid,
    catalog: &FootprintCatalog,
    anchor: Cell,
    kind: u16,
    angle: u16,
) -> Vec<(Cell, u16)> {
    let mut out = Vec::new();
    if kind == 0 {
        return out;
    }
    let Some(shape) = catalog.objects.get(&kind) else {
        return out;
    };
    if shape.blocks_anchor() {
        out.push((anchor, cf::BLOCKED));
    } else if shape.outline_count != 0 {
        for (dx, dy, bits) in shape.mask(angle).cells() {
            let Some(cell) = grid_cell(grid, i32::from(anchor.x) + dx, i32::from(anchor.y) + dy)
            else {
                continue;
            };
            if bits & mb::SOLID != 0 {
                out.push((cell, cf::BLOCKED | cf::BIT3));
            }
            if bits & mb::APRON != 0 {
                out.push((cell, cf::APRON));
            }
        }
    }
    out
}

/// Clear one object's footprint (the object manager's own bookkeeping around 0x006C0260): the
/// shape's cells lose the bits [`add_object`] gave them unless another object's footprint still
/// covers the cell, the anchor loses its Object bit and, for an anchor-blocking shape, its
/// recorded height. `others` are the cells the table's remaining objects cover.
pub(crate) fn remove_object(
    grid: &mut MapGrid,
    catalog: &FootprintCatalog,
    anchor: Cell,
    kind: u16,
    angle: u16,
    others: &std::collections::BTreeSet<Cell>,
) {
    for (cell, bits) in covered_cells(grid, catalog, anchor, kind, angle) {
        if !others.contains(&cell) {
            grid.clear_flags(cell, bits);
        }
    }
    grid.clear_flags(anchor, cf::OBJECT);
    grid.remove_object_top(anchor);
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]
    use super::*;

    #[test]
    fn the_trig_table_extends_by_symmetry() {
        assert_eq!((sin_1000(0), cos_1000(0)), (0, 1000));
        assert_eq!((sin_1000(90), cos_1000(90)), (1000, 0));
        assert_eq!((sin_1000(180), cos_1000(180)), (0, -1000));
        assert_eq!((sin_1000(270), cos_1000(270)), (-1000, 0));
        assert_eq!(sin_1000(30), 499);
        assert_eq!(sin_1000(210), -499);
        assert_eq!((sin_1000(360), cos_1000(360)), (0, 0));
    }

    /// 0x006D7380: a building's entry cells are its thinned field ring in list order, each with the
    /// side byte of the first solid neighbour (east 0, `dy - 1` 2, `dx - 1` 4, `dy + 1` 6); the
    /// anchor is never one.
    #[test]
    fn the_entries_of_a_building_are_the_ring_with_sides_and_never_the_anchor() {
        let mut mask = Mask::default();
        for dx in -1..=1 {
            for dy in -1..=1 {
                mask.or(dx, dy, mb::SOLID);
            }
        }
        let entries = mask.building_entries();
        let cells: Vec<(i32, i32)> = entries.iter().map(|e| (e.0, e.1)).collect();
        assert_eq!(cells, mask.slot_offsets());
        assert_eq!(entries.first(), Some(&(2, -1, 4)));
        assert_eq!(entries.get(2), Some(&(1, -2, 6)));
        assert_eq!(entries.get(3), Some(&(1, 2, 2)));
        // The anchor beside the solid block is on the ring but is not listed.
        let mut beside = Mask::default();
        beside.or(1, 0, mb::SOLID);
        assert!(beside
            .building_entries()
            .iter()
            .all(|e| (e.0, e.1) != (0, 0)));
        assert!(beside.slot_offsets().contains(&(0, 0)));
    }

    #[test]
    fn the_slots_of_a_square_are_its_thinned_ring_in_list_order() {
        let mut mask = Mask::default();
        for dx in -1..=1 {
            for dy in -1..=1 {
                mask.or(dx, dy, mb::SOLID);
            }
        }
        // Ring: the 12 cells beside an edge (no corners); thinned dx-major, listed dx-down.
        assert_eq!(
            mask.slot_offsets(),
            [
                (2, -1),
                (2, 1),
                (1, -2),
                (1, 2),
                (-1, -2),
                (-1, 2),
                (-2, -1),
                (-2, 1)
            ]
        );
    }

    #[test]
    fn a_unit_square_fills_the_cells_inside_it() {
        // A 2.5-cell square around the anchor: x, y in [-1.25, 1.25].
        let q = ONE + ONE / 4;
        let shape = ObjectShape {
            outline_count: 1,
            outlines: [
                Some(vec![(-q, -q), (q, -q), (q, q), (-q, q)]),
                None,
                None,
                None,
                None,
            ],
            has_outlines: true,
            ..ObjectShape::default()
        };
        let mask = shape.mask(0);
        let solid: Vec<(i32, i32)> = mask.cells().map(|(x, y, _)| (x, y)).collect();
        let mut want = Vec::new();
        for x in -1..=1 {
            for y in -1..=1 {
                want.push((x, y));
            }
        }
        assert_eq!(solid, want);
    }

    /// MAP-01-07 / 0x006DB260: the teardown clears the footprint's apron bit (`0x2000`) together
    /// with Blocked and BuildingField. The engine touches a mask cell only while it carries
    /// BuildingField, and there applies the mask's bit 4 (`and 0xdfff`); ours is handed the
    /// footprint's solid and field cells, so the apron goes with them. Before, `remove_building`
    /// left every apron bit standing.
    #[test]
    fn a_removed_building_clears_its_apron() {
        let q = ONE + ONE / 4;
        let shape = BuildingShape {
            origin: (0, 0),
            outlines: [
                vec![(-q, -q), (q, -q), (q, q), (-q, q)],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            apron: [true, false, false, false, false],
            valid: true,
        };
        let mut catalog = FootprintCatalog::default();
        let mask = shape.mask(0);
        catalog.buildings.insert(4, shape);
        let mut grid = MapGrid::flat(64);
        let anchor = Cell::new(20, 20);
        add_building(&mut grid, &catalog, anchor, 4, 0);
        let covered: Vec<Cell> = mask
            .cells()
            .filter(|(_, _, b)| b & (mb::SOLID | mb::FIELD) != 0)
            .map(|(dx, dy, _)| Cell::new((20 + dx) as u16, (20 + dy) as u16))
            .collect();
        assert!(!covered.is_empty());
        assert!(
            covered.iter().any(|&c| grid.flags(c) & cf::APRON != 0),
            "the apron outline rides the solid cells"
        );
        assert!(covered.iter().any(|&c| grid.flags(c) & cf::BLOCKED != 0));

        remove_building(&mut grid, anchor, &covered);

        for c in covered {
            assert_eq!(
                grid.flags(c) & (cf::APRON | cf::BUILDING_FIELD | cf::BLOCKED),
                0,
                "cell {c:?} keeps no footprint bit"
            );
        }
        assert_eq!(grid.flags(anchor) & cf::BUILDING, 0, "the anchor's own bit");
    }

    /// LOADER-SMALL / 0x0066A920: on a repeated `(ObjectID, OutlineID - 1)` row in chunk 2057
    /// the loader resets the stored points to empty before reading the new record's points; the
    /// later row replaces the earlier outline instead of adding its points to it.
    #[test]
    fn a_repeated_object_outline_row_replaces_the_earlier_points() {
        let hex = |points: &[(i16, i16)]| -> String {
            let mut bytes = Vec::new();
            for &(x, y) in points {
                bytes.extend_from_slice(&x.to_le_bytes());
                bytes.extend_from_slice(&y.to_le_bytes());
            }
            bytes.iter().map(|b| format!("{b:02x}")).collect()
        };
        let first = [(0i16, 0i16), (300, 0), (300, 300)];
        let second = [(-100i16, -100i16), (150, -50), (200, 250)];
        let dump = serde_json::json!({
            "header_x": 0,
            "header_y": 0,
            "chunks": {
                "2057": {
                    "record_size": 5,
                    "variant": 0,
                    "records": [
                        {"ObjectID": 7, "OutlineID": 1, "bCastShadow": 0, "Count": 3,
                         "Coords2D": hex(&first)},
                        {"ObjectID": 7, "OutlineID": 1, "bCastShadow": 1, "Count": 3,
                         "Coords2D": hex(&second)}
                    ]
                }
            }
        });
        let db = sf_data::from_dump(&dump).expect("the outline dump reloads");
        let catalog = FootprintCatalog::from_database(&db);
        let shape = catalog.objects.get(&7).expect("object 7");
        let want: Vec<(i32, i32)> = second
            .iter()
            .map(|&(x, y)| (to_fixed(x), to_fixed(y)))
            .collect();
        assert_eq!(shape.outlines[0].as_deref(), Some(want.as_slice()));
        assert!(shape.apron, "the second row's kind 1 sets the apron");
    }
}
