// SPDX-License-Identifier: GPL-3.0-or-later
//! The height brush's footprint on the ground: the area a stroke would change, drawn where it
//! would change it.
//!
//! # What it draws
//!
//! A ground-draped disc under the pointer: a square of [`GRID`] × [`GRID`] vertices spanning the
//! brush's diameter, each vertex at the height field's own height plus a small lift, shaded by one
//! texture whose alpha and colour follow the brush's falloff ([`super::brush::cells`]'s
//! `1 - (d / r)²`). The disc is drawn by the ordinary material pipeline (unlit, alpha-blended, no
//! depth write), so it lies on the ground and is hidden by hills in front of it — the same way the
//! building markers and the passability tint are drawn.
//!
//! # Local geometry and the node's transform
//!
//! The renderer culls a node by the sphere it computed from the mesh **at upload** and the node's
//! transform, and it keeps that sphere for the node's life. So the mesh is built once around its
//! own origin at the largest extent a disc can have ([`MAX_EXTENT`] horizontally, [`MAX_RANGE`]
//! vertically — a void cell beside the tallest ground), and a frame only writes the vertices
//! (relative to the disc's centre) and asks for the node's translation. Uploading a collapsed mesh
//! and expanding it later would leave the culling sphere collapsed, and the disc would never be
//! drawn — the trap this layout documents.
//!
//! # Why it is live
//!
//! A frame with a new pointer cell rewrites the mesh's vertices and moves the node: one
//! [`sf_render::GpuRenderer::update_mesh_vertices`] and one transform list, nothing rebuilt and no
//! material or texture touched. With no pointer over the map the node is moved far below every
//! map, which draws nothing.
//!
//! # Who calls it
//!
//! [`add`] runs at the end of [`super::scene::build`] and [`super::scene::build_tiles`], so every
//! built scene carries the node. [`sync`] is the shell's per-frame call, beside
//! `place::scene::sync`; it takes the cell and radius the editor reports
//! ([`crate::terrain::ui::TerrainEditor::brush_preview`]).
//!
//! Until the shell carries that call (the shell is the lead's file: the line is in this lane's
//! report), the frame-side entry points are unused from the binary's point of view, which is what
//! this module-wide allowance covers. The lane that joins them drops it.

#![allow(dead_code)]

use sf_render::math::Mat4;
use sf_render::scene::{
    Blend, Material, Mesh, Node, NodeKind, Scene, SubMeshRange, TextureData, TexturePixels, Vertex,
};
use sf_render::std_camera::{CELL_SIZE, HEIGHT_UNIT};
use sf_render::GpuRenderer;

use super::brush::{BRUSH_MAX_RADIUS, BRUSH_MIN_RADIUS};
use super::scene::drawn_height;
use super::HEIGHT_MAX;

/// The node's label, and the mesh's: the frame's sync finds them by name.
pub const LABEL: &str = "editor: brush preview";

/// Vertices a side: a 32 × 32 cell grid across the brush's square (1,089 vertices).
pub const GRID: usize = 33;

/// The falloff ramp texture's side, in texels.
pub const RAMP: usize = 64;

/// How far above the ground the disc floats, in renderer units (ours, like the passability
/// overlay: an editor overlay must not fight the ground's depth test on a slope).
pub const LIFT: f32 = 0.08;

/// How far below every map the disc is parked when nothing is under the pointer: a translation the
/// renderer's frustum cull drops.
pub const HIDDEN_Y: f32 = -1.0e6;

/// The largest the disc's centre can be from one of its vertices in the ground plane, in renderer
/// units: the brush's largest radius on the square's half diagonal.
pub const MAX_EXTENT: f32 = BRUSH_MAX_RADIUS * CELL_SIZE * std::f32::consts::SQRT_2;

/// The tallest the ground under a disc can stand above (or below) the disc's centre, in renderer
/// units: the whole edited height range.
pub const MAX_RANGE: f32 = HEIGHT_MAX as f32 * HEIGHT_UNIT;

/// The disc's strongest alpha, `0..=1` (ours: strong enough to read on grass and sand, light
/// enough to keep the ground's texture visible underneath).
pub const MAX_ALPHA: f32 = 0.7;

/// The falloff's colour at full strength (ours: hot amber, so the footprint never reads as the
/// ground or as water).
const STRONG_RGB: [f32; 3] = [1.0, 0.36, 0.06];
/// The falloff's colour at the rim (a pale wash, so the edge reads without a hard line).
const WEAK_RGB: [f32; 3] = [1.0, 0.92, 0.45];

/// The alpha and colour of one falloff step `0..=1` (1 at the brush's centre, 0 at its rim): the
/// preview's whole look, so a test can pin it.
pub fn falloff(strength: f32) -> ([f32; 3], f32) {
    let s = strength.clamp(0.0, 1.0);
    let rgb = [
        WEAK_RGB[0] + (STRONG_RGB[0] - WEAK_RGB[0]) * s,
        WEAK_RGB[1] + (STRONG_RGB[1] - WEAK_RGB[1]) * s,
        WEAK_RGB[2] + (STRONG_RGB[2] - WEAK_RGB[2]) * s,
    ];
    (rgb, MAX_ALPHA * s)
}

/// The falloff ramp as RGBA8 texels, row-major, [`RAMP`] × [`RAMP`]: the brush's dome sampled over
/// its bounding square (the middle texel is the centre, the edge midpoints are the rim, the corners
/// are outside the disc and fully transparent).
pub fn ramp_texels() -> Vec<u8> {
    let mut texels = Vec::with_capacity(RAMP * RAMP * 4);
    for y in 0..RAMP {
        for x in 0..RAMP {
            let u = (x as f32 + 0.5) / RAMP as f32;
            let v = (y as f32 + 0.5) / RAMP as f32;
            let dx = (u - 0.5) * 2.0;
            let dy = (v - 0.5) * 2.0;
            let d = dx.hypot(dy);
            // The brush's own falloff: `1 - (d / r)²`, with the square's half-width as `r`.
            let strength = (1.0 - d * d).clamp(0.0, 1.0);
            let (mut rgb, mut alpha) = falloff(strength);
            // r70: a clear ring at the brush's edge (the owner asked for a cursor ring): a
            // white-hot band over the last tenth of the radius, soft on both sides.
            let ring = (1.0 - ((d - 0.94).abs() / 0.06)).clamp(0.0, 1.0);
            if ring > 0.0 {
                let mix = ring.min(1.0);
                rgb = [
                    rgb[0] + (1.0 - rgb[0]) * mix,
                    rgb[1] + (1.0 - rgb[1]) * mix,
                    rgb[2] + (0.9 - rgb[2]) * mix,
                ];
                alpha = alpha.max(0.9 * ring);
            }
            let byte = |value: f32| -> u8 { (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8 };
            texels.push(byte(rgb[0]));
            texels.push(byte(rgb[1]));
            texels.push(byte(rgb[2]));
            texels.push(byte(alpha));
        }
    }
    texels
}

/// The preview's falloff ramp as a scene texture.
pub fn ramp_texture() -> TextureData {
    TextureData {
        name: format!("{LABEL} falloff"),
        width: RAMP as u32,
        height: RAMP as u32,
        pixels: TexturePixels::rgba(ramp_texels()),
        verdicts: None,
    }
}

/// The disc's vertices for one pointer cell, **relative to the disc's centre**: the square spans
/// the brush's diameter around the cell, each vertex at the height field's own height minus the
/// centre's ([`drawn_height`]) plus [`LIFT`]. The UVs are the square's own coordinates, which the
/// ramp texture reads as the falloff. The cell's centre is the cell's lattice point, where
/// [`super::brush::cells`] measures its dome from.
///
/// The caller places the disc with [`disc_transform`].
pub fn vertices(heights: &[u16], side: u16, cell: (u16, u16), radius: f32) -> Vec<Vertex> {
    let r = radius.clamp(BRUSH_MIN_RADIUS, BRUSH_MAX_RADIUS);
    let (cx, cy) = (f32::from(cell.0), f32::from(cell.1));
    let base = ground_at(heights, side, cx, cy);
    let last = (GRID - 1) as f32;
    let mut out = Vec::with_capacity(GRID * GRID);
    for j in 0..GRID {
        let v = j as f32 / last;
        for i in 0..GRID {
            let u = i as f32 / last;
            let wx = cx - r + u * 2.0 * r;
            let wy = cy - r + v * 2.0 * r;
            out.push(Vertex {
                position: [
                    (wx - cx) * CELL_SIZE,
                    ground_at(heights, side, wx, wy) - base + LIFT,
                    (wy - cy) * CELL_SIZE,
                ],
                normal: [0.0, 1.0, 0.0],
                uv: [u, v],
            });
        }
    }
    out
}

/// The mesh the scene carries before the first frame: a grid at the largest extent a disc can
/// reach, so the renderer's culling sphere (taken once, at upload) holds every later disc. The
/// vertices alternate between the top and the bottom of the editable height range, which covers
/// the ground's rise and fall under any disc; the node's transform keeps it out of sight until the
/// first [`sync`].
pub fn initial_vertices() -> Vec<Vertex> {
    // The square's half side: the brush's largest radius (the disc's own extent is its diagonal).
    let extent = MAX_EXTENT / std::f32::consts::SQRT_2;
    let last = (GRID - 1) as f32;
    let mut out = Vec::with_capacity(GRID * GRID);
    for j in 0..GRID {
        let v = j as f32 / last;
        for i in 0..GRID {
            let u = i as f32 / last;
            let up = (i + j) % 2 == 0;
            out.push(Vertex {
                position: [
                    (u - 0.5) * 2.0 * extent,
                    if up { MAX_RANGE } else { -MAX_RANGE },
                    (v - 0.5) * 2.0 * extent,
                ],
                normal: [0.0, 1.0, 0.0],
                uv: [u, v],
            });
        }
    }
    out
}

/// Where a disc at `cell` sits: the cell's lattice point on the ground.
pub fn disc_transform(heights: &[u16], side: u16, cell: (u16, u16)) -> Mat4 {
    let (cx, cy) = (f32::from(cell.0), f32::from(cell.1));
    Mat4::from_translation(sf_render::math::Vec3::new(
        cx * CELL_SIZE,
        ground_at(heights, side, cx, cy),
        cy * CELL_SIZE,
    ))
}

/// The translation that parks the disc below every map.
pub fn hidden_transform() -> Mat4 {
    Mat4::from_translation(sf_render::math::Vec3::new(0.0, HIDDEN_Y, 0.0))
}

/// The ground's drawn height at a fractional cell, bilinearly read from the field's own corners
/// ([`drawn_height`]). The lift is the disc's, not the ground's: the vertices add it. Outside the
/// map the nearest edge's height is used.
pub fn ground_at(heights: &[u16], side: u16, x: f32, y: f32) -> f32 {
    let last = f32::from(side.saturating_sub(1));
    let x = x.clamp(0.0, last);
    let y = y.clamp(0.0, last);
    let x0 = x.floor();
    let y0 = y.floor();
    let x1 = (x0 + 1.0).min(last);
    let y1 = (y0 + 1.0).min(last);
    let fx = x - x0;
    let fy = y - y0;
    let read = |cx: f32, cy: f32| -> f32 {
        let (Ok(ix), Ok(iy)) = (u16::try_from(cx as i32), u16::try_from(cy as i32)) else {
            return 0.0;
        };
        let at = usize::from(iy) * usize::from(side) + usize::from(ix);
        heights.get(at).copied().map_or(0.0, drawn_height)
    };
    let top = read(x0, y0) * (1.0 - fx) + read(x1, y0) * fx;
    let bottom = read(x0, y1) * (1.0 - fx) + read(x1, y1) * fx;
    top * (1.0 - fy) + bottom * fy
}

/// Add the preview's texture, material, mesh and node to a built scene. Returns the node's index.
///
/// The scene's meshes and materials may already hold the ground's, so the indices are taken at the
/// end; the terrain pipeline ignores an ordinary material node.
pub fn add(scene: &mut Scene) -> Option<usize> {
    let texture = scene.textures.len();
    scene.textures.push(ramp_texture());
    let mut material = Material::flat(Some(format!("{LABEL} falloff")), [1.0, 1.0, 1.0, 1.0]);
    material.texture = Some(texture);
    material.blend = Blend::Alpha;
    material.depth_write = false;
    material.unlit = true;
    let material_index = scene.materials.len();
    scene.materials.push(material);
    let mut indices = Vec::with_capacity((GRID - 1) * (GRID - 1) * 6);
    for j in 0..(GRID - 1) {
        for i in 0..(GRID - 1) {
            let base = (j * GRID + i) as u32;
            let right = base + 1;
            let down = base + GRID as u32;
            let corner = down + 1;
            indices.extend_from_slice(&[base, down, corner, base, corner, right]);
        }
    }
    let mesh = scene.meshes.len();
    scene.meshes.push(
        Mesh {
            name: LABEL.to_string(),
            vertices: initial_vertices(),
            indices,
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: (GRID - 1) * (GRID - 1) * 6,
                material: material_index,
            }],
            skin: None,
        }
        .into(),
    );
    let node = scene.nodes.len();
    scene.nodes.push(Node {
        mesh,
        transform: hidden_transform(),
        kind: NodeKind::Object,
        label: LABEL.to_string(),
        skinned: false,
    });
    Some(node)
}

/// The preview's node and mesh in a built scene, when it carries one.
fn parts(scene: &Scene) -> Option<(usize, usize)> {
    scene
        .nodes
        .iter()
        .position(|node| node.label == LABEL)
        .and_then(|node| scene.nodes.get(node).map(|n| (node, n.mesh)))
}

/// Draw the brush at `cell` with `radius`, or park it when there is none. Returns whether the
/// frame's scene changed (the shell's frame log).
///
/// Cheap: the frame's vertices are written into the scene's mesh and re-uploaded (one
/// `write_buffer` of about 35 kB) plus the node transform list, and a frame that repeats the
/// previous cell at the previous radius writes nothing.
pub fn sync(
    scene: &mut Scene,
    renderer: &mut GpuRenderer,
    queue: &wgpu::Queue,
    heights: &[u16],
    side: u16,
    cell: Option<(u16, u16)>,
    radius: f32,
) -> bool {
    let Some((node, mesh)) = parts(scene) else {
        return false;
    };
    let radius = radius.clamp(BRUSH_MIN_RADIUS, BRUSH_MAX_RADIUS);
    let wanted = match cell {
        Some(cell) => (
            disc_transform(heights, side, cell),
            vertices(heights, side, cell, radius),
        ),
        None => (hidden_transform(), Vec::new()),
    };
    let current = scene.nodes.get(node).map(|n| n.transform);
    let same_vertices = wanted
        .1
        .is_empty()
        .then_some(true)
        .or_else(|| scene.meshes.get(mesh).map(|mesh| mesh.vertices == wanted.1))
        .unwrap_or(false);
    if current == Some(wanted.0) && same_vertices {
        return false;
    }
    if let Some(slot) = scene.nodes.get_mut(node) {
        slot.transform = wanted.0;
    }
    if !wanted.1.is_empty() {
        if let Some(slot) = scene.meshes.get_mut(mesh).map(std::sync::Arc::make_mut) {
            slot.vertices.clone_from(&wanted.1);
        }
    }
    let transforms: Vec<Mat4> = scene.nodes.iter().map(|node| node.transform).collect();
    renderer.set_node_transforms(&transforms);
    if !wanted.1.is_empty() {
        renderer.update_mesh_vertices(queue, mesh, &wanted.1);
    }
    true
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A 16 × 16 field: a flat ground at 1000, one raised corner.
    fn field() -> Vec<u16> {
        let mut heights = vec![1000u16; 16 * 16];
        heights[0] = 2000;
        heights
    }

    /// The ramp is the brush's own falloff: opaque at the centre, clear at the rim and outside the
    /// disc, and monotone between.
    #[test]
    fn the_ramp_is_the_brushes_dome() {
        let texels = ramp_texels();
        assert_eq!(texels.len(), RAMP * RAMP * 4);
        let alpha = |x: usize, y: usize| texels[(y * RAMP + x) * 4 + 3];
        let centre = alpha(RAMP / 2, RAMP / 2);
        assert!(centre >= 130, "the centre is the strongest: {centre}");
        assert_eq!(alpha(0, 0), 0, "the corner is outside the disc");
        assert_eq!(alpha(RAMP - 1, 0), 0);
        // r70: the edge carries the cursor ring (a bright band), the very rim fades out again.
        let ring = alpha(RAMP / 2, 1);
        assert!(ring > 150, "the ring at the edge is strong: {ring}");
        let rim = alpha(RAMP / 2, 0);
        assert!(rim < 150, "the very rim fades: {rim}");
        // A quarter way out the dome is still three quarters of its strength.
        let quarter = alpha(RAMP / 2 + RAMP / 4, RAMP / 2);
        assert!(
            quarter < centre && quarter > rim,
            "{rim} < {quarter} < {centre}"
        );
        // The colour turns from pale at the rim to hot at the centre.
        let green_c = texels[((RAMP / 2) * RAMP + RAMP / 2) * 4 + 1];
        let green_q = texels[((RAMP / 2) * RAMP + (RAMP / 2 + RAMP / 4)) * 4 + 1];
        assert!(
            green_c < green_q,
            "the centre is warmer (less green): {green_c} vs {green_q}"
        );
    }

    /// The disc spans the brush's diameter around the cell, is draped on the field's own heights
    /// relative to the cell's ground, and its UVs are the square's, which is what the ramp reads.
    #[test]
    fn the_disc_is_draped_on_the_ground_around_the_cell() {
        let heights = field();
        let disc = vertices(&heights, 16, (8, 8), 4.0);
        assert_eq!(disc.len(), GRID * GRID);
        let corner = disc.first().copied().expect("a vertex");
        let span = 4.0 * CELL_SIZE;
        assert!((corner.position[0] + span).abs() < 0.01, "{corner:?}");
        assert!((corner.position[2] + span).abs() < 0.01, "{corner:?}");
        assert!((corner.uv[0] - 0.0).abs() < 1e-6 && (corner.uv[1] - 0.0).abs() < 1e-6);
        let last = disc.last().copied().expect("a vertex");
        assert!((last.position[0] - span).abs() < 0.01);
        assert!((last.uv[0] - 1.0).abs() < 1e-6 && (last.uv[1] - 1.0).abs() < 1e-6);
        // The middle vertex sits over cell (8, 8), on the disc's own base: the flat 1000 plus
        // the lift, minus the base, is the lift.
        let middle = disc
            .get((GRID / 2) * GRID + GRID / 2)
            .copied()
            .expect("the middle");
        assert!(
            (middle.position[1] - LIFT).abs() < 0.01,
            "middle {} vs {LIFT}",
            middle.position[1]
        );
        // The transform puts that "up" back on the ground.
        let at = disc_transform(&heights, 16, (8, 8));
        let placed = at.transform_point(sf_render::math::Vec3::new(
            middle.position[0],
            middle.position[1],
            middle.position[2],
        ));
        assert!(
            (placed.y - (drawn_height(1000) + LIFT)).abs() < 0.01,
            "placed at {} vs {}",
            placed.y,
            drawn_height(1000) + LIFT
        );
        assert!((placed.x - 8.0 * CELL_SIZE).abs() < 0.01);
        // The disc at (1, 1) reaches the raised corner (0, 0): a vertex there rises above the flat.
        let near_corner = vertices(&heights, 16, (1, 1), 2.0);
        let highest = near_corner
            .iter()
            .map(|v| v.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            highest > LIFT,
            "the raised corner is on the disc: {highest}"
        );
    }

    /// The radius is clamped to the brush's own range, so a wild panel value cannot walk the map.
    #[test]
    fn the_radius_is_the_brushes() {
        let heights = field();
        let width = |vertices: &[Vertex]| -> f32 {
            vertices.last().map(|v| v.position[0]).unwrap_or(0.0)
                - vertices.first().map(|v| v.position[0]).unwrap_or(0.0)
        };
        let narrow = vertices(&heights, 16, (8, 8), -5.0);
        let expected = BRUSH_MIN_RADIUS * 2.0 * CELL_SIZE;
        assert!(
            (width(&narrow) - expected).abs() < 0.01,
            "{} vs {expected}",
            width(&narrow)
        );
        let wide = vertices(&heights, 16, (8, 8), 10_000.0);
        let expected = BRUSH_MAX_RADIUS * 2.0 * CELL_SIZE;
        assert!(
            (width(&wide) - expected).abs() < 0.01,
            "{} vs {expected}",
            width(&wide)
        );
    }

    /// A built scene carries the node, its texture and its blending material; the mesh's own
    /// extent is the largest a disc can reach, which is what the renderer's culling sphere is
    /// taken from at upload, and the node starts parked out of sight.
    #[test]
    fn a_scene_carries_the_preview_at_its_largest_extent() {
        let mut scene = Scene::empty();
        let node = add(&mut scene).expect("the preview node");
        let slot = scene.nodes.get(node).expect("the node");
        assert_eq!(slot.label, LABEL);
        assert_eq!(slot.transform, hidden_transform());
        let mesh = scene.meshes.get(slot.mesh).expect("the mesh");
        assert_eq!(mesh.vertices.len(), GRID * GRID);
        assert_eq!(mesh.indices.len(), (GRID - 1) * (GRID - 1) * 6);
        let reach = mesh
            .vertices
            .iter()
            .map(|v| {
                let p = v.position;
                (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt()
            })
            .fold(0.0f32, f32::max);
        assert!(
            reach >= MAX_EXTENT.max(MAX_RANGE),
            "the culling sphere must hold every disc: {reach}"
        );
        assert!(
            MAX_EXTENT < reach + 1.0,
            "the horizontal extent is the brush's largest"
        );
        let material = mesh
            .submeshes
            .first()
            .and_then(|range| scene.materials.get(range.material))
            .expect("the material");
        assert_eq!(material.blend, Blend::Alpha);
        assert!(!material.depth_write);
        assert!(material.unlit, "the tint keeps its colour in the dark");
        let texture = material
            .texture
            .and_then(|index| scene.textures.get(index))
            .expect("the ramp");
        assert_eq!((texture.width, texture.height), (RAMP as u32, RAMP as u32));
    }

    /// The ground read is the field's bilinear height: a flat field reads flat, a slope reads
    /// between its corners, and the map's edge is clamped rather than wrapped.
    #[test]
    fn the_ground_read_interpolates_and_clamps() {
        let heights: Vec<u16> = (0..16u16)
            .flat_map(|y| (0..16u16).map(move |x| 1000 + x * 100 + y * 10))
            .collect();
        let flat = ground_at(&heights, 16, 3.5, 4.0);
        let left = drawn_height(1000 + 3 * 100 + 4 * 10);
        let right = drawn_height(1000 + 4 * 100 + 4 * 10);
        assert!(
            (flat - (left + right) * 0.5).abs() < 0.01,
            "halfway between the corners: {flat}"
        );
        let outside = ground_at(&heights, 16, -20.0, -20.0);
        assert!((outside - drawn_height(1000)).abs() < 0.01);
    }
}
