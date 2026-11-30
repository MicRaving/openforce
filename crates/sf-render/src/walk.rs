// SPDX-License-Identifier: GPL-3.0-or-later
//! Walkable surfaces of placed objects: where a figure stands higher than the terrain.
//!
//! The map's height field under the hero monument is a flat plateau (raw 3000 over the whole
//! footprint) and the monument's platform is a mesh half a metre above it; the original draws the
//! figure standing on that platform. The height field cannot say so, so the figure's ground is
//! the highest upward-facing surface of an opaque object mesh that lies above the cell's
//! terrain by a step (RENDER-01-09, draft: ours, the engine's rule is not read).

use crate::math::{Mat4, Vec3};
use crate::scene::{Blend, Node, NodeKind, Scene, TextureData};
use crate::std_camera::{HeightGrid, CELL_SIZE, HEIGHT_UNIT};

/// The smallest rise over the terrain that counts as a surface to stand on (metres).
const MIN_LIFT: f32 = 0.04;
/// The largest rise a figure steps up onto (metres): platforms and stairs, not roofs or branches.
const MAX_LIFT: f32 = 0.75;
/// The smallest upward component of a surface normal that is walkable (about 45 degrees).
const MIN_UP: f32 = 0.7;

/// Raise `heights` where an object's walkable surface stands above the terrain. Returns the
/// number of cells lifted.
pub fn apply_walk_surfaces(scene: &Scene, transforms: &[Mat4], heights: &mut HeightGrid) -> usize {
    // Which textures are solid (no texel under full alpha): cut-outs are foliage and fences.
    let mut solid: Vec<Option<bool>> = vec![None; scene.textures.len()];
    let mut lifts: Vec<(u16, u16, f32)> = Vec::new();
    let side = i32::from(heights.size());
    for (index, node) in scene.nodes.iter().enumerate() {
        if node.kind != NodeKind::Object {
            continue;
        }
        let Some(transform) = transforms.get(index) else {
            continue;
        };
        collect_node(
            scene, node, transform, heights, side, &mut solid, &mut lifts,
        );
    }
    let mut changed = 0;
    for (x, y, lift) in lifts {
        let raw = (lift / HEIGHT_UNIT).round().clamp(0.0, f32::from(u16::MAX)) as u16;
        if raw > heights.lift_raw(x, y) {
            if heights.lift_raw(x, y) == 0 {
                changed += 1;
            }
            heights.set_lift(x, y, raw);
        }
    }
    changed
}

fn is_solid(textures: &[TextureData], cache: &mut [Option<bool>], index: usize) -> bool {
    let Some(slot) = cache.get_mut(index) else {
        return true;
    };
    *slot.get_or_insert_with(|| textures.get(index).is_none_or(TextureData::is_fully_opaque))
}

fn collect_node(
    scene: &Scene,
    node: &Node,
    transform: &Mat4,
    heights: &HeightGrid,
    side: i32,
    solid: &mut [Option<bool>],
    out: &mut Vec<(u16, u16, f32)>,
) {
    let Some(mesh) = scene.meshes.get(node.mesh) else {
        return;
    };
    let world: Vec<(Vec3, f32)> = mesh
        .vertices
        .iter()
        .map(|v| {
            let p = transform.transform_point(Vec3::from_array(v.position));
            let n = transform.transform_vector(Vec3::from_array(v.normal));
            (p, n.y / n.length().max(1e-9))
        })
        .collect();
    for range in &mesh.submeshes {
        let Some(material) = scene.materials.get(range.material) else {
            continue;
        };
        if material.blend != Blend::Opaque || !material.depth_write {
            continue;
        }
        if let Some(texture) = material.texture {
            if !is_solid(&scene.textures, solid, texture) {
                continue;
            }
        }
        let end = range.first_index + range.index_count;
        let Some(indices) = mesh.indices.get(range.first_index..end) else {
            continue;
        };
        for tri in indices.as_chunks::<3>().0 {
            let [i, j, k] = *tri;
            let (Some(a), Some(b), Some(c)) = (
                world.get(i as usize),
                world.get(j as usize),
                world.get(k as usize),
            ) else {
                continue;
            };
            // The shading normals say which way is up (the source winding is not trusted).
            if a.1 + b.1 + c.1 < 3.0 * MIN_UP {
                continue;
            }
            collect_triangle(a.0, b.0, c.0, heights, side, out);
        }
    }
}

/// The cells whose vertex (the figure's standing point) lies under an upward-facing triangle,
/// with the triangle's height over the terrain there.
fn collect_triangle(
    a: Vec3,
    b: Vec3,
    c: Vec3,
    heights: &HeightGrid,
    side: i32,
    out: &mut Vec<(u16, u16, f32)>,
) {
    // Renderer space is y up; the ground plane is x/z.
    let n = (b - a).cross(c - a);
    let len = n.length();
    if len < 1e-9 || n.y.abs() / len < MIN_UP {
        return;
    }
    let (min_x, max_x) = (a.x.min(b.x).min(c.x), a.x.max(b.x).max(c.x));
    let (min_z, max_z) = (a.z.min(b.z).min(c.z), a.z.max(b.z).max(c.z));
    let (x0, x1) = (
        (min_x / CELL_SIZE).ceil() as i32,
        (max_x / CELL_SIZE).floor() as i32,
    );
    let (z0, z1) = (
        (min_z / CELL_SIZE).ceil() as i32,
        (max_z / CELL_SIZE).floor() as i32,
    );
    if x1 - x0 > 64 || z1 - z0 > 64 {
        return;
    }
    // The plane's y at (x, z): n . (p - a) = 0.
    let denom = n.y;
    for cz in z0.max(0)..=z1.min(side - 1) {
        for cx in x0.max(0)..=x1.min(side - 1) {
            let (px, pz) = (cx as f32 * CELL_SIZE, cz as f32 * CELL_SIZE);
            if !inside_xz(a, b, c, px, pz) {
                continue;
            }
            let y = a.y - (n.x * (px - a.x) + n.z * (pz - a.z)) / denom;
            let ground = f32::from(heights.raw(cx, cz).unwrap_or(0)) * HEIGHT_UNIT;
            let lift = y - ground;
            if (MIN_LIFT..=MAX_LIFT).contains(&lift) {
                out.push((cx as u16, cz as u16, lift));
            }
        }
    }
}

/// Whether the point `(px, pz)` lies inside the triangle seen from above (edges inclusive).
fn inside_xz(a: Vec3, b: Vec3, c: Vec3, px: f32, pz: f32) -> bool {
    let edge = |p: Vec3, q: Vec3| (q.x - p.x) * (pz - p.z) - (q.z - p.z) * (px - p.x);
    let (d1, d2, d3) = (edge(a, b), edge(b, c), edge(c, a));
    let negative = d1 < -1e-5 || d2 < -1e-5 || d3 < -1e-5;
    let positive = d1 > 1e-5 || d2 > 1e-5 || d3 > 1e-5;
    !(negative && positive)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Material, Mesh, SubMeshRange, Vertex};

    fn quad_scene(height: f32) -> (Scene, Vec<Mat4>) {
        let mut scene = Scene::empty();
        let vertex = |x: f32, z: f32| Vertex {
            position: [x, height, z],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        };
        let mesh = Mesh {
            name: "platform".into(),
            vertices: vec![
                vertex(0.0, 0.0),
                vertex(10.0, 0.0),
                vertex(10.0, 10.0),
                vertex(0.0, 10.0),
            ],
            indices: vec![0, 2, 1, 0, 3, 2],
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: 6,
                material: 0,
            }],
            skin: None,
        };
        let index = scene.add_model(mesh, vec![Material::flat(None, [1.0; 4])], Vec::new());
        scene.push_node(Node {
            mesh: index,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Object,
            label: "platform".into(),
            skinned: false,
        });
        (scene, vec![Mat4::IDENTITY])
    }

    #[test]
    fn a_platform_half_a_metre_up_lifts_the_cells_under_it() {
        let (scene, transforms) = quad_scene(0.5);
        let mut heights = HeightGrid::flat(16, 0);
        let lifted = apply_walk_surfaces(&scene, &transforms, &mut heights);
        assert!(lifted > 20, "{lifted}");
        assert_eq!(heights.lift_raw(2, 2), 50);
        assert_eq!(heights.lift_raw(12, 12), 0, "outside the platform");
    }

    #[test]
    fn a_roof_far_above_and_a_flush_floor_lift_nothing() {
        for height in [3.0, 0.01] {
            let (scene, transforms) = quad_scene(height);
            let mut heights = HeightGrid::flat(16, 0);
            assert_eq!(apply_walk_surfaces(&scene, &transforms, &mut heights), 0);
        }
    }
}
