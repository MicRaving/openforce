// SPDX-License-Identifier: GPL-3.0-or-later
//! The terrain's ground arrays (MAP-01-T2, MAP-01-22): one texture array per stage,
//! each layer a ground file at its own size.
//!
//! The engine binds every slot's two files as they are (0x008A34F0: the `.dds` with its own mip
//! chain and block form). One array has one size and one format, so:
//!
//! * the array is as large as its largest layer, and a smaller layer's own levels go to the array
//!   levels of their size. The levels above them hold the layer's mean colour and are never
//!   read: the shader keeps that layer's footprint at its first own level ([`Stage::table`]).
//! * the array is the block form every layer fits without loss ([`stage_form`]): BC1 alone, BC1
//!   and BC2 as BC2, with a BC3 file BC3, a curated (BC7) file BC7. Only a mixed set is
//!   re-encoded.
//! * a file several layers draw (a ground's second stage and its edge variant) is one slice: the
//!   later layers carry its name and no texels.

use sf_core::error::{Error, ErrorKind, R};
use sf_image::{BlockImage, BlockSurface, PixelFormat};

use crate::ground_bc7::block_level_count;
use crate::scene::{TextureData, TexturePixels};

/// The largest side of an array that cannot be block-compressed (a device without BC): four times
/// the bytes a texel.
pub const MAX_RGBA8_SIDE: u32 = 1024;
/// The sides of the layer table's texture: room for the 255 layers a cell's layer byte can name.
pub const TABLE_SIDE: u32 = 16;
/// The cap on the side of the ground's **normal** array (ours, `RENDER-01-83`): 64 texels per cell,
/// the information bound `ground_bake::MAX_TEXELS_PER_CELL` chose. A 256² BC5 slice is 64 KiB;
/// with its chain and the map's ~212 generated grounds the array is ~18 MB. Built at the HD
/// colour's own 512 or 2048 it would be 4× to 64× that, for relief no eye reads.
pub const NORMAL_SIDE: u32 = 256;

/// One stage's array: its shape and where each of the terrain's layers is in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    pub side: u32,
    /// `None`: RGBA8.
    pub form: Option<PixelFormat>,
    pub levels: u32,
    /// Slices.
    pub count: u32,
    /// Per terrain layer: its slice and the first array level that is its own.
    pub place: Vec<(u32, u32)>,
    /// The stage is the ground's **normal** array (ours, `RENDER-01-83`): its bytes are a vector,
    /// so an RGBA8 array of it is linear, never sRGB (a normal is not a colour).
    pub normal: bool,
}

impl Stage {
    /// The array `layers` need (`blocks`: the device samples BC textures; `max_side`: the
    /// device's largest texture side, `wgpu::Limits::max_texture_dimension_2d`).
    ///
    /// The side is the largest layer's, never a fixed number: the grounds are uploaded at the
    /// size of the files the map draws (MAP-01-22, ASSETS-02-R28-hdload30-2). Only the device
    /// bounds it - a GPU that cannot take a 4096 side is given the largest it can hold, and the
    /// layer is written at that size; a ground smaller than the array keeps its own levels.
    pub fn plan(layers: &[TextureData], blocks: bool, max_side: u32) -> R<Stage> {
        let form = stage_form(layers, blocks);
        let (side, levels) = shape(layers, form, max_side, MAX_RGBA8_SIDE, 0)?;
        Ok(place(layers, form, side, levels, false))
    }

    /// The ground's **normal** array (`RENDER-01-83`, ours): BC5 when every held layer carries
    /// blocks, else a linear RGBA8 array, and never wider than [`NORMAL_SIDE`]. `place` is the
    /// layers' own layout; the caller binds it to `ground_second`'s slices
    /// (`plan_normal` counts the same dedup, but the arrays' sides differ, so the table's
    /// second-stage slice is what the shader reads).
    pub fn plan_normal(layers: &[TextureData], blocks: bool, max_side: u32) -> R<Stage> {
        let form = normal_form(layers, blocks);
        let (side, levels) = shape(layers, form, max_side, NORMAL_SIDE, NORMAL_SIDE)?;
        Ok(place(layers, form, side, levels, true))
    }

    /// The array's bytes, every level.
    pub fn bytes(&self) -> u64 {
        let per = |side: u64| match self.form {
            Some(PixelFormat::Bc1) => side.div_ceil(4).pow(2) * 8,
            Some(_) => side.div_ceil(4).pow(2) * 16,
            None => side * side * 4,
        };
        let chain: u64 = (0..self.levels)
            .map(|l| per(u64::from((self.side >> l).max(1))))
            .sum();
        chain * u64::from(self.count)
    }

    /// The form in the log's words.
    pub fn label(&self) -> &'static str {
        self.form.map_or("RGBA8", |f| f.label())
    }

    /// Whether the layers are the slices, each at the array's own size (what
    /// `GpuRenderer::grow_ground_layers` can grow).
    pub fn is_plain(&self) -> bool {
        self.place
            .iter()
            .enumerate()
            .all(|(i, at)| *at == (i as u32, 0))
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        if self.normal {
            return match self.form {
                Some(PixelFormat::Bc5) => wgpu::TextureFormat::Bc5RgUnorm,
                // A device without BC: the normals decode into linear RGBA8 (never sRGB - the
                // bytes are a vector, not a colour).
                _ => wgpu::TextureFormat::Rgba8Unorm,
            };
        }
        match self.form {
            Some(PixelFormat::Bc1) => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
            Some(PixelFormat::Bc2) => wgpu::TextureFormat::Bc2RgbaUnormSrgb,
            Some(PixelFormat::Bc3) => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
            Some(_) => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
            None => wgpu::TextureFormat::Rgba8UnormSrgb,
        }
    }
}

/// The array's side and level count for `form`: the largest held layer's side, bounded by the
/// device (`max_side`), by the RGBA8 bound and by `cap` ([`NORMAL_SIDE`] for the normal array).
fn shape(
    layers: &[TextureData],
    form: Option<PixelFormat>,
    max_side: u32,
    rgba8_cap: u32,
    cap: u32,
) -> R<(u32, u32)> {
    let held = || layers.iter().filter(|l| !l.pixels_released());
    if layers
        .iter()
        .any(|l| l.width != l.height || !l.width.is_power_of_two())
    {
        return Err(schema("a ground layer is not a square power of two"));
    }
    let largest = held().map(|l| l.width).max().unwrap_or(0);
    if largest == 0 {
        return Err(schema("the terrain surface has no ground"));
    }
    let limit = max_side.max(4);
    let bound = if cap == 0 { u32::MAX } else { cap };
    let side = match form {
        Some(_) => largest.min(limit).min(bound),
        None => largest.min(rgba8_cap).min(limit).min(bound),
    };
    let levels = match form {
        Some(_) => block_level_count(side, side),
        None => side.ilog2() + 1,
    };
    Ok((side, levels))
}

/// Where each layer goes in an array of `side`: its slice (a file two layers draw is one slice)
/// and the first array level that is its own.
fn place(
    layers: &[TextureData],
    form: Option<PixelFormat>,
    side: u32,
    levels: u32,
    normal: bool,
) -> Stage {
    let mut slices: std::collections::HashMap<&str, u32> = std::collections::HashMap::new();
    let mut count = 0u32;
    let mut at = Vec::with_capacity(layers.len());
    for layer in layers {
        // A flat layer's one colour fills every level.
        let first = if is_flat(layer) {
            0
        } else {
            side.ilog2().saturating_sub(layer.width.ilog2())
        };
        // One slice per file, whoever holds it: `count` grows only on a file's first
        // sighting. A released layer seen first registers its file, so the held copy that
        // writes the slice finds the same entry instead of allocating another slice (and
        // the released layer never falls back to slice 0, which may hold another file).
        let slice = *slices.entry(layer.name.as_str()).or_insert_with(|| {
            let slice = count;
            count += 1;
            slice
        });
        at.push((slice, first));
    }
    Stage {
        side,
        form,
        levels,
        count,
        place: at,
        normal,
    }
}

/// Whether the layer is one colour (a ground without a file: its tile colour).
fn is_flat(layer: &TextureData) -> bool {
    layer.rgba8().is_some_and(|px| {
        let texels = px.as_chunks::<4>().0;
        texels
            .first()
            .is_some_and(|c| texels.iter().all(|t| t == c))
    })
}

/// The bit of a layer's first own level that says its rows run bottom first
/// ([`crate::terrain_blend::TerrainSurface::mirrored`]).
pub const MIRRORED: u8 = 0x80;

/// The layer table as the shader reads it: per terrain layer `[base slice, second slice, base's
/// first own level, second's]` (with [`MIRRORED`] in the last two), padded to [`TABLE_SIDE`]
/// squared.
pub fn table(base: &Stage, second: &Stage, mirrored: &[[bool; 2]]) -> Vec<[u8; 4]> {
    let byte = |v: u32| u8::try_from(v).unwrap_or(u8::MAX);
    let first = |level: u32, turned: bool| (level as u8 & 0x7f) | if turned { MIRRORED } else { 0 };
    let turned = mirrored
        .iter()
        .copied()
        .chain(std::iter::repeat([false; 2]));
    let len = (TABLE_SIDE * TABLE_SIDE) as usize;
    let mut out: Vec<[u8; 4]> = base
        .place
        .iter()
        .zip(&second.place)
        .zip(turned)
        .take(len)
        .map(|((b, s), m)| [byte(b.0), byte(s.0), first(b.1, m[0]), first(s.1, m[1])])
        .collect();
    out.resize(len, [0; 4]);
    out
}

/// The block form every held layer fits: `None` when no layer has blocks (the editor's decoded
/// grounds) or `OPENFORCE_GROUND_BC7=0` asks for RGBA8 (the A/B switch of the measurements).
fn stage_form(layers: &[TextureData], blocks: bool) -> Option<PixelFormat> {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !blocks || !largest_is_whole(layers) {
        return None;
    }
    if !*ON.get_or_init(|| std::env::var("OPENFORCE_GROUND_BC7").map_or(true, |v| v != "0")) {
        return None;
    }
    let (mut bc1, mut bc2, mut bc3, mut other, mut any) = (false, false, false, false, false);
    for layer in layers.iter().filter(|l| !l.pixels_released()) {
        match &layer.pixels {
            TexturePixels::Blocks(b) => {
                any = true;
                match b.format {
                    PixelFormat::Bc1 => bc1 = true,
                    PixelFormat::Bc2 => bc2 = true,
                    PixelFormat::Bc3 => bc3 = true,
                    _ => other = true,
                }
            }
            // A flat layer is one solid block in any form; a decoded picture has no form.
            TexturePixels::Rgba8(_) => other |= !is_flat(layer),
        }
    }
    if !any {
        return None;
    }
    Some(match (other, bc3, bc2, bc1) {
        (true, ..) => PixelFormat::Bc7,
        (_, true, ..) => PixelFormat::Bc3,
        (_, _, true, _) => PixelFormat::Bc2,
        _ => PixelFormat::Bc1,
    })
}

/// Whether the largest held layer is at least one whole 4x4 block (a BC array cannot hold less).
fn largest_is_whole(layers: &[TextureData]) -> bool {
    layers
        .iter()
        .filter(|l| !l.pixels_released())
        .map(|l| l.width)
        .max()
        .is_some_and(|w| w >= 4)
}

/// The normal array's form: BC5 when the device samples BC textures and **every** held layer is
/// already BC5 blocks (a generated map is, and the neutral layer is built as one); a mixed or
/// decoded set takes linear RGBA8, which `write_layer` fills from the decoded texels.
fn normal_form(layers: &[TextureData], blocks: bool) -> Option<PixelFormat> {
    if !blocks || !largest_is_whole(layers) {
        return None;
    }
    let every = layers
        .iter()
        .filter(|l| !l.pixels_released())
        .all(|l| matches!(&l.pixels, TexturePixels::Blocks(b) if b.format == PixelFormat::Bc5));
    every.then_some(PixelFormat::Bc5)
}

/// The neutral texel of a generated normal map (`(128, 128)`), as one BC5 block: both channels'
/// endpoints equal 128 and every index 0, so the block decodes to `(128, 128)` (z = 1, no tilt).
pub fn neutral_block() -> [u8; 16] {
    let channel = [128u8, 128, 0, 0, 0, 0, 0, 0];
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&channel);
    out[8..].copy_from_slice(&channel);
    out
}

/// A 4x4 BC5 layer that is the neutral texel everywhere: the slice of a ground whose generated
/// normal map does not exist (a painted or flat picture, or no HD tier). Its `name` must be unique
/// per layer: the array plans one slice per held layer, and a shared name would dedup them.
pub fn neutral_normal(name: impl Into<String>) -> TextureData {
    let image = BlockImage {
        format: PixelFormat::Bc5,
        width: 4,
        height: 4,
        levels: vec![BlockSurface {
            width: 4,
            height: 4,
            data: neutral_block().to_vec(),
        }],
        alpha: sf_image::AlphaCoverage {
            holes: false,
            opaque: true,
            partial: false,
        },
    };
    TextureData {
        name: name.into(),
        width: 4,
        height: 4,
        pixels: TexturePixels::blocks(image),
        verdicts: None,
    }
}

/// Write `layer` into `texture`'s slice `index`: its own levels at the array levels of their size,
/// its mean colour above them.
pub fn write_layer(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    index: u32,
    layer: &TextureData,
) -> R<()> {
    let form = match texture.format() {
        wgpu::TextureFormat::Bc1RgbaUnormSrgb => Some(PixelFormat::Bc1),
        wgpu::TextureFormat::Bc2RgbaUnormSrgb => Some(PixelFormat::Bc2),
        wgpu::TextureFormat::Bc3RgbaUnormSrgb => Some(PixelFormat::Bc3),
        wgpu::TextureFormat::Bc7RgbaUnormSrgb => Some(PixelFormat::Bc7),
        // The ground's normal array (`RENDER-01-83`).
        wgpu::TextureFormat::Bc5RgUnorm => Some(PixelFormat::Bc5),
        _ => None,
    };
    let surfaces = layer_surfaces(layer, form)?;
    let array_log = texture.width().max(1).ilog2();
    let mut first_own = u32::MAX;
    let write = |level: u32, surface: &BlockSurface| {
        let (row, rows) = match form.and_then(sf_image::blocks::block_bytes_of) {
            Some(bytes) => (surface.row_bytes(bytes) as u32, surface.blocks_y()),
            None => (surface.width * 4, surface.height),
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: index,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &surface.data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(rows),
            },
            wgpu::Extent3d {
                width: surface.width,
                height: surface.height,
                depth_or_array_layers: 1,
            },
        );
    };
    for surface in &surfaces {
        let log = surface.width.max(1).ilog2();
        // A device that cannot take the layer's own side (a 4096 ground on a GPU capped at
        // 2048) gets the layer's next level, which is the array's size: the layer keeps its
        // picture at the largest side the device allows, and the shader reads it at level 0
        // (ASSETS-02-R28-hdload30-2).
        if log > array_log || array_log - log >= texture.mip_level_count() {
            continue;
        }
        let level = array_log - log;
        first_own = first_own.min(level);
        write(level, surface);
    }
    let fill = first_own.min(texture.mip_level_count());
    if fill > 0 {
        let mean = mean_colour(layer)?;
        for level in 0..fill {
            let side = (texture.width() >> level).max(1);
            write(level, &solid(form, mean, side));
        }
    }
    Ok(())
}

/// The layer's own levels in the array's form.
fn layer_surfaces(layer: &TextureData, form: Option<PixelFormat>) -> R<Vec<BlockSurface>> {
    if let (Some(to), TexturePixels::Blocks(blocks)) = (form, &layer.pixels) {
        if let Some(levels) = in_form(blocks, to) {
            return Ok(levels);
        }
    }
    let texels = layer
        .texels()
        .map_err(|e| schema(format!("ground layer '{}': {e}", layer.name)))?;
    let (w, h) = (layer.width, layer.height);
    match form {
        // A flat layer's one colour has no chain to encode: the caller's fill is the layer.
        Some(_) if is_flat(layer) => Ok(Vec::new()),
        Some(PixelFormat::Bc7) => crate::ground_bc7::encode(&texels, w, h)
            .map(|b| b.levels)
            .ok_or_else(|| {
                schema(format!(
                    "ground layer '{}' ({w}x{h}) has no BC7 form",
                    layer.name
                ))
            }),
        Some(other) => Err(schema(format!(
            "ground layer '{}' has no {} form",
            layer.name,
            other.label()
        ))),
        None => {
            // A ground's alpha is its blend strip, not coverage: a plain chain
            // (`texprep::is_terrain_level`).
            let chain = crate::texprep::mip_chain_plain(&texels, w, h);
            let mut out = vec![BlockSurface {
                width: w,
                height: h,
                data: texels.into_owned(),
            }];
            out.extend(chain.into_iter().map(|(width, height, data)| BlockSurface {
                width,
                height,
                data,
            }));
            Ok(out)
        }
    }
}

/// `blocks`' levels in the form `to`, down to the last whole block; `None` when that is another
/// family (the caller encodes the decoded picture).
fn in_form(blocks: &BlockImage, to: PixelFormat) -> Option<Vec<BlockSurface>> {
    let whole = block_level_count(blocks.width, blocks.height) as usize;
    let levels = blocks.levels.get(..whole)?;
    let each = |width: usize, convert: &dyn Fn(&[u8]) -> [u8; 16]| {
        levels
            .iter()
            .map(|s| BlockSurface {
                width: s.width,
                height: s.height,
                data: s.data.chunks_exact(width).flat_map(convert).collect(),
            })
            .collect()
    };
    Some(match (blocks.format, to) {
        (from, to) if from == to => levels.to_vec(),
        (PixelFormat::Bc1, PixelFormat::Bc2) => each(8, &|b| bc1_in_16(b, true)),
        (PixelFormat::Bc1, PixelFormat::Bc3) => each(8, &|b| bc1_in_16(b, false)),
        (PixelFormat::Bc2, PixelFormat::Bc3) => each(16, &bc2_in_bc3),
        _ => return None,
    })
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([
        b.get(at).copied().unwrap_or(0),
        b.get(at + 1).copied().unwrap_or(0),
    ])
}

/// A BC1 block as a BC2 (`explicit`) or BC3 block. The colour block is the same one where it is in
/// the four-colour mode, the only one BC2 and BC3 have; a three-colour block (its first endpoint
/// not above its second) swaps its endpoints, its mean becomes the nearer third and its
/// transparent texels alpha 0.
fn bc1_in_16(block: &[u8], explicit: bool) -> [u8; 16] {
    let (c0, c1) = (u16_at(block, 0), u16_at(block, 2));
    let indices = u32::from(u16_at(block, 4)) | (u32::from(u16_at(block, 6)) << 16);
    let mut alpha = [15u8; 16];
    let mut colour = [0u8; 8];
    if c0 > c1 {
        colour.copy_from_slice(block.get(..8).unwrap_or(&[0; 8]));
    } else {
        let mut out = 0u32;
        for (i, a) in alpha.iter_mut().enumerate() {
            let was = (indices >> (2 * i)) & 3;
            // Swapped endpoints: 0 <-> 1; the mean is index 2; a hole's colour is black, which a
            // ground never shows.
            let now = match was {
                0 => 1,
                1 => 0,
                2 => 2,
                _ => {
                    *a = 0;
                    0
                }
            };
            out |= now << (2 * i);
        }
        let [a, b] = [c1.to_le_bytes(), c0.to_le_bytes()];
        let x = if c0 == c1 { 0 } else { out }.to_le_bytes();
        colour = [a[0], a[1], b[0], b[1], x[0], x[1], x[2], x[3]];
    }
    let head = if explicit {
        alpha4(&alpha)
    } else {
        alpha8(&alpha.map(|a| a * 17))
    };
    joined(head, colour)
}

/// The two halves of a 16-byte block.
fn joined(alpha: [u8; 8], colour: [u8; 8]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (o, b) in out.iter_mut().zip(alpha.into_iter().chain(colour)) {
        *o = b;
    }
    out
}

/// A BC2 block as a BC3 block: the colour block is the same, the sixteen 4-bit alphas become the
/// eight-value ramp between their extremes.
fn bc2_in_bc3(block: &[u8]) -> [u8; 16] {
    let mut alpha = [0u8; 16];
    for (i, a) in alpha.iter_mut().enumerate() {
        let byte = block.get(i / 2).copied().unwrap_or(0);
        *a = ((byte >> (4 * (i % 2))) & 15) * 17;
    }
    let mut colour = [0u8; 8];
    colour.copy_from_slice(block.get(8..16).unwrap_or(&[0; 8]));
    joined(alpha8(&alpha), colour)
}

fn alpha4(alpha: &[u8; 16]) -> [u8; 8] {
    let mut out = [0u8; 8];
    for (i, a) in alpha.iter().enumerate() {
        if let Some(byte) = out.get_mut(i / 2) {
            *byte |= (a & 15) << (4 * (i % 2));
        }
    }
    out
}

/// A BC3 alpha block of sixteen alphas: the extremes and the nearest of the eight-value ramp.
fn alpha8(alpha: &[u8; 16]) -> [u8; 8] {
    let hi = alpha.iter().copied().max().unwrap_or(255);
    let lo = alpha.iter().copied().min().unwrap_or(255);
    let mut bits = 0u64;
    if hi > lo {
        let span = u32::from(hi - lo);
        for (i, a) in alpha.iter().enumerate() {
            // Steps from the top: 0 is index 0, 7 is index 1, the six between are 2..=7.
            let step = (u32::from(hi - a) * 7 + span / 2) / span;
            let index = match step {
                0 => 0u64,
                7.. => 1,
                s => u64::from(s) + 1,
            };
            bits |= index << (3 * i);
        }
    }
    let b = bits.to_le_bytes();
    [hi, lo, b[0], b[1], b[2], b[3], b[4], b[5]]
}

/// One solid level of `side`.
fn solid(form: Option<PixelFormat>, colour: [u8; 4], side: u32) -> BlockSurface {
    if form == Some(PixelFormat::Bc7) {
        let exact = crate::ground_bc7::flat(colour, side);
        if let Some(surface) = exact.and_then(|b| b.levels.into_iter().next()) {
            return surface;
        }
    }
    let n = side as usize;
    let data = match form {
        None => colour.repeat(n * n),
        Some(form) => {
            let block = solid_block(form, colour);
            block.repeat(n.div_ceil(4) * n.div_ceil(4))
        }
    };
    BlockSurface {
        width: side,
        height: side,
        data,
    }
}

fn solid_block(form: PixelFormat, c: [u8; 4]) -> Vec<u8> {
    if form == PixelFormat::Bc7 {
        let picture = c.repeat(16);
        return crate::ground_bc7::encode(&picture, 4, 4)
            .and_then(|b| b.levels.into_iter().next())
            .map_or_else(|| vec![0; 16], |s| s.data);
    }
    if form == PixelFormat::Bc5 {
        // Red's block, then green's: the channel's two endpoints at its byte, every index 0.
        let channel = [c[0], c[0], 0, 0, 0, 0, 0, 0];
        let mut out = [0u8; 16];
        out[..8].copy_from_slice(&channel);
        out[8..].copy_from_slice(&[c[1], c[1], 0, 0, 0, 0, 0, 0]);
        return out.to_vec();
    }
    let part = |v: u8, max: u16| (u16::from(v) * max + 127) / 255;
    let packed = (part(c[0], 31) << 11) | (part(c[1], 63) << 5) | part(c[2], 31);
    let [lo, hi] = packed.to_le_bytes();
    let colour = [lo, hi, lo, hi, 0, 0, 0, 0];
    let head = match form {
        PixelFormat::Bc2 => alpha4(&[c[3] >> 4; 16]).to_vec(),
        PixelFormat::Bc3 => alpha8(&[c[3]; 16]).to_vec(),
        _ => Vec::new(),
    };
    head.into_iter().chain(colour).collect()
}

/// The layer's mean colour (its smallest level's).
fn mean_colour(layer: &TextureData) -> R<[u8; 4]> {
    let texels = match &layer.pixels {
        TexturePixels::Blocks(blocks) => {
            let whole = block_level_count(blocks.width, blocks.height) as usize;
            let last = blocks
                .levels
                .get(whole.saturating_sub(1))
                .or(blocks.levels.first())
                .ok_or_else(|| schema(format!("ground layer '{}' has no level", layer.name)))?;
            let small = BlockImage {
                format: blocks.format,
                width: last.width,
                height: last.height,
                levels: vec![last.clone()],
                alpha: blocks.alpha,
            };
            small
                .decode_mip0()
                .map_err(|e| schema(format!("ground layer '{}': {e}", layer.name)))?
                .pixels
        }
        TexturePixels::Rgba8(texels) => texels.to_vec(),
    };
    let mut sum = [0u64; 4];
    for px in texels.as_chunks::<4>().0 {
        for (s, v) in sum.iter_mut().zip(px) {
            *s += u64::from(*v);
        }
    }
    let n = (texels.len() / 4).max(1) as u64;
    Ok(sum.map(|s| ((s + n / 2) / n) as u8))
}

fn schema(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(message.into())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn rgba(name: &str, side: u32, colour: [u8; 4]) -> TextureData {
        TextureData {
            name: name.into(),
            width: side,
            height: side,
            pixels: TexturePixels::rgba(colour.repeat((side * side) as usize)),
            verdicts: None,
        }
    }

    fn blocks(name: &str, side: u32, format: PixelFormat) -> TextureData {
        let bytes = if format == PixelFormat::Bc1 { 8 } else { 16 };
        let levels = (0..block_level_count(side, side))
            .map(|l| {
                let s = side >> l;
                BlockSurface {
                    width: s,
                    height: s,
                    data: vec![0; (s.div_ceil(4) * s.div_ceil(4)) as usize * bytes],
                }
            })
            .collect();
        let image = BlockImage {
            format,
            width: side,
            height: side,
            levels,
            alpha: sf_image::AlphaCoverage {
                holes: false,
                opaque: true,
                partial: false,
            },
        };
        TextureData::from_blocks(name, image).unwrap()
    }

    fn released(name: &str, side: u32) -> TextureData {
        TextureData {
            name: name.into(),
            width: side,
            height: side,
            pixels: TexturePixels::rgba(Vec::new()),
            verdicts: None,
        }
    }

    /// The HRT set's shape: 2048 and 1024 `...d` maps in one array, each at its own levels, and a
    /// file two layers draw held once.
    #[test]
    fn layers_keep_their_own_size_and_a_shared_file_is_one_slice() {
        let layers = [
            blocks("a", 1024, PixelFormat::Bc7),
            blocks("b", 2048, PixelFormat::Bc7),
            released("a", 1024),
            rgba("flat", 4, [9, 8, 7, 255]),
        ];
        let stage = Stage::plan(&layers, true, 8192).unwrap();
        assert_eq!((stage.side, stage.count, stage.levels), (2048, 3, 10));
        assert_eq!(stage.place, vec![(0, 1), (1, 0), (0, 1), (2, 0)]);
        assert_eq!(stage.format(), wgpu::TextureFormat::Bc7RgbaUnormSrgb);
        assert!(!stage.is_plain());
        let t = table(&stage, &stage, &[[false, true]]);
        assert_eq!(t[0], [0, 0, 1, 0x81]);
        assert_eq!(t[1], [1, 1, 0, 0]);
        assert_eq!(t.len(), 256);
        // Without BC the array stays at the RGBA8 bound.
        let plain = Stage::plan(&layers, false, 8192).unwrap();
        assert_eq!((plain.side, plain.form), (1024, None));
    }

    /// The shipped pair: BC1 base maps and BC2 `...d` maps stay what the files are; a BC3 file
    /// among them makes the array BC3; decoded grounds alone (the editor) stay RGBA8.
    #[test]
    fn the_array_form_fits_every_layer() {
        use PixelFormat::{Bc1, Bc2, Bc3, Bc7};
        let form = |set: &[PixelFormat]| {
            let layers: Vec<TextureData> = set
                .iter()
                .enumerate()
                .map(|(i, f)| blocks(&format!("g{i}"), 256, *f))
                .collect();
            Stage::plan(&layers, true, 8192).unwrap().form
        };
        assert_eq!(form(&[Bc1, Bc1]), Some(Bc1));
        assert_eq!(form(&[Bc1, Bc2]), Some(Bc2));
        assert_eq!(form(&[Bc1, Bc2, Bc3]), Some(Bc3));
        assert_eq!(form(&[Bc2, Bc7]), Some(Bc7));
        let decoded = [rgba("x", 64, [1, 2, 3, 4]), rgba("y", 64, [1, 2, 3, 4])];
        let stage = Stage::plan(&decoded, true, 8192).unwrap();
        assert_eq!((stage.form, stage.levels), (None, 7));
        assert!(stage.is_plain());
        assert!(Stage::plan(&[], true, 8192).is_err());
    }

    #[test]
    fn a_device_limit_bounds_the_array_and_the_layer_keeps_its_picture_below() {
        // A 4096 ground on a device capped at 2048: the array is 2048 and the layer's 2048 level
        // is written at array level 0, the level the shader reads (ASSETS-02-R28-hdload30-2).
        let layers = [
            blocks("big", 4096, PixelFormat::Bc7),
            blocks("small", 512, PixelFormat::Bc7),
        ];
        let stage = Stage::plan(&layers, true, 2048).unwrap();
        assert_eq!((stage.side, stage.levels), (2048, 10));
        assert_eq!(
            stage.place,
            vec![(0, 0), (1, 2)],
            "the big layer's own level below its side is not stored as a larger one"
        );
        // Without a device bound (a caller that knows the GPU takes it) the layer keeps 4096.
        let stage = Stage::plan(&layers, true, 8192).unwrap();
        assert_eq!((stage.side, stage.levels), (4096, 11));
        assert_eq!(stage.place, vec![(0, 0), (1, 3)]);
        // An RGBA8 array (no BC on the device) stops at 1024 whatever the limit says.
        let stage = Stage::plan(&layers, false, 16384).unwrap();
        assert_eq!((stage.side, stage.form), (1024, None));
    }

    /// Two held layers drawing one file are one slice (`count` is the number of distinct
    /// files, and the GPU texture is sized by it).
    #[test]
    fn two_held_layers_drawing_one_file_share_one_slice() {
        let layers = [
            blocks("a", 1024, PixelFormat::Bc7),
            blocks("a", 1024, PixelFormat::Bc7),
        ];
        let stage = Stage::plan(&layers, true, 8192).unwrap();
        assert_eq!(stage.count, 1);
        assert_eq!(stage.place, vec![(0, 0), (0, 0)]);
    }

    /// A released layer seen before the held copy of its file aliases to that copy's slice
    /// (the fill loop never writes a released layer, so it reads whatever its slice holds):
    /// slice 0 belongs to the file between them here.
    #[test]
    fn a_released_layer_before_its_held_copy_reads_the_held_slice() {
        let layers = [
            released("b", 1024),
            blocks("a", 1024, PixelFormat::Bc7),
            blocks("b", 1024, PixelFormat::Bc7),
        ];
        let stage = Stage::plan(&layers, true, 8192).unwrap();
        assert_eq!(stage.count, 2);
        assert_eq!(stage.place, vec![(0, 0), (1, 0), (0, 0)]);
    }

    fn decode(format: PixelFormat, block: &[u8]) -> Vec<u8> {
        let image = BlockImage {
            format,
            width: 4,
            height: 4,
            levels: vec![BlockSurface {
                width: 4,
                height: 4,
                data: block.to_vec(),
            }],
            alpha: sf_image::AlphaCoverage {
                holes: false,
                opaque: true,
                partial: false,
            },
        };
        image.decode_mip0().unwrap().pixels
    }

    #[test]
    fn a_block_in_a_wider_form_decodes_to_the_same_texels() {
        // Four-colour BC1: exact in both.
        let four = [0xe0, 0xff, 0x1f, 0x00, 0xe4, 0x1b, 0x93, 0x6c];
        let want = decode(PixelFormat::Bc1, &four);
        assert_eq!(decode(PixelFormat::Bc2, &bc1_in_16(&four, true)), want);
        assert_eq!(decode(PixelFormat::Bc3, &bc1_in_16(&four, false)), want);
        // Three-colour BC1 (endpoints ascending): the end colours stay, the mean moves by at most
        // a sixth of the span, the hole stays a hole.
        let three = [0x1f, 0x00, 0xe0, 0xff, 0xe4, 0x00, 0x55, 0xff];
        let want = decode(PixelFormat::Bc1, &three);
        let got = decode(PixelFormat::Bc3, &bc1_in_16(&three, false));
        for (a, b) in want.chunks(4).zip(got.chunks(4)) {
            assert_eq!(a[3], b[3]);
            if a[3] > 0 {
                assert!(a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 43));
            }
        }
        // BC2 in BC3: the colour exact, the alpha within half a ramp step.
        let mut two = [0u8; 16];
        two[..8].copy_from_slice(&[0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe]);
        two[8..].copy_from_slice(&four);
        let want = decode(PixelFormat::Bc2, &two);
        let got = decode(PixelFormat::Bc3, &bc2_in_bc3(&two));
        for (a, b) in want.chunks(4).zip(got.chunks(4)) {
            assert_eq!(a[..3], b[..3]);
            assert!(a[3].abs_diff(b[3]) <= 19, "{} {}", a[3], b[3]);
        }
    }

    #[test]
    fn a_solid_block_is_its_colour() {
        for form in [
            PixelFormat::Bc1,
            PixelFormat::Bc2,
            PixelFormat::Bc3,
            PixelFormat::Bc7,
        ] {
            let px = decode(form, &solid_block(form, [100, 150, 60, 255]));
            for p in px.chunks(4) {
                assert!(
                    p[0].abs_diff(100) <= 5 && p[1].abs_diff(150) <= 3,
                    "{form:?}"
                );
                assert_eq!(p[3], 255);
            }
        }
    }

    /// `RENDER-01-83`: the normal stage is BC5, capped at [`NORMAL_SIDE`], and a map larger than
    /// the cap goes in at its own 256 level; the neutral layer is the `(128, 128)` texel.
    #[test]
    fn the_normal_array_is_bc5_capped_and_neutral_when_empty() {
        let layers = [
            blocks("landscape_island_002_grassd_n", 512, PixelFormat::Bc5),
            neutral_normal("neutral a"),
        ];
        let stage = Stage::plan_normal(&layers, true, 8192).unwrap();
        assert_eq!((stage.side, stage.levels, stage.count), (256, 7, 2));
        assert_eq!(stage.form, Some(PixelFormat::Bc5));
        assert_eq!(stage.format(), wgpu::TextureFormat::Bc5RgUnorm);
        assert!(stage.normal);
        assert_eq!(
            stage.place,
            vec![(0, 0), (1, 6)],
            "a 512 map keeps its own 256 level at the array's level 0; the 4x4 neutral is level 6"
        );
        // BC5 is 16 bytes a block: 64 KiB of mip 0 a slice, and the whole chain is 87,376 B.
        assert_eq!(stage.bytes(), 2 * 87_376);
        // Without BC the array is linear RGBA8, never sRGB (a normal is a vector).
        let decoded = [rgba("n a", 256, [128, 128, 255, 255])];
        let linear = Stage::plan_normal(&decoded, false, 8192).unwrap();
        assert_eq!(linear.form, None);
        assert_eq!(linear.format(), wgpu::TextureFormat::Rgba8Unorm);
        // The neutral block decodes to the middle of both channels.
        let px = decode(PixelFormat::Bc5, &neutral_block());
        for p in px.chunks(4) {
            assert_eq!((p[0], p[1]), (128, 128));
        }
        // The neutral layer alone makes a small array; its own place is level 0.
        let only = Stage::plan_normal(&[neutral_normal("x")], true, 8192).unwrap();
        assert_eq!((only.side, only.count, only.place[0].1), (4, 1, 0));
    }
}
