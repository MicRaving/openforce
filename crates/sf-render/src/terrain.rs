// SPDX-License-Identifier: GPL-3.0-or-later
//! The terrain mesh: a map's height field as a triangle grid, one vertex per cell.
//!
//! **The height field is the `(row<<16)|6` rows** ([`sf_map::MapDocument::height_field`], u16
//! per cell), not chunk `0x2`: that chunk is the per-cell tile type (docs/spec/MAP-01.md, checked
//! on Greyfell's terrain 2026-10-24). [`terrain_mesh_from_height_field`] builds from the real
//! heights with [`TerrainScale::ENGINE`] (1 cell = 1.4 world units, 1 height unit = 0.01; the
//! script camera's `SetGridPosition`, CAM-01).
//!

use crate::error::{err, ErrorKind, R};
use crate::math::Vec3;
use crate::scene::{Mesh, SubMeshRange, Vertex};

/// The largest side the renderer will build a terrain grid for (the engine's biggest maps are 512).
pub const MAX_GRID_SIDE: u16 = 1024;

/// How a height byte and a cell become world units. **Ours** — see the module doc.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerrainScale {
    /// World units per map cell (horizontal).
    pub cell_size: f32,
    /// World units per height byte (vertical).
    pub height_scale: f32,
}

impl Default for TerrainScale {
    fn default() -> Self {
        // A 512-cell map is 512 units across and 255 height bytes span ~16 units: a gentle
        // terrain. Chosen for a legible default view, not measured from the engine.
        Self {
            cell_size: 1.0,
            height_scale: 1.0 / 16.0,
        }
    }
}

impl TerrainScale {
    /// The engine's scale: 1.4 world units per cell, 0.01 per height unit (CAM-01-01: the
    /// script camera maps a grid position `(x, y, h)` to `(x*1.4, y*1.4, h*0.01)`).
    pub const ENGINE: TerrainScale = TerrainScale {
        cell_size: 1.4,
        height_scale: 0.01,
    };

    pub fn is_finite(&self) -> bool {
        self.cell_size.is_finite() && self.height_scale.is_finite()
    }
}

/// Whether the ground's sampling sharpens its mips (round 46's choice): `sharp` keeps the
/// Modern light's own -0.8 ground bias (the terrain detail textures' bias, RENDER-07 item 11 —
/// today's look, the default), `engine` draws the stock engine's 0 (the bias the shipped game
/// drops; slightly softer everywhere, and much quieter on steep faces where the sharper mips
/// show the planar projection's stretch as texel streaks). Default for this lane's proof:
/// sharp (today's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroundOptions {
    /// `-0.8` ground mip bias (true) or the stock engine's 0.
    pub sharp_bias: bool,
    /// Slope-aware (triplanar) ground mapping on steep faces.
    pub triplanar: bool,
}

/// The owner chose the stock engine's ground sharpness (2026-11-23, GND-2): the Modern -0.8 mip
/// bias nearly doubled the shimmer in motion (5.7 % vs 3.3 % of pixels) for ~25 % more fine
/// detail. `sharp` stays selectable.
pub const DEFAULT_SHARP_BIAS: bool = false;
/// Slope-aware (triplanar) ground mapping on steep faces. Default for the proof: ON.
pub const DEFAULT_TRIPLANAR: bool = true;

impl Default for GroundOptions {
    fn default() -> Self {
        Self {
            sharp_bias: DEFAULT_SHARP_BIAS,
            triplanar: DEFAULT_TRIPLANAR,
        }
    }
}

impl GroundOptions {
    fn bits(self) -> u8 {
        u8::from(self.sharp_bias) | (u8::from(self.triplanar) << 1)
    }

    fn from_bits(bits: u8) -> Self {
        Self {
            sharp_bias: bits & 1 != 0,
            triplanar: bits & 2 != 0,
        }
    }

    /// Parse the setting words: `engine`/`stock` (bias 0) or `sharp` (bias -0.8), `triplanar`
    /// /`slope` (the steep-face mapping on) or `flat`/`planar` (off). Unknown words are
    /// ignored, so a list like `sharp, triplanar` sets both.
    pub fn parse(value: &str) -> Self {
        let mut o = GroundOptions::default();
        for word in value.split([',', ' ', ';']) {
            match word.trim().to_ascii_lowercase().as_str() {
                "engine" | "stock" => o.sharp_bias = false,
                "sharp" => o.sharp_bias = true,
                "triplanar" | "slope" | "on" => o.triplanar = true,
                "flat" | "planar" | "off" => o.triplanar = false,
                _ => {}
            }
        }
        o
    }
}

/// Bit 3 set: chosen; bits 0..1 the options.
static GROUND_OPTIONS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const GROUND_CHOSEN: u8 = 0x80;

/// Select the ground's sampling options (the config's `[Graphic] GroundMipBias` /
/// `GroundTriplanar`, read once at boot).
pub fn set_ground_options(options: GroundOptions) {
    GROUND_OPTIONS.store(
        GROUND_CHOSEN | options.bits(),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// The ground's sampling options: the last [`set_ground_options`], else `OPENFORCE_GROUND`
/// (`sharp`, `engine`, `triplanar`, `flat` words), else the defaults (sharp bias, planar).
pub fn ground_options() -> GroundOptions {
    let bits = GROUND_OPTIONS.load(std::sync::atomic::Ordering::Relaxed);
    if bits & GROUND_CHOSEN != 0 {
        return GroundOptions::from_bits(bits);
    }
    let options = std::env::var("OPENFORCE_GROUND")
        .map(|v| GroundOptions::parse(&v))
        .unwrap_or_default();
    set_ground_options(options);
    options
}

/// The slope band the triplanar blend walks between the pure top projection and the pure side
/// projections, as the ground normal's y: below [`SLOPE_LO`] the side projections stand alone
/// (56.6 degrees and steeper), above [`SLOPE_HI`] the top projection stands alone (41.4 degrees
/// and flatter — every ground the owner walks on), between them the two blend. Flat ground
/// (normal y above [`SLOPE_HI`]) samples exactly the planar mapping, unchanged.
pub const SLOPE_LO: f32 = 0.55;
pub const SLOPE_HI: f32 = 0.75;

/// The largest terrain grid the renderer will build, so a malformed map cannot ask for an
/// unbounded allocation (`AGENTS.md`, rule "No panics on input"). This is [`MAX_GRID_SIDE`] squared.
pub const MAX_TERRAIN_VERTICES: usize = (MAX_GRID_SIDE as usize) * (MAX_GRID_SIDE as usize);

/// How deep the map's void (a raw height of 0, the tile-0 ground around the island) is drawn,
/// world units below raw height 0 (ours, M-A L8). The void is the sea's floor, not a plain: the
/// water treats it as very deep (`crate::fluid::deep_ground`), and the *drawn* ground has to agree,
/// or the sea over the map's border is only [`SEA_LIFT`](crate::fluid::SEA_LIFT) deep and its
/// absorption (RENDER-01-23, `SEA_ABSORB`) lets the flat, stretched void texture show through as
/// a grey shelf that ends in a hard line at the map edge. At this depth the sea's absorption
/// leaves about 8 % of the floor, so the water reads deep right up to the map border and the
/// coast's drop is under the opaque water.
pub const VOID_DRAWN_DEPTH: f32 = 4.0;

/// The drawn height of one raw map height with the engine's scale: the void (raw 0) stands for
/// the open sea's floor, every other height is `raw * 0.01`. The patch of a changed cell must
/// use the same rule as the mesh's build.
pub fn drawn_height(raw: u16) -> f32 {
    if raw == 0 {
        -VOID_DRAWN_DEPTH
    } else {
        f32::from(raw) * TerrainScale::ENGINE.height_scale
    }
}

/// The contact ground (RENDER-01-02x): a placed thing beds into its terrain. The ground is
/// darkened into the placed footprint and the darkening falls off beyond the footprint's edge —
/// the original's contact patch. Measured on the owner's reference (`Screenshots/
/// start_original.png`, 24-azimuth median profiles through the contact patches on open grass):
/// the ground at the footprint edge stands at **0.43..0.58** of the brightness of the ground
/// around it, and the profile recovers to within 25 % of that at **0.9..1.3** patch radii — the
/// ring past the edge is about **0.3..0.5** of the footprint's own half-width. The rule is ours:
/// a smoothstep falloff whose reach is that share of each footprint's half-width, and whose
/// depth is the darkening at the edge. The footprint comes from the placement (the building's
/// rasterised outline, the model's own ground extent for trees and rocks); there is no
/// per-object constant.
/// Texels per cell of the contact map: fine enough that a ring reads smoothly on a two-cell
/// tree, a `side * 4` square for a 512-cell map is 4 MB.
pub const CONTACT_TEXELS_PER_CELL: usize = 4;
/// How dark the ground stands at the footprint edge, as a share of its undarkened colour
/// (measured 0.43..0.58 above; the middle of the range).
pub const CONTACT_DEPTH: f32 = 0.45;
/// How far the darkening reaches past the footprint edge, as a share of the footprint's
/// half-width (measured 0.3..0.5 above).
pub const CONTACT_REACH: f32 = 0.5;

/// One placed footprint in world units (renderer axes: x, z on the ground).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContactShape {
    /// An axis-aligned rectangle (a building's footprint cell; the outline is rasterised
    /// already, so each cell keeps its own square).
    Rect {
        cx: f32,
        cz: f32,
        half_x: f32,
        half_z: f32,
    },
    /// A disc (a model's ground extent).
    Disc { cx: f32, cz: f32, radius: f32 },
    /// The engine's point shadow (RENDER-05-B4, round 40): a soft blob of the data's own
    /// size under an object whose row carries a `shadow`, its darkening the shipped
    /// `system_element_pointshadow_l6.tga` profile — [`CONTACT_DEPTH`] at the centre falling
    /// smoothly to nothing at the radius, not the flat disc of the footprint shapes.
    Blob { cx: f32, cz: f32, radius: f32 },
}

/// Whether objects with a `shadow` row get the point-shadow blob under them (light-r45). Off: the
/// owner asked twice (rounds 36 and 45) for the soft second shadow to be gone, so exactly one
/// shadow (the sun's) remains; footprint contacts of buildings and outlined objects stay. The
/// guard test `the_shadow_look_is_pinned` fails when a merge flips this.
pub const POINT_SHADOW_BLOBS: bool = false;

/// Whether map objects get the point-shadow blob: [`POINT_SHADOW_BLOBS`], or the settings' Simple
/// shadow level (blobs instead of the sun's cast shadow).
pub fn point_shadow_blobs() -> bool {
    POINT_SHADOW_BLOBS || crate::quality::shadows() == crate::quality::Shadows::Simple
}

/// One contact shape with its falloff: the darkening is [`CONTACT_DEPTH`] at the shape's edge
/// and eases to nothing `reach` world units beyond it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactPatch {
    pub shape: ContactShape,
    pub reach: f32,
}

impl ContactPatch {
    /// The patch of one footprint shape: the reach is [`CONTACT_REACH`] of the footprint's own
    /// half-width (a rect's longer half side, a disc's radius). A blob's falloff ends at its
    /// own radius, so its reach is that radius (read by nothing — the profile is the
    /// point-shadow texture's).
    pub fn of(shape: ContactShape, half_width: f32) -> Self {
        let reach = match shape {
            ContactShape::Blob { radius, .. } => radius,
            _ => CONTACT_REACH * half_width.max(0.0),
        };
        Self { shape, reach }
    }
}

/// The contact map of a `side_cells x side_cells` grid: one darkening byte per texel, texel
/// `(tx, tz)` centred at world `((tx + 0.5), (tz + 0.5)) * cell / CONTACT_TEXELS_PER_CELL`.
/// Overlapping patches take the darker value.
pub fn contact_map(side_cells: usize, patches: &[ContactPatch]) -> Vec<u8> {
    let texels = side_cells.saturating_mul(CONTACT_TEXELS_PER_CELL);
    if texels == 0 {
        return Vec::new();
    }
    let mut out = vec![0u8; texels.saturating_mul(texels)];
    let world_per_texel = 1.4 / CONTACT_TEXELS_PER_CELL as f32;
    for patch in patches {
        let reach = patch.reach;
        if !reach.is_finite() || reach <= 0.0 {
            continue;
        }
        let (cx, cz, rect) = match patch.shape {
            ContactShape::Rect {
                cx,
                cz,
                half_x,
                half_z,
            } => (cx, cz, Some((half_x, half_z))),
            ContactShape::Disc { cx, cz, .. } | ContactShape::Blob { cx, cz, .. } => (cx, cz, None),
        };
        let radius = match patch.shape {
            ContactShape::Disc { radius, .. } | ContactShape::Blob { radius, .. } => radius,
            _ => 0.0,
        };
        let blob = matches!(patch.shape, ContactShape::Blob { .. });
        // The patch's own extent plus its falloff, as a texel window (clamped to the map).
        let grow = match patch.shape {
            ContactShape::Rect { half_x, half_z, .. } => half_x.max(half_z),
            ContactShape::Disc { radius, .. } | ContactShape::Blob { radius, .. } => radius,
        };
        let span = grow + if blob { 0.0 } else { reach };
        let tx0 = ((cx - span) / world_per_texel).floor().max(0.0) as usize;
        let tx1 = (((cx + span) / world_per_texel).ceil() as usize + 1).min(texels);
        let tz0 = ((cz - span) / world_per_texel).floor().max(0.0) as usize;
        let tz1 = (((cz + span) / world_per_texel).ceil() as usize + 1).min(texels);
        if tx0 >= tx1 || tz0 >= tz1 {
            continue;
        }
        for tz in tz0..tz1 {
            for tx in tx0..tx1 {
                let wx = (tx as f32 + 0.5) * world_per_texel;
                let wz = (tz as f32 + 0.5) * world_per_texel;
                let (dx, dz) = (wx - cx, wz - cz);
                let d = match rect {
                    Some((half_x, half_z)) => (dx.abs() - half_x).max(dz.abs() - half_z),
                    None => (dx * dx + dz * dz).sqrt() - radius,
                };
                // The blob's falloff is the point-shadow texture's own radial profile
                // (`system_element_pointshadow_l6.tga`, measured on the shipped texels: the
                // ground's multiplier stands at 0.55 to 0.35 of the radius and recovers to 1
                // at the quad's edge — darkening as a share of the centre: 0.86 at half the
                // radius, 0.58 at 0.7, 0.38 at 0.8, 0.16 at 0.9). `1 − t^2.6` runs through
                // those points; the footprint shapes keep their flat core and their reach.
                let amount = if blob {
                    let t = (d + radius).max(0.0) / radius.max(1e-4);
                    if t >= 1.0 {
                        continue;
                    }
                    CONTACT_DEPTH * blob_profile(t)
                } else if d <= 0.0 {
                    CONTACT_DEPTH
                } else if d < reach {
                    let t = d / reach;
                    CONTACT_DEPTH * (1.0 - t * t * (3.0 - 2.0 * t))
                } else {
                    continue;
                };
                let byte = (amount * 255.0 + 0.5) as u8;
                let at = tz * texels + tx;
                if let Some(slot) = out.get_mut(at) {
                    *slot = (*slot).max(byte);
                }
            }
        }
    }
    out
}

/// The blob profile's power fit to the measured point-shadow texture (see `contact_map`).
fn blob_profile(t: f32) -> f32 {
    1.0 - t.powf(2.6)
}

/// Build the terrain mesh from a map's height field (`size × size`, row-major, u16 per cell;
/// [`sf_map::MapDocument::height_field`]).
pub fn terrain_mesh_from_height_field(size: u16, heights: &[u16], scale: TerrainScale) -> R<Mesh> {
    terrain_mesh_from_heights(size, size, heights, scale, VOID_DRAWN_DEPTH)
}

/// The triangles of a `width × height` grid of heights, two per cell whose cell `keep(x, y)`
/// accepts, in row-major order: cell `y * (width - 1) + x`'s six indices start at
/// `(y * (width - 1) + x) * 6` of the unfiltered list.
///
/// This is the one rule for the ground's tessellation (the diagonal alternates with the cell's
/// parity as the engine's height query does, 0x0087BC50), so a caller that re-makes the ground's
/// index list after a tile stroke — a cell that leaves the void draws a quad, one that enters it
/// does not — gets the same triangles the mesh builder makes.
pub fn grid_quad_indices(width: u16, height: u16, keep: impl Fn(usize, usize) -> bool) -> Vec<u32> {
    let w = usize::from(width);
    let h = usize::from(height);
    let quads = w.saturating_sub(1).saturating_mul(h.saturating_sub(1));
    let mut indices: Vec<u32> = Vec::with_capacity(quads.saturating_mul(6));
    for y in 0..h.saturating_sub(1) {
        for x in 0..w.saturating_sub(1) {
            if !keep(x, y) {
                continue;
            }
            let a = (y * w + x) as u32;
            let b = ((y + 1) * w + x) as u32;
            let c = ((y + 1) * w + (x + 1)) as u32;
            let d = (y * w + (x + 1)) as u32;
            // Two triangles, in the stored left-handed winding. The terrain is drawn with
            // culling off (only a material with the engine's cull flag culls, RENDER-01-29 4d).
            if (x + y) % 2 == 0 {
                indices.extend_from_slice(&[a, b, c]);
                indices.extend_from_slice(&[a, c, d]);
            } else {
                indices.extend_from_slice(&[a, b, d]);
                indices.extend_from_slice(&[b, c, d]);
            }
        }
    }
    indices
}

/// The shared core: a `width × height` grid of heights, the void drawn `void_depth` world units
/// below 0 (0 for the generic grids the tests use).
fn terrain_mesh_from_heights<T: Copy + Into<f32>>(
    width: u16,
    height: u16,
    heights: &[T],
    scale: TerrainScale,
    void_depth: f32,
) -> R<Mesh> {
    if !scale.is_finite() {
        return Err(err(
            ErrorKind::Schema,
            "terrain scale has a non-finite field",
        ));
    }
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return Err(err(ErrorKind::Schema, "terrain grid is empty"));
    }
    if w > MAX_GRID_SIDE as usize || h > MAX_GRID_SIDE as usize {
        return Err(err(
            ErrorKind::Limit,
            format!("terrain grid {w}x{h} exceeds the {MAX_GRID_SIDE}-cell side limit"),
        ));
    }
    let vertex_count = w
        .checked_mul(h)
        .ok_or_else(|| err(ErrorKind::Limit, "terrain vertex count overflowed"))?;
    if vertex_count > MAX_TERRAIN_VERTICES {
        return Err(err(
            ErrorKind::Limit,
            format!(
                "terrain grid {w}x{h} needs {vertex_count} vertices, over {MAX_TERRAIN_VERTICES}"
            ),
        ));
    }
    if heights.len() < w * h {
        return Err(err(
            ErrorKind::Parse,
            format!(
                "terrain grid {w}x{h} needs {} heights, got {}",
                w * h,
                heights.len()
            ),
        ));
    }

    let sample = |x: usize, y: usize| -> f32 {
        let idx = y.saturating_mul(w).saturating_add(x);
        heights.get(idx).copied().map(Into::into).unwrap_or(0.0)
    };
    // The drawn height of a cell: the map's, except the void, which stands for the open sea's
    // floor (see [`VOID_DRAWN_DEPTH`]).
    let drawn = move |v: f32| -> f32 {
        if v == 0.0 {
            -void_depth
        } else {
            v * scale.height_scale
        }
    };

    let mut vertices = Vec::with_capacity(vertex_count);
    for y in 0..h {
        for x in 0..w {
            let hf = drawn(sample(x, y));
            let position = Vec3::new(x as f32 * scale.cell_size, hf, y as f32 * scale.cell_size);
            // A central difference on the heightfield; the vertical tangent is the cell size.
            let xm = drawn(sample(x.saturating_sub(1), y));
            let xp = drawn(sample((x + 1).min(w - 1), y));
            let ym = drawn(sample(x, y.saturating_sub(1)));
            let yp = drawn(sample(x, (y + 1).min(h - 1)));
            let normal =
                Vec3::new(-(xp - xm), 2.0 * scale.cell_size, -(yp - ym)).normalize_or(Vec3::Y);
            let u = if w > 1 {
                x as f32 / (w - 1) as f32
            } else {
                0.0
            };
            let v = if h > 1 {
                y as f32 / (h - 1) as f32
            } else {
                0.0
            };
            vertices.push(Vertex {
                position: position.to_array(),
                normal: normal.to_array(),
                uv: [u, v],
            });
        }
    }

    let indices = grid_quad_indices(width, height, |_, _| true);

    let index_count = indices.len();
    Ok(Mesh {
        name: format!("terrain {w}x{h}"),
        vertices,
        indices,
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count,
            material: 0,
        }],
        skin: None,
    })
}

/// The drawn height of a grid vertex, as [`terrain_mesh_from_height_field`] builds the ground
/// mesh: the map's void (raw 0) is the sea's floor, [`VOID_DRAWN_DEPTH`] below raw height 0, and
/// every other height is `raw * 0.01` (the engine's scale). A decal draped on the terrain must
/// stand on this surface, not on the raw height — over a void cell the raw height would put it
/// four world units above the drawn ground.
pub fn vertex_drawn_height(raw: u16) -> f32 {
    drawn_height(raw)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    /// The shadow look the owner settled (rounds 36-45): one sun shadow, no point-shadow blob,
    /// the ground's own darkening at its measured depth. A merge that flips any of these fails
    /// here instead of reaching the owner's screen.
    #[test]
    fn the_shadow_look_is_pinned() {
        const { assert!(!super::POINT_SHADOW_BLOBS, "the blob is off") };
        assert_eq!(super::CONTACT_DEPTH, 0.45);
        assert_eq!(crate::gpu::GROUND_SHADOW_STRENGTH, 0.82);
        assert_eq!(crate::gpu::SHADOW_STRENGTH, 0.85);
        assert_eq!(sf_config::f32(sf_config::light::SHADOW_STRENGTH), 0.96);
        assert_eq!(crate::gpu::NIGHT_SHADOW_FACTOR, 0.4);
    }
    use super::*;

    #[test]
    fn a_two_by_two_grid_has_four_vertices_and_two_triangles() {
        let mesh =
            terrain_mesh_from_heights::<u8>(2, 2, &[0u8, 0, 0, 0], TerrainScale::default(), 0.0)
                .unwrap();
        assert_eq!(mesh.vertices.len(), 4);
        assert_eq!(mesh.triangle_count(), 2);
        assert_eq!(mesh.submeshes.len(), 1);
    }

    #[test]
    fn a_one_by_one_grid_has_a_vertex_and_no_triangles() {
        let mesh =
            terrain_mesh_from_heights::<u8>(1, 1, &[7u8], TerrainScale::default(), 0.0).unwrap();
        assert_eq!(mesh.vertices.len(), 1);
        assert_eq!(mesh.triangle_count(), 0);
    }

    #[test]
    fn a_short_height_buffer_is_refused_with_the_shortfall() {
        let e = terrain_mesh_from_heights::<u8>(4, 4, &[0u8; 10], TerrainScale::default(), 0.0)
            .unwrap_err();
        assert!(e.to_string().contains("16 heights"), "{e}");
    }

    /// The ground's triangle list filtered by a keep rule is the mesh builder's own list for the
    /// same grid, cell for cell: the editor re-makes a map's index list after a tile stroke (a
    /// cell that leaves or enters the void) with this rule, without rebuilding the scene.
    #[test]
    fn the_grid_list_is_the_mesh_builders_list() {
        let heights = [4u16; 9];
        let mesh = terrain_mesh_from_heights(3, 3, &heights, TerrainScale::ENGINE, 0.0).unwrap();
        assert_eq!(grid_quad_indices(3, 3, |_, _| true), mesh.indices);
        // Cell (1, 0) is the second quad of the first row: its six indices start at 6.
        let kept = grid_quad_indices(3, 3, |x, y| (x, y) == (1, 0));
        assert_eq!(kept, mesh.indices[6..12].to_vec());
        // A row of two quads follows the first row's cells in order.
        let row = grid_quad_indices(3, 3, |_, y| y == 1);
        assert_eq!(row.len(), 12);
        assert_eq!(row[..6], mesh.indices[12..18], "cell (0, 1)");
    }

    #[test]
    fn a_non_finite_scale_is_refused() {
        let scale = TerrainScale {
            cell_size: f32::NAN,
            height_scale: 1.0,
        };
        assert!(terrain_mesh_from_heights::<u8>(2, 2, &[0; 4], scale, 0.0).is_err());
    }

    #[test]
    fn a_grid_over_the_side_limit_is_refused() {
        let big = (MAX_GRID_SIDE as usize) + 1;
        let e = terrain_mesh_from_heights::<u8>(big as u16, 1, &[], TerrainScale::default(), 0.0)
            .unwrap_err();
        assert!(e.to_string().contains("side limit"), "{e}");
    }

    #[test]
    fn a_flat_grid_has_upward_normals() {
        let mesh =
            terrain_mesh_from_heights::<u8>(3, 3, &[10; 9], TerrainScale::default(), 0.0).unwrap();
        for v in &mesh.vertices {
            assert!(v.normal[1] > 0.9, "{:?}", v.normal);
        }
    }

    /// The map's void (raw 0) is the sea's floor, drawn deep enough for the water's absorption to
    /// read as open sea (M-A L8): the coast drops under the opaque water instead of leaving a
    /// flat, stretched shelf that ends in a line at the map border.
    #[test]
    fn the_void_is_drawn_below_the_sea() {
        let side = 4usize;
        let mut heights = vec![100u16; side * side];
        for y in 0..side {
            heights[y * side + side - 1] = 0;
        }
        let mesh =
            terrain_mesh_from_height_field(side as u16, &heights, TerrainScale::ENGINE).unwrap();
        let sea = crate::fluid::sea_level();
        for y in 0..side {
            let v = mesh.vertices[y * side + side - 1].position[1];
            assert!((v + VOID_DRAWN_DEPTH).abs() < 1e-5, "{v}");
            // The floor keeps its drawn depth under the sea (the owner-directed 2 m rise
            // RENDER-01-13 put the plane at 2.58, flooding the raw-100 coast: sea − floor
            // must still hold the whole drawn depth).
            assert!(
                v < sea - VOID_DRAWN_DEPTH,
                "the void is not under the sea: {v} vs {sea}"
            );
        }
        // The land beside it keeps its height (100 raw = 1 world unit), and the floor drops
        // nearly the whole drawn depth under it.
        assert!((mesh.vertices[1].position[1] - 1.0).abs() < 1e-5);
        assert!(
            mesh.vertices[1].position[1] - mesh.vertices[side - 1].position[1]
                > VOID_DRAWN_DEPTH - 1.0
        );
    }

    /// The contact map (RENDER-01-02x): a patch darkens its footprint to `CONTACT_DEPTH` and
    /// eases to nothing at its reach; nothing is written past the reach; overlapping patches
    /// take the darker value.
    #[test]
    fn the_contact_map_beds_a_footprint_and_falls_off_beyond_it() {
        // One cell of radius, centred on cell 10.5 of a 20-cell map.
        let side_cells = 20;
        let cell = 1.4_f32;
        let at = |cells: f32| cells * cell;
        let patches = [ContactPatch::of(
            ContactShape::Disc {
                cx: at(10.5),
                cz: at(10.5),
                radius: cell,
            },
            cell,
        )];
        let map = contact_map(side_cells, &patches);
        let t = side_cells * CONTACT_TEXELS_PER_CELL;
        let world_per_texel = cell / CONTACT_TEXELS_PER_CELL as f32;
        let at_cells = |cells_x: f32, cells_z: f32| -> u8 {
            let tx = ((cells_x * cell) / world_per_texel) as usize;
            let tz = ((cells_z * cell) / world_per_texel) as usize;
            map[tz * t + tx]
        };
        // Inside the footprint: the full depth. The reach is CONTACT_REACH of the half-width.
        let depth = (CONTACT_DEPTH * 255.0 + 0.5) as u8;
        assert_eq!(at_cells(10.5, 10.5), depth);
        assert_eq!(at_cells(9.6, 10.5), depth);
        // Past the edge (radius 1 unit) the smoothstep falls; at the reach's end it is gone.
        // The expected value reads the same texel centre the builder wrote (radial distance).
        let cells_x = 10.5 - 1.2;
        let tx = ((cells_x * cell) / world_per_texel) as usize;
        let tz = ((10.5 * cell) / world_per_texel) as usize;
        let wx = (tx as f32 + 0.5) * world_per_texel;
        let wz = (tz as f32 + 0.5) * world_per_texel;
        let d = ((wx - at(10.5)).powi(2) + (wz - at(10.5)).powi(2)).sqrt() - cell;
        let t_mid = (d / (CONTACT_REACH * cell)).clamp(0.0, 1.0);
        let expect_mid =
            ((CONTACT_DEPTH * (1.0 - t_mid * t_mid * (3.0 - 2.0 * t_mid))) * 255.0 + 0.5) as u8;
        assert_eq!(at_cells(cells_x, 10.5), expect_mid);
        assert_eq!(at_cells(10.5 - 2.2, 10.5), 0, "nothing past the reach");
        // An overlapping second patch may only darken.
        let both = contact_map(
            side_cells,
            &[
                patches[0],
                ContactPatch::of(
                    ContactShape::Disc {
                        cx: at(11.0),
                        cz: at(10.5),
                        radius: cell,
                    },
                    cell,
                ),
            ],
        );
        assert!(both.iter().zip(map.iter()).all(|(a, b)| a >= b));
        // An empty patch list is a map of zeros.
        assert!(contact_map(side_cells, &[]).iter().all(|&b| b == 0));
    }

    /// The engine's point-shadow blob (RENDER-05-B4, round 40): the darkening is the full
    /// depth at the centre, falls along the measured texture's profile and is gone at the
    /// radius — no flat disc, no reach past it.
    #[test]
    fn the_point_shadow_blob_falls_from_the_centre_to_its_radius() {
        let side_cells = 8;
        let cell = 1.4_f32;
        let radius = 2.8_f32;
        let map = contact_map(
            side_cells,
            &[ContactPatch::of(
                ContactShape::Blob {
                    cx: cell * 4.0,
                    cz: cell * 4.0,
                    radius,
                },
                radius,
            )],
        );
        let t = side_cells * CONTACT_TEXELS_PER_CELL;
        let world_per_texel = cell / CONTACT_TEXELS_PER_CELL as f32;
        let at = |wx: f32, wz: f32| -> u8 {
            let tx = (wx / world_per_texel) as usize;
            let tz = (wz / world_per_texel) as usize;
            map[tz * t + tx]
        };
        let (cx, cz) = (cell * 4.0, cell * 4.0);
        let depth = (CONTACT_DEPTH * 255.0 + 0.5) as u8;
        // The centre is the full depth; the profile `1 − t^2.6` (the fit to the measured
        // texture, see `contact_map`) shapes the fall.
        assert_eq!(at(cx, cz), depth);
        let core = (CONTACT_DEPTH * (1.0 - 0.3_f32.powf(2.6)) * 255.0 + 0.5) as u8;
        assert!(
            ((at(cx + 0.3 * radius, cz) as i32) - core as i32).abs() <= 2,
            "core texel {} vs the profile's {core}",
            at(cx + 0.3 * radius, cz)
        );
        // Half way: the expectation reads the same texel centre the builder wrote.
        let tx = ((cx + 0.5 * radius) / world_per_texel) as usize;
        let tz = (cz / world_per_texel) as usize;
        let wx = (tx as f32 + 0.5) * world_per_texel;
        let wz = (tz as f32 + 0.5) * world_per_texel;
        let t_half = (((wx - cx).powi(2) + (wz - cz).powi(2)).sqrt() / radius).clamp(0.0, 1.0);
        let half = (CONTACT_DEPTH * (1.0 - t_half.powf(2.6)) * 255.0 + 0.5) as u8;
        assert_eq!(
            map[tz * t + tx],
            half,
            "half-radius texel vs the profile's {half}"
        );
        // At the radius and beyond: nothing.
        assert_eq!(at(cx + radius, cz), 0);
        assert_eq!(at(cx + 1.4 * radius, cz), 0);
    }

    /// A patch at and past the map's border stays on the grid: the map is
    /// `side * CONTACT_TEXELS_PER_CELL` squared, nothing out of bounds, no panic.
    #[test]
    fn the_contact_map_clamps_a_patch_to_the_grid() {
        let side_cells = 8;
        let cell = 1.4_f32;
        let map = contact_map(
            side_cells,
            &[
                ContactPatch::of(
                    ContactShape::Disc {
                        cx: 0.0,
                        cz: 0.0,
                        radius: cell * 2.0,
                    },
                    cell,
                ),
                ContactPatch::of(
                    ContactShape::Rect {
                        cx: cell * 20.0,
                        cz: cell * 20.0,
                        half_x: cell,
                        half_z: cell,
                    },
                    cell,
                ),
            ],
        );
        let texels = side_cells * CONTACT_TEXELS_PER_CELL;
        assert_eq!(map.len(), texels * texels);
        // The border patch darkens the map's corner.
        assert!(map[0] > 0);
    }

    /// The mesh covers the map's own cells and nothing else: no ring of extra cells outside the
    /// border (the round-26 "apron", retired by `geo-r27` - a ring around the map reads as a
    /// raised wall of stretched texture around every void-edged coast). The sea plane draws the
    /// water straight up to the border instead.
    #[test]
    fn the_mesh_has_one_vertex_per_map_cell_and_no_ring_outside() {
        let side = 4usize;
        let mesh = terrain_mesh_from_height_field(
            side as u16,
            &vec![100u16; side * side],
            TerrainScale::ENGINE,
        )
        .unwrap();
        assert_eq!(mesh.vertices.len(), side * side);
        assert_eq!(mesh.triangle_count(), (side - 1) * (side - 1) * 2);
        let far = (side as f32 - 1.0) * TerrainScale::ENGINE.cell_size;
        for v in &mesh.vertices {
            assert!((0.0..=far).contains(&v.position[0]), "{:?}", v.position);
            assert!((0.0..=far).contains(&v.position[2]), "{:?}", v.position);
        }
    }
}
