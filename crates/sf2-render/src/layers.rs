// SPDX-License-Identifier: GPL-3.0-or-later
//! The ground's material layers (`SF2-RENDER-LAYERS`): the textures the map's 32 palette slots
//! name, one material per cell, as `sf-render`'s [`TerrainSurface`] with OpenForce's light map.
//!
//! What is SpellForce 2's: which file a slot is (the path the map stores, tried with the engine's
//! extensions, `src: 0x0075B940 [decomp]`), which slot each cell shows
//! (`SF2-MAP-MATERIAL`), and that one repeat of a ground texture covers
//! [`REPEAT_CELLS`] cells (`src: 0x00509240 [decomp]`). The `<path>_n` file beside each texture is
//! its **normal map** (`src: 0x004FE910 [decomp]`), not its colour; it is not read here.
//!
//! What is OpenForce's: the cross-fade over one cell between materials (the shader's smoothstep of
//! the four nearest cells; the engine's `smooth_transition.dds` rule is open, `SF2-MAP-MATERIAL`
//! M36) and the light.
//!
//! This module reads no file: the caller hands it a [`FileSource`].

use std::collections::BTreeMap;
use std::sync::Arc;

use sf2_game::World;
use sf2_map::MATERIAL_SLOTS;
use sf_render::error::{err, ErrorKind, R};
use sf_render::terrain_blend::{resample_square, GroundImage};
use sf_render::terrain_overlay::TerrainOverlay;
use sf_render::{
    Lightmap, NodeKind, Scene, SceneLight, TerrainSurface, TextureData, TexturePixels,
};

use crate::ground::GroundGrid;
use crate::{build_scene, MapArt};

/// Cells one repeat of a ground texture covers along each axis: the terrain's vertex shader
/// (`0x00C8D4B0`) takes each material's texture coordinate as the vertex's cell position times the
/// constant `0.166667` that the draw writes for all three material stages
/// (`src: 0x00509240 [decomp]`), and a vertex unit is one cell (the cell size in the same draw is
/// the terrain's world extent over its cell count, `src: 0x005190C0 [decomp]`).
pub const REPEAT_CELLS: f32 = 6.0;

/// The extensions the engine tries, in this order, on a slot's path (`src: 0x0075B940 [decomp]`).
pub const EXTENSIONS: [&str; 3] = [".tga", ".dds", ".jpg"];

/// The roots of a slot path that names no `gfx` folder, in the engine's order
/// (`src: 0x0075B940 [decomp]`).
const ROOTS: [&str; 2] = ["base", "addon1"];

/// The largest side of a ground layer; larger textures are resampled down to it (the renderer's
/// uncompressed array limit).
const MAX_SIDE: u32 = 1024;

/// OpenForce's hour of the light map when the caller has none: mid-morning, so slopes shade.
pub const DEFAULT_DAY: f32 = 0.4;

/// Reads a game file by its path (`base/gfx/terrain/...`), `None` when there is no such file. The
/// engine's order (loose before archives) is the source's job.
pub type FileSource<'a> = dyn FnMut(&str) -> Option<Vec<u8>> + 'a;

/// The files a slot path may stand for, in the order the engine tries them. A path with a `gfx`
/// folder is used as stored; any other is looked up under the `gfx/terrain` folder of each root.
/// An extension on the stored path is dropped.
#[must_use]
pub fn candidates(path: &str) -> Vec<String> {
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("./").unwrap_or(&path);
    let name_at = path.rfind('/').map_or(0, |at| at + 1);
    let stem_end = path
        .get(name_at..)
        .and_then(|name| name.rfind('.'))
        .map_or(path.len(), |dot| name_at + dot);
    let stem = path.get(..stem_end).unwrap_or(path);
    if stem.is_empty() {
        return Vec::new();
    }
    let bases: Vec<String> = if path
        .get(..name_at)
        .is_some_and(|dir| dir.to_ascii_lowercase().contains("gfx"))
    {
        vec![stem.to_string()]
    } else {
        ROOTS
            .iter()
            .map(|root| format!("{root}/gfx/terrain/{stem}"))
            .collect()
    };
    bases
        .iter()
        .flat_map(|base| EXTENSIONS.iter().map(move |ext| format!("{base}{ext}")))
        .collect()
}

/// The file a slot's path stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotFile {
    /// The file found.
    pub file: String,
    /// The slot whose path was used because this slot's own named no file.
    pub substituted_from: Option<u8>,
}

fn find(path: &str, source: &mut FileSource<'_>) -> Option<(String, Vec<u8>)> {
    candidates(path)
        .into_iter()
        .find_map(|file| source(&file).map(|bytes| (file, bytes)))
}

/// Find the file of a palette slot. A slot whose path names no file takes the path of the slot
/// before it, slot 0 that of slot 1 (`src: 0x0075B940 [decomp]`, which says "Texture not found"
/// first).
fn find_slot(
    palette: &[String],
    slot: u8,
    source: &mut FileSource<'_>,
) -> Option<(SlotFile, Vec<u8>)> {
    let mut at = usize::from(slot);
    // The engine substitutes slot by slot in rising order, so a run of missing slots ends at the
    // first one below with a file; slot 0 looks at slot 1 once.
    loop {
        if let Some((file, bytes)) = find(palette.get(at)?, source) {
            let substituted_from = (at != usize::from(slot)).then_some(at as u8);
            return Some((
                SlotFile {
                    file,
                    substituted_from,
                },
                bytes,
            ));
        }
        if at == 0 {
            return if slot == 0 {
                let (file, bytes) = find(palette.get(1)?, source)?;
                Some((
                    SlotFile {
                        file,
                        substituted_from: Some(1),
                    },
                    bytes,
                ))
            } else {
                None
            };
        }
        at -= 1;
    }
}

/// The file of each palette slot, `None` where neither the slot nor its substitute has one.
pub fn resolve_slots(palette: &[String], source: &mut FileSource<'_>) -> Vec<Option<SlotFile>> {
    (0..palette.len().min(usize::from(MATERIAL_SLOTS)))
        .map(|slot| find_slot(palette, slot as u8, source).map(|(file, _)| file))
        .collect()
}

/// One decoded ground texture, before it is brought to the layers' common size.
struct Decoded {
    image: GroundImage,
}

fn decode(file: &str, bytes: &[u8]) -> R<Decoded> {
    let decoded = sf_image::decode(bytes)
        .map_err(|e| err(ErrorKind::Parse, format!("ground texture '{file}': {e}")))?;
    let (width, height) = (decoded.width as usize, decoded.height as usize);
    if width == 0 || height == 0 || decoded.pixels.len() != width * height * 4 {
        return Err(err(
            ErrorKind::Parse,
            format!("ground texture '{file}' is {width}x{height} with the wrong texel count"),
        ));
    }
    Ok(Decoded {
        image: GroundImage {
            width,
            height,
            rgba8: decoded.pixels,
        },
    })
}

/// The common square side of the layers: the largest side of any of them as a power of two, at
/// most [`MAX_SIDE`].
fn common_side<'a>(images: impl Iterator<Item = &'a GroundImage>) -> u32 {
    images
        .map(|i| i.width.max(i.height) as u32)
        .max()
        .unwrap_or(1)
        .min(MAX_SIDE)
        .next_power_of_two()
        .min(MAX_SIDE)
}

/// The layer of one used slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerSlot {
    /// The palette slot.
    pub slot: u8,
    /// Where its texture came from.
    pub source: SlotFile,
    /// The texture's own size.
    pub source_size: (u32, u32),
    /// Cells of the real map that show it.
    pub cells: usize,
}

/// What the layers were built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroundLayers {
    /// The layer of each used slot, in layer (and slot) order.
    pub slots: Vec<LayerSlot>,
    /// The layers' common side in texels.
    pub side: u32,
}

impl GroundLayers {
    /// The layer index a palette slot has, `None` for an unused slot.
    #[must_use]
    pub fn layer_of(&self, slot: u8) -> Option<usize> {
        self.slots.iter().position(|s| s.slot == slot)
    }
}

/// The material of each padded cell (`side * side`, row-major); the padding repeats the edge cell.
fn padded_materials(art: &MapArt) -> R<Vec<u8>> {
    let ground: &GroundGrid = &art.ground;
    let (w, d, side) = (
        usize::from(ground.width()),
        usize::from(ground.depth()),
        usize::from(ground.side()),
    );
    if art.materials.len() != w * d {
        return Err(err(
            ErrorKind::Schema,
            "the material map does not cover the ground",
        ));
    }
    let mut out = Vec::with_capacity(side * side);
    for y in 0..side {
        for x in 0..side {
            let at = y.min(d - 1) * w + x.min(w - 1);
            out.push(art.materials.get(at).copied().unwrap_or(0));
        }
    }
    Ok(out)
}

/// The ground surface of a map: one texture layer per palette slot a cell shows (opaque, all the
/// same square side), one layer per cell, and OpenForce's light map of the day fraction `day`.
///
/// `mesh` is the scene mesh the terrain pipeline draws; its texture coordinates must be cell
/// positions ([`apply`] sets them).
///
/// # Errors
///
/// A used slot with no file, a texture that does not decode, a material index past the palette,
/// or a height range the light map cannot hold.
pub fn terrain_surface(
    art: &MapArt,
    mesh: usize,
    source: &mut FileSource<'_>,
    day: f32,
) -> R<(TerrainSurface, GroundLayers, SceneLight)> {
    let mut cells_of = BTreeMap::<u8, usize>::new();
    for slot in &art.materials {
        if *slot >= MATERIAL_SLOTS || usize::from(*slot) >= art.palette.len() {
            return Err(err(
                ErrorKind::Schema,
                format!("material index {slot} is past the palette"),
            ));
        }
        *cells_of.entry(*slot).or_default() += 1;
    }

    let mut found = Vec::with_capacity(cells_of.len());
    for (&slot, &cells) in &cells_of {
        let (file, bytes) = find_slot(&art.palette, slot, source).ok_or_else(|| {
            err(
                ErrorKind::Parse,
                format!(
                    "no ground texture for slot {slot} '{}'",
                    art.palette
                        .get(usize::from(slot))
                        .map_or("", String::as_str)
                ),
            )
        })?;
        let decoded = decode(&file.file, &bytes)?;
        found.push((slot, cells, file, decoded));
    }
    let side = common_side(found.iter().map(|f| &f.3.image));

    let mut layers = Vec::with_capacity(found.len());
    let mut slots = Vec::with_capacity(found.len());
    let mut layer_of = [0u8; MATERIAL_SLOTS as usize];
    for (index, (slot, cells, file, decoded)) in found.into_iter().enumerate() {
        let mut rgba = resample_square(&decoded.image, side as usize);
        // The renderer reads a ground's alpha as a blend strip (an SF1 map's thing); SF2's alpha
        // is unread, so the ground is opaque.
        for alpha in rgba.iter_mut().skip(3).step_by(4) {
            *alpha = u8::MAX;
        }
        if let Some(entry) = layer_of.get_mut(usize::from(slot)) {
            *entry = index as u8;
        }
        slots.push(LayerSlot {
            slot,
            source_size: (decoded.image.width as u32, decoded.image.height as u32),
            cells,
            source: file.clone(),
        });
        layers.push(TextureData {
            name: file.file,
            width: side,
            height: side,
            pixels: TexturePixels::rgba(rgba),
            verdicts: None,
        });
    }

    let ground = &art.ground;
    let square = usize::from(ground.side());
    let (cell_layers, cell_weights) = padded_materials(art)?
        .into_iter()
        .map(|slot| {
            let layer = layer_of.get(usize::from(slot)).copied().unwrap_or(0);
            ([layer, 0, 0, 0], [u8::MAX, 0, 0, 0])
        })
        .unzip();
    let heights = ground.quantised()?;
    let (light, params) = SceneLight::at_day_fraction(day);
    let count = layers.len();
    let layers = Arc::new(layers);
    let surface = TerrainSurface {
        side: square,
        detail_layers: Arc::clone(&layers),
        layers,
        // One picture per slot: the second stage is the base's own array.
        normal_layers: Vec::new().into(),
        detail_is_base: vec![true; count],
        // DDS and decoded TGA rows run top first, and the coordinate runs along +z from row 0.
        mirrored: vec![[false, false]; count],
        // No layer is an SF1 edge picture.
        d_variant_from: count,
        cell_layers,
        cell_weights,
        repeat_cells: REPEAT_CELLS,
        base_repeats: 1.0,
        mesh,
        lightmap: Some(Lightmap::compute(&heights, square, &params)),
        heights,
        contact: Vec::new(),
        overlay: TerrainOverlay::default(),
    };
    Ok((surface, GroundLayers { slots, side }, light))
}

/// Put the material layers on a scene [`build_scene`] made from `art`: the terrain surface and its
/// light, and texture coordinates that are cell positions (the colour map's material stays on the
/// mesh but the terrain pipeline does not read it).
///
/// # Errors
///
/// A scene without the ground node, or [`terrain_surface`]'s own.
pub fn apply(
    scene: &mut Scene,
    art: &MapArt,
    source: &mut FileSource<'_>,
    day: f32,
) -> R<GroundLayers> {
    let index = scene
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Terrain)
        .map(|n| n.mesh)
        .ok_or_else(|| err(ErrorKind::Schema, "the scene has no ground node"))?;
    let (surface, layers, light) = terrain_surface(art, index, source, day)?;
    let side = usize::from(art.ground.side());
    let mesh = scene
        .meshes
        .get_mut(index)
        .ok_or_else(|| err(ErrorKind::Schema, "the ground node has no mesh"))?;
    for (i, vertex) in Arc::make_mut(mesh).vertices.iter_mut().enumerate() {
        vertex.uv = [(i % side) as f32, (i / side) as f32];
    }
    scene.light = Some(light);
    scene.terrain_surface = Some(surface);
    scene.notes.push(format!(
        "SF2 ground layers: {} materials at {side} texels, one per cell, repeating every \
         {REPEAT_CELLS} cells",
        layers.slots.len(),
        side = layers.side,
    ));
    Ok(layers)
}

/// [`build_scene`] with the material layers on it.
///
/// # Errors
///
/// [`build_scene`]'s and [`apply`]'s.
pub fn build_layered_scene(
    art: &MapArt,
    world: &World,
    source: &mut FileSource<'_>,
    day: f32,
) -> R<(Scene, GroundLayers)> {
    let mut scene = build_scene(art, world)?;
    let layers = apply(&mut scene, art, source, day)?;
    Ok((scene, layers))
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
    use sf2_map::{MapTexture, Terrain, TerrainLevels};

    #[test]
    fn a_gfx_path_tries_tga_dds_jpg_and_not_the_normal_map() {
        assert_eq!(
            candidates("base\\gfx\\terrain\\shal\\terrain_shal_03"),
            [
                "base/gfx/terrain/shal/terrain_shal_03.tga",
                "base/gfx/terrain/shal/terrain_shal_03.dds",
                "base/gfx/terrain/shal/terrain_shal_03.jpg",
            ]
        );
        // A stored extension is dropped, a bare name is looked for under both roots.
        let bare = candidates(".\\terrain_x_01.tga");
        assert_eq!(bare.len(), 6);
        assert_eq!(bare[0], "base/gfx/terrain/terrain_x_01.tga");
        assert_eq!(bare[4], "addon1/gfx/terrain/terrain_x_01.dds");
        assert!(candidates("").is_empty());
    }

    #[test]
    fn a_missing_slot_takes_the_one_before_and_slot_zero_the_second() {
        let palette: Vec<String> = ["a/gfx/m0", "a/gfx/s1", "a/gfx/m2", "a/gfx/m3"]
            .map(String::from)
            .into();
        let mut source = |p: &str| (p == "a/gfx/s1.dds").then(|| vec![1]);
        let found = resolve_slots(&palette, &mut source);
        let from = |i: usize| found[i].as_ref().map(|f| f.substituted_from);
        assert_eq!(from(0), Some(Some(1)));
        assert_eq!(from(1), Some(None));
        assert_eq!(from(2), Some(Some(1)));
        assert_eq!(from(3), Some(Some(1)));
        assert!(resolve_slots(&palette, &mut |_| None)
            .iter()
            .all(Option::is_none));
    }

    /// An uncompressed 32-bit top-down TGA of one colour whose alpha is `a`.
    fn tga(width: u16, height: u16, [r, g, b, a]: [u8; 4]) -> Vec<u8> {
        let mut out = vec![0u8; 18];
        out[2] = 2;
        out[12..14].copy_from_slice(&width.to_le_bytes());
        out[14..16].copy_from_slice(&height.to_le_bytes());
        out[16] = 32;
        out[17] = 0x28;
        for _ in 0..usize::from(width) * usize::from(height) {
            out.extend_from_slice(&[b, g, r, a]);
        }
        out
    }

    fn art(width: u32, depth: u32, materials: Vec<u8>) -> MapArt {
        let levels = TerrainLevels::new(width, depth).unwrap();
        let bytes = vec![0u8; levels.bytes()];
        let terrain = Terrain::new(
            levels,
            [width as f32 * 1.4, depth as f32 * 1.4],
            bytes.as_slice(),
        )
        .unwrap();
        let ground = GroundGrid::from_terrain(&terrain).unwrap();
        let mut chunk = vec![0u8; 1 + 4 + 12 + 8];
        for word in [31u16, 0, 13, 2] {
            chunk.extend_from_slice(&word.to_le_bytes());
        }
        chunk.extend_from_slice(&[0u8; 8]);
        chunk.extend_from_slice(&(width as u16).to_le_bytes());
        chunk.extend_from_slice(&(depth as u16).to_le_bytes());
        chunk.extend_from_slice(sf2_map::texture::TEXTURE_CREATOR);
        chunk.resize(chunk.len() + (width * depth * 4) as usize, 0);
        let colour = MapTexture::parse(&chunk).unwrap().texture().clone();
        MapArt {
            ground,
            colour,
            materials,
            palette: (0..32).map(|i| format!("base/gfx/t/s{i}")).collect(),
            waters: Vec::new(),
            impostors: Vec::new(),
            grass: Vec::new(),
        }
    }

    #[test]
    fn each_used_slot_is_a_layer_and_each_cell_names_its_own() {
        // 12 x 8 cells using slots 2, 5 and 31.
        let materials: Vec<u8> = (0..96).map(|i| [2u8, 5, 31][i % 3]).collect();
        let art = art(12, 8, materials.clone());
        // Slot 5 is twice the size of the others; every alpha is 0.
        let mut source = |p: &str| match p {
            "base/gfx/t/s2.tga" => Some(tga(4, 4, [10, 0, 0, 0])),
            "base/gfx/t/s5.tga" => Some(tga(8, 8, [0, 20, 0, 0])),
            "base/gfx/t/s31.tga" => Some(tga(4, 2, [0, 0, 30, 0])),
            _ => None,
        };
        let (surface, layers, _) = terrain_surface(&art, 0, &mut source, DEFAULT_DAY).unwrap();
        assert_eq!(layers.side, 8);
        assert_eq!(
            layers.slots.iter().map(|s| s.slot).collect::<Vec<_>>(),
            [2, 5, 31]
        );
        assert!(layers.slots.iter().all(|s| s.cells == 32));
        assert_eq!(layers.slots[2].source_size, (4, 2));
        for (i, colour) in [[10u8, 0, 0], [0, 20, 0], [0, 0, 30]].iter().enumerate() {
            let rgba = surface.layers[i].rgba8().unwrap();
            assert_eq!(rgba.len(), 8 * 8 * 4);
            for texel in rgba.chunks(4) {
                assert_eq!(texel, [colour[0], colour[1], colour[2], 255]);
            }
        }
        // The map is padded to 12 x 12; the padding repeats the last real row.
        assert_eq!(surface.side, 12);
        for y in 0..12usize {
            for x in 0..12usize {
                let slot = materials[y.min(7) * 12 + x];
                let layer = layers.layer_of(slot).unwrap() as u8;
                assert_eq!(surface.cell_layers[y * 12 + x], [layer, 0, 0, 0]);
                assert_eq!(surface.cell_weights[y * 12 + x], [255, 0, 0, 0]);
            }
        }
        assert_eq!(surface.repeat_cells, 6.0);
        assert_eq!(surface.base_repeats, 1.0);
        assert_eq!(surface.d_variant_from, 3);
        assert!(surface.lightmap.is_some());
        assert_eq!(surface.heights.len(), 144);
        assert!(surface.overlay.index.is_empty());
    }

    #[test]
    fn a_used_slot_without_any_file_is_an_error() {
        let art = art(8, 8, vec![3; 64]);
        assert!(terrain_surface(&art, 0, &mut |_| None, DEFAULT_DAY).is_err());
        let past = art_with(40);
        assert!(terrain_surface(&past, 0, &mut |_| None, DEFAULT_DAY).is_err());
    }

    fn art_with(slot: u8) -> MapArt {
        art(8, 8, vec![slot; 64])
    }
}
