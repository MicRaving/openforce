// SPDX-License-Identifier: GPL-3.0-or-later
//! The red marker on the cells an edit refused (r70): the ground under a placed thing that a paint
//! stroke would have erased, the building a water level would have flooded, the object a water
//! seed stood on. [`super::protect`] decides; this draws where, so the author sees *what* the
//! status line is talking about.
//!
//! # How
//!
//! Like the brush preview ([`super::brush_overlay`]): one node, built with every scene, whose mesh
//! holds [`MAX_MARKS`] ground-draped quads. A frame with a new mark list rewrites the vertices
//! (one `write_buffer`); unused quads collapse to a point. The renderer takes the node's culling
//! sphere from the mesh **at upload**, so the mesh carries two degenerate anchor points at the
//! corners of the map's volume and the later quads always lie inside it.

use sf_render::math::Mat4;
use sf_render::scene::{Blend, Material, Mesh, Node, NodeKind, Scene, SubMeshRange, Vertex};
use sf_render::std_camera::CELL_SIZE;
use sf_render::GpuRenderer;

use super::brush_overlay::ground_at;
use super::HEIGHT_MAX;

/// The node's label, and the mesh's.
pub const LABEL: &str = "editor: refused cells";
/// How many cells a mark list can hold; more are dropped (the status line still counts them).
pub const MAX_MARKS: usize = 256;
/// How far above the ground the marker floats, in renderer units.
const LIFT: f32 = 0.14;
/// The marker's colour: red, see-through enough to read the ground and the thing under it.
const RED: [f32; 4] = [0.95, 0.08, 0.08, 0.55];

/// The vertices of the marker quads for `marks` (cell anchors), world space, padded to
/// [`MAX_MARKS`] quads and the two anchors: `(2 + MAX_MARKS * 4)` vertices always.
pub fn vertices(heights: &[u16], side: u16, marks: &[(u16, u16)]) -> Vec<Vertex> {
    let mut out = Vec::with_capacity(2 + MAX_MARKS * 4);
    let size = f32::from(side) * CELL_SIZE;
    let range = f32::from(HEIGHT_MAX) * sf_render::std_camera::HEIGHT_UNIT;
    for (x, y) in [(0.0, -range), (size, range)] {
        out.push(Vertex {
            position: [x, y, x],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        });
    }
    for slot in 0..MAX_MARKS {
        match marks.get(slot) {
            Some(&(cx, cy)) => {
                let (x0, y0) = (f32::from(cx), f32::from(cy));
                for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                    let (wx, wy) = (x0 + dx, y0 + dy);
                    out.push(Vertex {
                        position: [
                            wx * CELL_SIZE,
                            ground_at(heights, side, wx, wy) + LIFT,
                            wy * CELL_SIZE,
                        ],
                        normal: [0.0, 1.0, 0.0],
                        uv: [dx, dy],
                    });
                }
            }
            None => {
                for _ in 0..4 {
                    out.push(Vertex {
                        position: [0.0, 0.0, 0.0],
                        normal: [0.0, 1.0, 0.0],
                        uv: [0.0, 0.0],
                    });
                }
            }
        }
    }
    out
}

/// The cells a refusal marks: the anchor and its eight neighbours (a thing is bigger than its
/// anchor cell and a single cell is hard to see), without repeats, at most [`MAX_MARKS`].
pub fn marks_around(anchors: &[(u16, u16)], side: u16) -> Vec<(u16, u16)> {
    let mut out: Vec<(u16, u16)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for &(ax, ay) in anchors {
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let (x, y) = (i32::from(ax) + dx, i32::from(ay) + dy);
                if x < 0 || y < 0 || x >= i32::from(side) || y >= i32::from(side) {
                    continue;
                }
                let cell = (x as u16, y as u16);
                if out.len() < MAX_MARKS && seen.insert(cell) {
                    out.push(cell);
                }
            }
        }
    }
    out
}

/// Add the marker's material, mesh and node to a built scene (nothing marked yet).
pub fn add(scene: &mut Scene, side: u16) {
    let mut material = Material::flat(None, RED);
    material.blend = Blend::Alpha;
    material.depth_write = false;
    material.unlit = true;
    let material_index = scene.materials.len();
    scene.materials.push(material);
    let mut indices = Vec::with_capacity(MAX_MARKS * 6);
    for slot in 0..MAX_MARKS {
        let base = (2 + slot * 4) as u32;
        indices.extend_from_slice(&[base, base + 2, base + 3, base, base + 3, base + 1]);
    }
    let mesh = scene.meshes.len();
    scene.meshes.push(
        Mesh {
            name: LABEL.to_string(),
            vertices: vertices(&[], side, &[]),
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: indices.len(),
                material: material_index,
            }],
            indices,
            skin: None,
        }
        .into(),
    );
    scene.nodes.push(Node {
        mesh,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Object,
        label: LABEL.to_string(),
        skinned: false,
    });
}

/// Write `marks` into the built scene's marker mesh and the renderer. Returns whether the scene
/// carries the node.
pub fn sync(
    scene: &mut Scene,
    renderer: &GpuRenderer,
    queue: &wgpu::Queue,
    heights: &[u16],
    side: u16,
    marks: &[(u16, u16)],
) -> bool {
    let Some(mesh) = scene
        .nodes
        .iter()
        .find(|n| n.label == LABEL)
        .map(|n| n.mesh)
    else {
        return false;
    };
    let wanted = vertices(heights, side, marks);
    if let Some(slot) = scene.meshes.get_mut(mesh).map(std::sync::Arc::make_mut) {
        slot.vertices.clone_from(&wanted);
    }
    renderer.update_mesh_vertices(queue, mesh, &wanted);
    true
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_mesh_always_has_the_same_vertex_count_and_anchors_the_map() {
        let heights = vec![1000u16; 16 * 16];
        let a = vertices(&heights, 16, &[]);
        let b = vertices(&heights, 16, &[(3, 4), (5, 6)]);
        assert_eq!(a.len(), 2 + MAX_MARKS * 4);
        assert_eq!(
            a.len(),
            b.len(),
            "same count: update_mesh_vertices needs it"
        );
        assert!(b[0].position[1] < 0.0 && b[1].position[1] > 0.0);
        // The first mark is a quad over cell (3, 4), lifted above the ground.
        assert!((b[2].position[0] - 3.0 * CELL_SIZE).abs() < 1e-3);
        assert!(b[2].position[1] > ground_at(&heights, 16, 3.0, 4.0));
    }

    #[test]
    fn a_refusal_marks_its_anchor_and_neighbours_once_and_stays_in_the_map() {
        let marks = marks_around(&[(0, 0), (1, 1)], 8);
        assert!(marks.contains(&(0, 0)) && marks.contains(&(2, 2)));
        assert!(marks.iter().all(|&(x, y)| x < 8 && y < 8));
        let mut sorted = marks.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), marks.len(), "no repeats");
        let many: Vec<(u16, u16)> = (0..200).map(|i| (i, 100)).collect();
        assert!(marks_around(&many, 512).len() <= MAX_MARKS);
    }
}
