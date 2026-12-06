// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's water: the engine's flood from the water records (`SF2-RENDER-WATER`).
//!
//! Every record of chunk `1008` floods from its own start cell (`src: 0x008BE8E0 [decomp]`) over
//! the cells whose ground is at or below its level (`src: 0x008BE4F0 [decomp]`); the cells so
//! covered are the water bit of the map's flag grid (chunk `1000`, world `+0x150`,
//! `SF2-MAP-MATERIAL`, `src: 0x00802340 [decomp]`). This pass runs the same flood on an empty
//! grid, in record order, and draws what it covers. Over the 112 Gold maps it reproduces every
//! stored water body a record starts in, cell for cell (`tests/water.rs`).
//!
//! Stored water cells that no record's flood reaches are not drawn: no source names their level.
//! They are counted ([`WaterSummary::orphan`]).
//!
//! The surface is **flat at the record's `level`** (object `+0xc0`, [`sf2_map::Water::level`]).
//! No sea plane: SF2 has no implicit ocean, and `Ocean*` are ordinary records with their own
//! flood. The look is ours at M1 (one neutral translucent blue; the engine's name -> look table is
//! not located), and the material writes no depth, so the ground shows through.

use std::cmp::Ordering;
use std::collections::VecDeque;

use sf2_game::World;
use sf2_map::Water;
use sf_render::error::{err, ErrorKind, R};
use sf_render::scene::Blend;
use sf_render::{Mat4, Material, Mesh, Node, NodeKind, Scene, SubMeshRange, Vertex};

use crate::basis::Sf2Basis;

/// The flag bit a water flood sets on every cell it covers (`SF2-MAP-MATERIAL`, `FLAG_WATER`).
const WATER_BIT: u8 = 0x01;

/// The flag bit the flood refuses to enter (`SF2-MAP-MATERIAL`, `src: 0x008BE4F0 [decomp]`).
const NO_FLOOD_BIT: u8 = 0x08;

/// The factor the flood's driver turns a world position into grid units with: the engine's
/// single-precision `1 / 1.4` (`src: 0x008BE8E0 [decomp]`).
const CELLS_PER_UNIT: f32 = 0.714_285_73;

/// The first record version whose flood reads the cell's four corners
/// (`src: 0x008BE4F0 [decomp]`); the version byte's high bit turns that off again.
const FOUR_CORNER_VERSION: u8 = 3;

/// The floor of the stand-in look, as RGBA: a neutral blue at 0.55 opacity. **Ours**: the engine's
/// name-to-look table is not located (`target\sf2-effort\sf2terrainR\DESIGN.md`, probe 4), so every
/// region draws with this one, `LavaUnderhall` and `ex_Blood` included - no name is special-cased.
pub const STAND_IN_WATER: [f32; 4] = [0.16, 0.34, 0.45, 0.55];

/// One drawn water body: the cells one record's flood covers.
#[derive(Debug, Clone, PartialEq)]
pub struct WaterRegion {
    /// The surface height, world units: the record's level.
    pub level: f32,
    /// The index of the record in the map's water list.
    pub record: usize,
    /// The record's first stored name (`Lake1`, `Ocean1`, .), empty when it stores none.
    pub name: String,
    /// The covered cells, `(x, y)`, sorted by column then row.
    pub cells: Vec<(u16, u16)>,
}

/// What the water pass counted, for the scene note and the tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WaterSummary {
    /// Cells the records' floods cover.
    pub cells: usize,
    /// Records whose flood covers at least one cell.
    pub regions: usize,
    /// Cells that carry the stored water bit and that no record's flood covers; not drawn.
    pub orphan: usize,
    /// Cells that start no cell rectangle (the last row or column) and are not drawn.
    pub clipped: usize,
}

/// The water bodies of a map: what each record's flood covers on a dry grid, in record order.
///
/// `flags` is the flag byte per sample (only the bit that refuses water is read) and `heights`
/// the level-0 height, both row-major (`y * width + x`).
///
/// A flood starts at the record's [`start_cell`] and walks the four edge neighbours
/// (`src: 0x008BE4F0 [decomp]`). It enters a cell inside the map that is not yet covered (by this
/// record or an earlier one), does not carry the refusing bit, and whose ground is at or below the
/// record's level. The ground is the lowest of the cell's four corner samples (the far edge wraps,
/// as the engine's height query does) for versions 3 and up without the version byte's high bit,
/// and the cell's own sample otherwise. A record whose flood covers nothing makes no region.
///
/// # Errors
///
/// A grid of no cells, or a table shorter than `width * depth` samples.
pub fn regions(
    width: u16,
    depth: u16,
    flags: &[u8],
    heights: &[f32],
    waters: &[Water],
) -> R<Vec<WaterRegion>> {
    let columns = usize::from(width);
    let rows = usize::from(depth);
    let cells = columns
        .checked_mul(rows)
        .filter(|n| *n > 0)
        .ok_or_else(|| err(ErrorKind::Limit, "a water grid of no cells"))?;
    if flags.len() < cells || heights.len() < cells {
        return Err(err(
            ErrorKind::Schema,
            format!(
                "the water grid is {width}x{depth} ({cells} samples) but the flag table holds {} \
                 and the height table {}",
                flags.len(),
                heights.len()
            ),
        ));
    }
    // The tables were length-checked above, so every sample below is inside them.
    let height = |x: usize, y: usize| {
        heights
            .get((y % rows) * columns + (x % columns))
            .copied()
            .unwrap_or(f32::NAN)
    };

    let mut covered = vec![false; cells];
    let mut queue = VecDeque::new();
    let mut out = Vec::new();
    for (record, water) in waters.iter().enumerate() {
        let Some(start) = start_cell(water, width, depth) else {
            continue;
        };
        let level = water.level();
        let corners = water.version() >= FOUR_CORNER_VERSION && !water.flagged();
        let mut found = Vec::new();
        queue.push_back(start);
        while let Some((x, y)) = queue.pop_front() {
            let (column, row) = (usize::from(x), usize::from(y));
            let at = row * columns + column;
            if covered.get(at).copied().unwrap_or(true)
                || flags.get(at).copied().unwrap_or(NO_FLOOD_BIT) & NO_FLOOD_BIT != 0
            {
                continue;
            }
            let mut ground = height(column, row);
            if corners {
                for (dx, dy) in [(1, 0), (0, 1), (1, 1)] {
                    let corner = height(column + dx, row + dy);
                    if corner < ground {
                        ground = corner;
                    }
                }
            }
            // A ground or level that is no number floods nothing.
            if !matches!(
                ground.partial_cmp(&level),
                Some(Ordering::Less | Ordering::Equal)
            ) {
                continue;
            }
            if let Some(slot) = covered.get_mut(at) {
                *slot = true;
            }
            found.push((x, y));
            if x > 0 {
                queue.push_back((x - 1, y));
            }
            if x + 1 < width {
                queue.push_back((x + 1, y));
            }
            if y > 0 {
                queue.push_back((x, y - 1));
            }
            if y + 1 < depth {
                queue.push_back((x, y + 1));
            }
        }
        if found.is_empty() {
            continue;
        }
        found.sort_unstable();
        out.push(WaterRegion {
            level,
            record,
            name: water.names().first().cloned().unwrap_or_default(),
            cells: found,
        });
    }
    Ok(out)
}

/// A water record's start cell: its position in grid units, rounded **down**
/// (`src: 0x008BE8E0 [decomp]` multiplies the position by `1 / 1.4`; `src: 0x008D3AD0 [decomp]`
/// is the floor). `None` when the cell is outside the map.
#[must_use]
pub fn start_cell(record: &Water, width: u16, depth: u16) -> Option<(u16, u16)> {
    let [x, _, z] = record.positioned().position();
    let cell = |v: f32, limit: u16| {
        let at = (f64::from(v) * f64::from(CELLS_PER_UNIT)).floor();
        (at >= 0.0 && at < f64::from(limit)).then_some(at as u16)
    };
    Some((cell(x, width)?, cell(z, depth)?))
}

/// The surface mesh and one material per drawn region: a flat quad per covered cell at the
/// region's level, in [`Sf2Basis`] space, one submesh per region. No sea plane.
///
/// Cells whose neighbour row or column does not exist (the last row and column of samples) start
/// no quad, as on the ground. A region with no drawable cell contributes no submesh and no
/// material.
#[must_use]
pub fn surface(regions: &[WaterRegion], width: u16, depth: u16) -> (Mesh, Vec<Material>) {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut submeshes = Vec::new();
    let mut materials = Vec::new();
    for region in regions {
        let first = indices.len();
        for &(x, y) in &region.cells {
            if u32::from(x) + 1 >= u32::from(width) || u32::from(y) + 1 >= u32::from(depth) {
                continue;
            }
            let base = vertices.len() as u32;
            for (dx, dy) in [(0u32, 0u32), (1, 0), (0, 1), (1, 1)] {
                let gx = u32::from(x) + dx;
                let gy = u32::from(y) + dy;
                vertices.push(Vertex {
                    position: Sf2Basis::sample(gx, gy, region.level),
                    normal: [0.0, 1.0, 0.0],
                    uv: [gx as f32, gy as f32],
                });
            }
            // `(c - a) x (b - a)` points up, the ground's winding.
            indices.extend_from_slice(&[base, base + 2, base + 1, base + 1, base + 2, base + 3]);
        }
        if indices.len() > first {
            submeshes.push(SubMeshRange {
                first_index: first,
                index_count: indices.len() - first,
                material: materials.len(),
            });
            materials.push(water_material(region));
        }
    }
    let mesh = Mesh {
        name: "sf2 water".to_string(),
        submeshes,
        vertices,
        indices,
        skin: None,
    };
    (mesh, materials)
}

/// The flat look of one region: the stand-in blue, blended, not writing depth. **Ours** (see
/// [`STAND_IN_WATER`]); the region's name is carried as the material's name only.
fn water_material(region: &WaterRegion) -> Material {
    let name = if region.name.is_empty() {
        "sf2 water".to_string()
    } else {
        format!("sf2 water {}", region.name)
    };
    Material {
        blend: Blend::Alpha,
        depth_write: false,
        ..Material::flat(Some(name), STAND_IN_WATER)
    }
}

/// Add the map's water to a scene as one blended node; returns what was counted.
///
/// # Errors
///
/// A world without a terrain, or a grid that does not match the world.
pub(crate) fn add(waters: &[Water], world: &World, scene: &mut Scene) -> R<WaterSummary> {
    let terrain = world
        .terrain()
        .ok_or_else(|| err(ErrorKind::Parse, "the world has no terrain grid"))?;
    let width = u16::try_from(world.width())
        .map_err(|_| err(ErrorKind::Limit, "a water grid wider than 65,535 samples"))?;
    let depth = u16::try_from(world.height())
        .map_err(|_| err(ErrorKind::Limit, "a water grid deeper than 65,535 samples"))?;
    let mut flags = Vec::with_capacity(usize::from(width) * usize::from(depth));
    let mut heights = Vec::with_capacity(flags.capacity());
    for y in 0..u32::from(depth) {
        for x in 0..u32::from(width) {
            flags.push(
                world
                    .flag_at(x, y)
                    .ok_or_else(|| err(ErrorKind::Parse, format!("no flag byte at {x},{y}")))?,
            );
            heights.push(
                terrain
                    .sample(x, y)
                    .ok_or_else(|| err(ErrorKind::Parse, format!("no height at {x},{y}")))?,
            );
        }
    }
    let regions = regions(width, depth, &flags, &heights, waters)?;
    let total = regions.iter().map(|r| r.cells.len()).sum();
    let mut covered = vec![false; flags.len()];
    for &(x, y) in regions.iter().flat_map(|r| &r.cells) {
        if let Some(slot) = covered.get_mut(usize::from(y) * usize::from(width) + usize::from(x)) {
            *slot = true;
        }
    }
    let orphan = flags
        .iter()
        .zip(&covered)
        .filter(|(flag, covered)| **flag & WATER_BIT != 0 && !**covered)
        .count();
    let mut summary = WaterSummary {
        cells: total,
        regions: regions.len(),
        orphan,
        ..WaterSummary::default()
    };
    if regions.is_empty() {
        return Ok(summary);
    }
    let (mesh, materials) = surface(&regions, width, depth);
    summary.clipped = total - mesh.indices.len() / 6;
    if mesh.indices.is_empty() {
        return Ok(summary);
    }
    let vertices = mesh.vertices.len() as u64;
    let triangles = mesh.indices.len() as u64 / 3;
    let submeshes = mesh.submeshes.len();
    let material_count = materials.len();
    let index = scene.add_model(mesh, materials, Vec::new());
    scene.push_node(Node {
        mesh: index,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Object,
        label: "water".to_string(),
        skinned: false,
    });
    let stats = &mut scene.stats;
    stats.nodes += 1;
    stats.object_nodes += 1;
    stats.meshes += 1;
    stats.submeshes += submeshes;
    stats.materials += material_count;
    stats.unique_vertices += vertices;
    stats.drawn_vertices += vertices;
    stats.drawn_triangles += triangles;
    Ok(summary)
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
    use crate::basis::CELL_SIZE;
    use sf2_map::Waters;

    /// A version-2 record (the cell's own sample decides) or a version-4 one (the four corners).
    fn versioned(version: u8, x: f32, y: f32, level: f32) -> Water {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&13u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.push(2);
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.push(9);
        for value in [x, 0.0, y, x, 0.0, y, 0.0, 0.0, 0.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.push(version);
        bytes.extend_from_slice(&level.to_le_bytes());
        bytes.push(1);
        let names = ["Lake1", "Lake1", ""];
        let count = if version & 0x7f <= 3 { 2 } else { 3 };
        for name in names.iter().take(count) {
            bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
            bytes.extend_from_slice(name.as_bytes());
        }
        if version & 0x7f == 5 {
            bytes.extend_from_slice(&0u16.to_le_bytes());
        }
        Waters::parse(&bytes).unwrap().waters()[0].clone()
    }

    /// A record at world position `(x, y)` with `level`, version 5.
    fn record(x: f32, y: f32, level: f32) -> Water {
        versioned(5, x, y, level)
    }

    /// The record in the middle of cell `(x, y)`.
    fn inside(x: u16, y: u16, level: f32) -> Water {
        record(
            (f32::from(x) + 0.5) * CELL_SIZE,
            (f32::from(y) + 0.5) * CELL_SIZE,
            level,
        )
    }

    fn flat(width: u16, depth: u16, height: f32) -> Vec<f32> {
        vec![height; usize::from(width) * usize::from(depth)]
    }

    fn dry(width: u16, depth: u16) -> Vec<u8> {
        vec![0u8; usize::from(width) * usize::from(depth)]
    }

    /// A ground of height 10 with the named samples lowered to `low`.
    fn pit(width: u16, depth: u16, low: f32, samples: &[(u16, u16)]) -> Vec<f32> {
        let mut out = flat(width, depth, 10.0);
        for &(x, y) in samples {
            out[usize::from(y) * usize::from(width) + usize::from(x)] = low;
        }
        out
    }

    /// One low sample wets the four cells that have it as a corner: the flood compares the lowest
    /// of the four corners (`src: 0x008BE4F0 [decomp]`), and a ground equal to the level floods.
    #[test]
    fn the_lowest_corner_decides_and_equal_ground_floods() {
        let heights = pit(8, 8, 5.0, &[(3, 3)]);
        let found = regions(8, 8, &dry(8, 8), &heights, &[inside(3, 3, 5.0)]).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].cells, [(2, 2), (2, 3), (3, 2), (3, 3)]);
        assert_eq!(found[0].name, "Lake1");
        assert!((found[0].level - 5.0).abs() < 1e-6);
        assert!(regions(8, 8, &dry(8, 8), &heights, &[inside(3, 3, 4.9)])
            .unwrap()
            .is_empty());
    }

    /// A version-2 record, and a version-5 one with the high bit, read the cell's own sample only.
    #[test]
    fn old_and_flagged_records_read_the_cells_own_sample() {
        let heights = pit(8, 8, 5.0, &[(3, 3)]);
        let at = 3.5 * CELL_SIZE;
        for version in [2u8, 0x85] {
            let water = versioned(version, at, at, 6.0);
            let found = regions(8, 8, &dry(8, 8), &heights, &[water]).unwrap();
            assert_eq!(found[0].cells, [(3, 3)], "version {version:#x}");
        }
    }

    /// The corners past the last row and column wrap to the first.
    #[test]
    fn the_far_corners_wrap() {
        let heights = pit(4, 4, 5.0, &[(0, 0)]);
        let found = regions(4, 4, &dry(4, 4), &heights, &[inside(3, 3, 6.0)]).unwrap();
        assert_eq!(found[0].cells, [(3, 3)]);
    }

    /// The flood walks four neighbours: two cells that only touch at a corner are not joined
    /// (`src: 0x008BE4F0 [decomp]`).
    #[test]
    fn a_diagonal_touch_is_not_flooded() {
        let heights = pit(6, 6, 5.0, &[(1, 1), (2, 2)]);
        let water = versioned(2, 1.5 * CELL_SIZE, 1.5 * CELL_SIZE, 6.0);
        let found = regions(6, 6, &dry(6, 6), &heights, &[water]).unwrap();
        assert_eq!(found[0].cells, [(1, 1)]);
    }

    /// The flood neither enters nor passes a cell that carries bit 3; the stored water bit is not
    /// read.
    #[test]
    fn bit_three_is_a_barrier_and_the_stored_water_bit_is_not_read() {
        let mut flags = dry(7, 3);
        for y in 0..3 {
            flags[y * 7 + 3] = NO_FLOOD_BIT;
        }
        flags[1] = WATER_BIT;
        let found = regions(7, 3, &flags, &flat(7, 3, 1.0), &[inside(1, 1, 2.0)]).unwrap();
        assert_eq!(found[0].cells.len(), 9);
        assert!(found[0].cells.iter().all(|c| c.0 < 3));
        // A start on the barrier floods nothing.
        assert!(
            regions(7, 3, &flags, &flat(7, 3, 1.0), &[inside(3, 1, 2.0)])
                .unwrap()
                .is_empty()
        );
    }

    /// A cell an earlier record covers is refused, so the first record in a basin keeps it.
    #[test]
    fn the_first_record_keeps_a_basin() {
        let waters = [inside(0, 0, 2.0), inside(2, 2, 9.0)];
        let found = regions(4, 4, &dry(4, 4), &flat(4, 4, 1.0), &waters).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].record, 0);
        assert_eq!(found[0].cells.len(), 16);
    }

    /// The start cell is the position rounded down, also near the next cell and below zero.
    #[test]
    fn the_start_cell_rounds_down() {
        let near = record(2.9 * CELL_SIZE, 1.6 * CELL_SIZE, 1.0);
        assert_eq!(start_cell(&near, 8, 8), Some((2, 1)));
        assert_eq!(start_cell(&record(-0.1, 1.0, 1.0), 8, 8), None);
        assert_eq!(start_cell(&record(8.2 * CELL_SIZE, 1.0, 1.0), 8, 8), None);
        assert_eq!(start_cell(&record(f32::NAN, 1.0, 1.0), 8, 8), None);
    }

    /// The surface is one flat quad per cell at the level, wound up like the ground, with no quad
    /// outside the covered cells (there is no sea).
    #[test]
    fn the_surface_is_flat_quads_and_has_no_sea() {
        let heights = pit(8, 6, 1.0, &[(2, 2), (3, 2)]);
        let waters = [inside(2, 2, 2.25)];
        let regions = regions(8, 6, &dry(8, 6), &heights, &waters).unwrap();
        let cells = regions[0].cells.len();
        assert_eq!(cells, 6);
        let (mesh, materials) = surface(&regions, 8, 6);
        assert_eq!(mesh.vertices.len(), 4 * cells);
        assert_eq!(mesh.indices.len(), 6 * cells);
        assert_eq!(mesh.submeshes.len(), 1);
        assert_eq!(materials.len(), 1);
        for vertex in &mesh.vertices {
            assert!((vertex.position[1] - 2.25).abs() < 1e-6);
            assert!(
                vertex.position[0] >= CELL_SIZE && vertex.position[0] <= 4.0 * CELL_SIZE + 1e-4
            );
            assert!(
                vertex.position[2] >= CELL_SIZE && vertex.position[2] <= 3.0 * CELL_SIZE + 1e-4
            );
            assert_eq!(vertex.normal, [0.0, 1.0, 0.0]);
        }
        for triangle in mesh.indices.chunks(3) {
            let p: Vec<sf_render::Vec3> = triangle
                .iter()
                .map(|i| sf_render::Vec3::from_array(mesh.vertices[*i as usize].position))
                .collect();
            assert!(
                (p[1] - p[0]).cross(p[2] - p[0]).y > 0.0,
                "wound down: {triangle:?}"
            );
        }
        // Every material is the same stand-in blue and blended: no region is special-cased.
        assert_eq!(materials[0].blend, Blend::Alpha);
        assert!(!materials[0].depth_write);
        assert_eq!(materials[0].base_color, STAND_IN_WATER);
    }

    /// The last row and column start no cell rectangle, as on the ground, and draw nothing.
    #[test]
    fn the_last_row_and_column_draw_no_cell() {
        let water = versioned(2, 7.5 * CELL_SIZE, 2.5 * CELL_SIZE, 2.0);
        let heights = pit(8, 6, 1.0, &[(7, 2), (6, 2)]);
        let regions = regions(8, 6, &dry(8, 6), &heights, &[water]).unwrap();
        assert_eq!(regions[0].cells, [(6, 2), (7, 2)]);
        let (mesh, materials) = surface(&regions, 8, 6);
        assert_eq!(mesh.vertices.len(), 4);
        assert_eq!(mesh.submeshes.len(), 1);
        assert_eq!(materials.len(), 1);
        assert_eq!(mesh.vertices[0].position[0], 6.0 * CELL_SIZE);
        assert_eq!(mesh.vertices[0].position[2], 2.0 * CELL_SIZE);
    }

    /// The water names carry no look of their own at M1: every region gets the same material,
    /// `LavaUnderhall` and `ex_Blood` included.
    #[test]
    fn no_water_name_is_given_its_own_look() {
        let regions = regions(4, 4, &dry(4, 4), &flat(4, 4, 1.0), &[inside(1, 1, 2.0)]).unwrap();
        let (_, materials) = surface(&regions, 4, 4);
        assert_eq!(materials[0].base_color, STAND_IN_WATER);
        assert_eq!(materials[0].blend, Blend::Alpha);
    }
}
