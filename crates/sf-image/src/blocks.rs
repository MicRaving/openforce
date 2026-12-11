// SPDX-License-Identifier: GPL-3.0-or-later
//! The block-compressed image: the shipped payload's own surfaces, no decode.
//!
//! [`crate::dds`] decodes a `.dds` to RGBA8; this module instead keeps a BC1/BC2/BC3 file's
//! blocks exactly as stored, sliced one surface per mip level, so a GPU that supports the
//! block formats can sample the file's own data without a texel ever being decoded
//! (MODERNISATION T1). The mip surfaces are the file's own chain — no CPU re-mipping.
//!
//! What the decoded path does that this one cannot is stated where the renderer chooses:
//! [`crate::texprep`]'s cut-out bleed and alpha-weighted chain run on RGBA pixels, so a
//! texture with transparent texels (a leaf, a fence, a cobweb) stays on the decoded path
//! unless the caller decides otherwise. [`AlphaCoverage`] is the fact that choice reads: it
//! is scanned straight off the mip-0 blocks, without decoding a colour.

use crate::bytes::{le_u16_at, le_u32_at};
use crate::dds::{self, Dds};
use crate::dxt::{self, BLOCK_WIDTH};
use crate::{DecodedImage, PixelFormat};
use sf_core::error::{Error, ErrorKind, R};

/// Bytes per block: BC1 packs a 4×4 texel block into 8 bytes, BC2/BC3 into 16.
fn block_bytes(format: PixelFormat) -> Option<usize> {
    match format {
        PixelFormat::Bc1 => Some(8),
        PixelFormat::Bc2 | PixelFormat::Bc3 => Some(16),
        _ => None,
    }
}

/// Bytes per block of every block format, including the curated KTX2 ones (BC4 8, BC5/BC7 16):
/// what an upload's row stride is counted in.
pub fn block_bytes_of(format: PixelFormat) -> Option<usize> {
    match format {
        PixelFormat::Bc1 => Some(8),
        PixelFormat::Bc2 | PixelFormat::Bc3 => Some(16),
        PixelFormat::Bc4 => Some(8),
        PixelFormat::Bc5 | PixelFormat::Bc7 => Some(16),
        _ => None,
    }
}

/// The row alignment of a block upload (`wgpu`'s `COPY_BYTES_PER_ROW_ALIGNMENT`): a level's
/// rows are padded to it, and the padding is not read by the sampler.
pub const BLOCK_ROW_ALIGN: usize = 256;

/// Bytes one block-compressed surface of `width × height` occupies.
pub fn surface_bytes(width: u32, height: u32, format: PixelFormat) -> Option<usize> {
    let per_block = block_bytes(format)?;
    let blocks_x = width.div_ceil(BLOCK_WIDTH);
    let blocks_y = height.div_ceil(BLOCK_WIDTH);
    usize::try_from(blocks_x)
        .ok()?
        .checked_mul(usize::try_from(blocks_y).ok()?)?
        .checked_mul(per_block)
}

/// How the texels' alpha distributes, scanned off the mip-0 blocks.
///
/// This is what the renderer's rules read without decoding: the walkability check wants
/// [`AlphaCoverage::is_fully_opaque`], the blend promotion wants
/// [`AlphaCoverage::is_translucent_sheet`], and the cut-out classes that must stay on the
/// decoded path are exactly the ones with [`AlphaCoverage::holes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlphaCoverage {
    /// Some texel is fully transparent (alpha 0): a cut-out hole.
    pub holes: bool,
    /// Some texel is fully opaque (alpha 255).
    pub opaque: bool,
    /// Some texel is neither: BC2/BC3's partial alpha. BC1 has no such texel.
    pub partial: bool,
}

impl AlphaCoverage {
    /// Every texel is fully opaque: the decoded path would not have bled or faded anything.
    pub fn is_fully_opaque(self) -> bool {
        !self.holes && !self.partial
    }

    /// Some texel is drawn (alpha > 0) and none is fully opaque: `TextureData`'s translucent
    /// sheet, the blend the cobwebs are promoted to. "Drawn" is a partial texel — an
    /// all-holes texture draws nothing, exactly as the decoded scan's alpha test does.
    pub fn is_translucent_sheet(self) -> bool {
        !self.opaque && self.partial
    }
}

/// One mip surface: the level's dimensions and its block bytes, row-major, bottom level
/// first in [`BlockImage::levels`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockSurface {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// A block image as a KTX2 file of the same surfaces (zstd level `zstd_level`): the container a
/// curated folder ships, so a reader that only takes files (the streaming upload, PERF-01-RAM)
/// reads a block image the way the build's own source would have.
pub fn blocks_to_ktx2(blocks: &BlockImage, zstd_level: i32) -> crate::R<Vec<u8>> {
    let format = match blocks.format {
        PixelFormat::Bc7 => crate::ktx2::Ktx2Format::Bc7Srgb,
        PixelFormat::Bc5 => crate::ktx2::Ktx2Format::Bc5,
        PixelFormat::Bc4 => crate::ktx2::Ktx2Format::Bc4,
        other => {
            return Err(Error::new(ErrorKind::Unsupported)
                .context("ktx2")
                .context(format!("{} has no KTX2 form", other.label())))
        }
    };
    crate::ktx2::Ktx2Image {
        format,
        width: blocks.width,
        height: blocks.height,
        levels: blocks.levels.iter().map(|l| l.data.clone()).collect(),
        alpha: crate::ktx2::AlphaClass::of_rgba(&[]),
        verdicts: None,
    }
    .write(zstd_level)
}

impl BlockSurface {
    /// Block columns of this surface (the format packs 4×4 texels per block).
    pub fn blocks_x(&self) -> u32 {
        self.width.div_ceil(BLOCK_WIDTH)
    }

    /// Block rows of this surface.
    pub fn blocks_y(&self) -> u32 {
        self.height.div_ceil(BLOCK_WIDTH)
    }

    /// Bytes one row of blocks occupies — the upload stride.
    pub fn row_bytes(&self, block_bytes: usize) -> usize {
        (self.blocks_x() as usize) * block_bytes
    }
}

/// A block-compressed image: the file's own BC blocks, one surface per mip level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockImage {
    /// The block encoding, `Bc1`, `Bc2` or `Bc3`.
    pub format: PixelFormat,
    pub width: u32,
    pub height: u32,
    /// The mip surfaces, level 0 first; the count the header declared (1 when none).
    pub levels: Vec<BlockSurface>,
    /// The mip-0 texels' alpha distribution.
    pub alpha: AlphaCoverage,
}

impl BlockImage {
    /// Parse and slice a block-compressed `.dds`. A container that is not one of the three
    /// shipped block formats (a Targa, an uncompressed DDS, a cube map, a volume) is an
    /// `Unsupported` error naming why — the caller decodes those instead.
    pub fn parse(bytes: &[u8]) -> R<BlockImage> {
        Self::from_dds(&Dds::parse(bytes)?)
    }

    /// Slice an already parsed `.dds`.
    pub fn from_dds(dds: &Dds<'_>) -> R<BlockImage> {
        let format = dds.pixel_format()?;
        if block_bytes(format).is_none() {
            return Err(Error::new(ErrorKind::Unsupported)
                .context("dds")
                .context(format!(
                    "the pixel format ({}) has no block form to upload natively",
                    format.label()
                )));
        }
        if dds.header.is_cube_map() {
            return Err(Error::new(ErrorKind::Unsupported)
                .context("dds")
                .context("cube maps are not uploaded as blocks"));
        }
        if dds.header.depth > 1 {
            return Err(Error::new(ErrorKind::Unsupported)
                .context("dds")
                .context(format!("volume texture (depth {})", dds.header.depth)));
        }
        let (width, height) = (dds.header.width, dds.header.height);
        if width == 0 || height == 0 {
            return Err(Error::new(ErrorKind::Schema)
                .context("dds")
                .context(format!("zero dimension {width}x{height}")));
        }
        let levels = dds.header.mip_levels();
        if levels > dds::MAX_MIP_LEVELS {
            return Err(Error::new(ErrorKind::Limit).context("dds").context(format!(
                "{levels} mip levels exceeds the {}-level bound",
                dds::MAX_MIP_LEVELS
            )));
        }
        // The payload must hold every surface the chain names; the slice below proves it.
        let mut surfaces = Vec::with_capacity(levels as usize);
        let mut offset = 0usize;
        for level in 0..levels {
            let Some((w, h)) = dds.mip_dimensions(level) else {
                return Err(missing_level(level));
            };
            let bytes = surface_bytes(w, h, format)
                .ok_or_else(|| overflow(w, h, "surface size is not representable"))?;
            let end = offset
                .checked_add(bytes)
                .ok_or_else(|| overflow(w, h, "surface length overflows"))?;
            let data = dds
                .payload
                .get(offset..end)
                .ok_or_else(|| truncated(end, dds.payload.len()))?;
            surfaces.push(BlockSurface {
                width: w,
                height: h,
                data: data.to_vec(),
            });
            offset = end;
        }
        let alpha = surfaces
            .first()
            .map(|s| alpha_coverage(&s.data, s.width, s.height, format))
            .transpose()?
            .unwrap_or(AlphaCoverage {
                holes: false,
                opaque: false,
                partial: false,
            });
        Ok(BlockImage {
            format,
            width,
            height,
            levels: surfaces,
            alpha,
        })
    }

    /// Decode mip 0 to RGBA8 — the same texels `sf_image::decode` returns, paid only by the
    /// callers that truly need pixels (the bust, the tools). The file's own bytes stay put.
    pub fn decode_mip0(&self) -> R<DecodedImage> {
        let Some(surface) = self.levels.first() else {
            return Err(Error::new(ErrorKind::Schema)
                .context("dds")
                .context("the block image has no mip level"));
        };
        let mut pixels =
            vec![
                0u8;
                (surface.width as usize)
                    .checked_mul(surface.height as usize)
                    .and_then(|n| n.checked_mul(4))
                    .ok_or_else(|| overflow(surface.width, surface.height, "surface overflows"))?
            ];
        match self.format {
            PixelFormat::Bc1 => crate::dds::decode_blocks(
                &surface.data,
                surface.width,
                surface.height,
                8,
                crate::dxt::bc1_block,
                &mut pixels,
            )?,
            PixelFormat::Bc2 => crate::dds::decode_blocks(
                &surface.data,
                surface.width,
                surface.height,
                16,
                crate::dxt::bc2_block,
                &mut pixels,
            )?,
            PixelFormat::Bc3 => crate::dds::decode_blocks(
                &surface.data,
                surface.width,
                surface.height,
                16,
                crate::dxt::bc3_block,
                &mut pixels,
            )?,
            PixelFormat::Bc4 | PixelFormat::Bc5 | PixelFormat::Bc7 => {
                decode_modern(self.format, surface, &mut pixels)?
            }
            _ => {
                return Err(Error::new(ErrorKind::Unsupported)
                    .context("dds")
                    .context("the pixel format has no block decode"))
            }
        }
        Ok(DecodedImage {
            format: self.format,
            width: surface.width,
            height: surface.height,
            mip_levels: self.levels.len() as u32,
            faces: 1,
            pixels,
            raw: Vec::new(),
        })
    }

    /// Bytes the held surfaces occupy (the CPU cost of the shipped form).
    pub fn bytes(&self) -> usize {
        self.levels.iter().map(|s| s.data.len()).sum()
    }

    /// The levels as one buffer, each level's rows padded to [`BLOCK_ROW_ALIGN`] (the layout a
    /// GPU upload takes), plus each level's padded row stride in bytes. The surfaces are laid
    /// end to end in level order, so level `i` starts at the sum of the strides of the levels
    /// before it times their block rows. A renderer that reads a texture's bytes ahead of its
    /// build keeps them in this form ([`BlockImage::from_level_bytes`]).
    pub fn into_level_bytes(self) -> LevelBytes {
        let mut data = Vec::with_capacity(self.bytes());
        let mut strides = Vec::with_capacity(self.levels.len());
        for level in &self.levels {
            let row = (level.blocks_x() as usize) * block_bytes_of(self.format).unwrap_or(16);
            let stride = row.div_ceil(BLOCK_ROW_ALIGN) * BLOCK_ROW_ALIGN;
            strides.push(stride);
            if stride == row {
                data.extend_from_slice(&level.data);
            } else {
                for line in level.data.chunks(row.max(1)) {
                    data.extend_from_slice(line);
                    data.resize(data.len() + (stride - line.len()), 0);
                }
            }
        }
        LevelBytes {
            format: self.format,
            width: self.width,
            height: self.height,
            alpha: self.alpha,
            strides,
            data,
        }
    }

    /// The image [`BlockImage::into_level_bytes`] wrote: the levels sliced back out of the one
    /// buffer, the padding dropped.
    pub fn from_level_bytes(level_bytes: LevelBytes) -> R<BlockImage> {
        let LevelBytes {
            format,
            width,
            height,
            alpha,
            strides,
            data,
        } = level_bytes;
        let per_block = block_bytes_of(format)
            .ok_or_else(|| Error::new(ErrorKind::Unsupported).context("blocks"))?;
        let mut levels = Vec::with_capacity(strides.len());
        let mut offset = 0usize;
        for (i, stride) in strides.iter().enumerate() {
            let level = i as u32;
            let (w, h) = ((width >> level).max(1), (height >> level).max(1));
            let row = (w.div_ceil(BLOCK_WIDTH) as usize) * per_block;
            if *stride < row {
                return Err(Error::new(ErrorKind::Schema).context("block row stride"));
            }
            let rows = h.div_ceil(BLOCK_WIDTH) as usize;
            let mut level_data = Vec::with_capacity(row.saturating_mul(rows));
            for _ in 0..rows {
                let line = data
                    .get(offset..offset.saturating_add(row))
                    .ok_or_else(|| truncated(offset.saturating_add(row), data.len()))?;
                level_data.extend_from_slice(line);
                offset = offset.saturating_add(*stride);
            }
            levels.push(BlockSurface {
                width: w,
                height: h,
                data: level_data,
            });
        }
        Ok(BlockImage {
            format,
            width,
            height,
            levels,
            alpha,
        })
    }
}

/// A block image's levels in one buffer, rows padded to the upload's stride
/// ([`BlockImage::into_level_bytes`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelBytes {
    pub format: PixelFormat,
    pub width: u32,
    pub height: u32,
    pub alpha: AlphaCoverage,
    /// Each level's padded row stride, level 0 first.
    pub strides: Vec<usize>,
    /// The levels, end to end.
    pub data: Vec<u8>,
}

impl LevelBytes {
    /// Bytes held.
    pub fn bytes(&self) -> usize {
        self.data.len()
    }
}

/// A surface below this many texels decodes on the calling thread (starting threads would cost
/// more than the decode).
const PARALLEL_DECODE_TEXELS: usize = 256 * 256;

/// The most threads one surface's decode takes: the load's other jobs run beside it.
const DECODE_THREADS: usize = 8;

/// BC4/BC5/BC7 surface -> RGBA8 (the curated KTX2 forms; a consumer that needs CPU texels).
///
/// A large surface is decoded on several threads, each taking whole rows of blocks (the blocks
/// are independent, so the texels are the same as one thread's; PERF-01-83).
fn decode_modern(format: PixelFormat, surface: &BlockSurface, rgba8: &mut [u8]) -> R<()> {
    let (w, h) = (surface.width as usize, surface.height as usize);
    let threads = if w.saturating_mul(h) < PARALLEL_DECODE_TEXELS {
        1
    } else {
        std::thread::available_parallelism()
            .map_or(1, std::num::NonZeroUsize::get)
            .min(DECODE_THREADS)
    };
    decode_modern_on(format, surface, rgba8, threads)
}

/// [`decode_modern`] on `threads` threads (at least one).
fn decode_modern_on(
    format: PixelFormat,
    surface: &BlockSurface,
    rgba8: &mut [u8],
    threads: usize,
) -> R<()> {
    let (w, h) = (surface.width as usize, surface.height as usize);
    let block_rows = h.div_ceil(BLOCK_WIDTH as usize);
    let threads = threads.clamp(1, block_rows.max(1));
    if threads == 1 {
        return decode_rows(format, &surface.data, w, h, rgba8);
    }
    let block_bytes = if format == PixelFormat::Bc4 { 8 } else { 16 };
    // Whole block rows per thread; the last takes the remainder.
    let per_thread = block_rows.div_ceil(threads);
    let row_texels = per_thread.saturating_mul(BLOCK_WIDTH as usize);
    let row_data = per_thread
        .saturating_mul(w.div_ceil(BLOCK_WIDTH as usize))
        .saturating_mul(block_bytes);
    let out_bytes = row_texels.saturating_mul(w).saturating_mul(4);
    if out_bytes == 0 || row_data == 0 {
        return decode_rows(format, &surface.data, w, h, rgba8);
    }
    std::thread::scope(|scope| {
        let mut jobs = Vec::with_capacity(threads);
        let mut data = surface.data.as_slice();
        let mut first = 0usize;
        for out in rgba8.chunks_mut(out_bytes) {
            let height = h.saturating_sub(first).min(row_texels);
            let (mine, rest) = data.split_at(row_data.min(data.len()));
            data = rest;
            first = first.saturating_add(row_texels);
            jobs.push(scope.spawn(move || decode_rows(format, mine, w, height, out)));
        }
        for job in jobs {
            job.join().map_err(|_| {
                Error::new(ErrorKind::Parse)
                    .context("ktx2")
                    .context("a block decode thread stopped")
            })??;
        }
        Ok(())
    })
}

/// Decode `w`x`h` texels (whole rows of blocks from `data`) into `rgba8`.
fn decode_rows(format: PixelFormat, data: &[u8], w: usize, h: usize, rgba8: &mut [u8]) -> R<()> {
    let mut packed = vec![0u32; w.saturating_mul(h)];
    let done = match format {
        PixelFormat::Bc4 => texture2ddecoder::decode_bc4(data, w, h, &mut packed),
        PixelFormat::Bc5 => texture2ddecoder::decode_bc5(data, w, h, &mut packed),
        _ => texture2ddecoder::decode_bc7(data, w, h, &mut packed),
    };
    done.map_err(|e| {
        Error::new(ErrorKind::Parse)
            .context("ktx2")
            .context(format!("block decode: {e}"))
    })?;
    // The decoder packs 0xAARRGGBB.
    for (px, v) in rgba8.as_chunks_mut::<4>().0.iter_mut().zip(packed) {
        let [b, g, r, a] = v.to_le_bytes();
        // A BC5 block carries only x and y and no alpha: the decoder leaves the others at zero,
        // so a decoded normal map would have alpha 0 and any alpha-weighted mip chain below it
        // would zero its colour. A vector map is fully opaque (RENDER-01-R28-normbc5-1).
        let a = if format == PixelFormat::Bc5 { 255 } else { a };
        px.copy_from_slice(&[r, g, b, a]);
    }
    Ok(())
}

/// The mip-0 blocks' alpha distribution. The scan reads only alpha-carrying fields, so it is
/// far cheaper than a decode and never looks at colour.
fn alpha_coverage(data: &[u8], width: u32, height: u32, format: PixelFormat) -> R<AlphaCoverage> {
    let blocks_x = width.div_ceil(BLOCK_WIDTH);
    let blocks_y = height.div_ceil(BLOCK_WIDTH);
    let count = usize::try_from(blocks_x)
        .map_err(|_| overflow(width, height, "block count overflows"))?
        .checked_mul(
            usize::try_from(blocks_y)
                .map_err(|_| overflow(width, height, "block count overflows"))?,
        )
        .ok_or_else(|| overflow(width, height, "block count overflows"))?;
    let per_block = block_bytes(format).ok_or_else(|| {
        Error::new(ErrorKind::Unsupported)
            .context("dds")
            .context("the pixel format has no block form to scan")
    })?;
    let mut coverage = AlphaCoverage {
        holes: false,
        opaque: false,
        partial: false,
    };
    for i in 0..count {
        let start = i
            .checked_mul(per_block)
            .ok_or_else(|| overflow(width, height, "block offset overflows"))?;
        let end = start
            .checked_add(per_block)
            .ok_or_else(|| overflow(width, height, "block offset overflows"))?;
        let block = data
            .get(start..end)
            .ok_or_else(|| truncated(end, data.len()))?;
        match format {
            PixelFormat::Bc1 => {
                let (holes, opaque) = bc1_alpha(block)?;
                coverage.holes |= holes;
                coverage.opaque |= opaque;
            }
            PixelFormat::Bc2 => {
                let (holes, opaque, partial) = bc2_alpha(block);
                coverage.holes |= holes;
                coverage.opaque |= opaque;
                coverage.partial |= partial;
            }
            PixelFormat::Bc3 => {
                let (holes, opaque, partial) = bc3_alpha(block)?;
                coverage.holes |= holes;
                coverage.opaque |= opaque;
                coverage.partial |= partial;
            }
            _ => {
                return Err(Error::new(ErrorKind::Unsupported)
                    .context("dds")
                    .context("the pixel format has no block form to scan"))
            }
        }
    }
    Ok(coverage)
}

/// A BC1 block's `(has holes, has opaque texels)`: the one-bit-alpha form is detected from
/// the endpoints exactly as a texture unit does it.
fn bc1_alpha(block: &[u8]) -> R<(bool, bool)> {
    let c0 = le_u16_at(block, 0).ok_or_else(|| truncated(4, block.len()))?;
    let c1 = le_u16_at(block, 2).ok_or_else(|| truncated(4, block.len()))?;
    if c0 > c1 {
        return Ok((false, true));
    }
    let indices = le_u32_at(block, 4).ok_or_else(|| truncated(8, block.len()))?;
    let mut holes = false;
    let mut opaque = false;
    for i in 0..u32::BITS / 2 {
        match (indices >> (2 * i)) & 0x3 {
            0x3 => holes = true,
            _ => opaque = true,
        }
    }
    Ok((holes, opaque))
}

/// A BC2 block's alpha nibbles: 0 is a hole, 15 is opaque, anything between is partial.
fn bc2_alpha(block: &[u8]) -> (bool, bool, bool) {
    let mut coverage = (false, false, false);
    for byte in block.get(..8).unwrap_or(&[]) {
        for nibble in [byte & 0x0f, byte >> 4] {
            match nibble {
                0 => coverage.0 = true,
                15 => coverage.1 = true,
                _ => coverage.2 = true,
            }
        }
    }
    coverage
}

/// A BC3 block's alpha block, through the same eight-entry table the decode uses.
fn bc3_alpha(block: &[u8]) -> R<(bool, bool, bool)> {
    let a0 = block
        .first()
        .copied()
        .ok_or_else(|| truncated(2, block.len()))?;
    let a1 = block
        .get(1)
        .copied()
        .ok_or_else(|| truncated(2, block.len()))?;
    let table = dxt::alpha_table(a0, a1);
    let mut bits: u64 = 0;
    for (i, byte) in block
        .get(2..8)
        .ok_or_else(|| truncated(8, block.len()))?
        .iter()
        .enumerate()
    {
        bits |= u64::from(*byte) << (8 * i);
    }
    let mut coverage = (false, false, false);
    for i in 0..16u64 {
        let Some(value) = table.get(((bits >> (3 * i)) & 0x7) as usize) else {
            continue;
        };
        match value {
            0 => coverage.0 = true,
            255 => coverage.1 = true,
            _ => coverage.2 = true,
        }
    }
    Ok(coverage)
}

fn missing_level(level: u32) -> Error {
    Error::new(ErrorKind::Internal)
        .context("dds")
        .context(format!("mip level {level} is not in range"))
}

fn overflow(width: u32, height: u32, what: &str) -> Error {
    Error::new(ErrorKind::Limit)
        .context("dds")
        .context(format!("surface {width}x{height}: {what}"))
}

fn truncated(need: usize, have: usize) -> Error {
    Error::new(ErrorKind::Parse)
        .context("dds")
        .context(format!("truncated: need {need} bytes, have {have}"))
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
    use crate::dds::HEADER_BYTES;

    /// A 4×4 BC1 block's 8 bytes from endpoints and 2-bit indices.
    fn bc1_block(c0: u16, c1: u16, indices: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&c0.to_le_bytes());
        out.extend_from_slice(&c1.to_le_bytes());
        out.extend_from_slice(&indices.to_le_bytes());
        out
    }

    /// A 4×4 BC3 block: the alpha endpoints + 48 index bits, then a plain colour block.
    fn bc3_block(a0: u8, a1: u8, alpha_indices: u64) -> Vec<u8> {
        let mut out = vec![a0, a1];
        out.extend_from_slice(&alpha_indices.to_le_bytes()[..6]);
        out.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
        out
    }

    /// A minimal DDS header: the words from `flags` on, then the pixel format block.
    fn dds_bytes(width: u32, height: u32, mip_levels: u32, four_cc: &[u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"DDS ");
        out.extend_from_slice(&124u32.to_le_bytes());
        out.extend_from_slice(&0x0001_000fu32.to_le_bytes()); // caps|height|width|pixels
        out.extend_from_slice(&height.to_le_bytes());
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // pitch (not trusted for sizing)
        out.extend_from_slice(&0u32.to_le_bytes()); // depth
        out.extend_from_slice(&mip_levels.to_le_bytes());
        out.extend_from_slice(&[0u8; 44]); // reserved1
        out.extend_from_slice(&32u32.to_le_bytes()); // pixel format size
        out.extend_from_slice(&4u32.to_le_bytes()); // DDPF_FOURCC
        out.extend_from_slice(four_cc);
        out.extend_from_slice(&0u32.to_le_bytes()); // rgb bit count
        out.extend_from_slice(&[0u8; 16]); // masks
        out.extend_from_slice(&0x1000u32.to_le_bytes()); // caps
        out.extend_from_slice(&0u32.to_le_bytes()); // caps2 (no cube map)
        out.extend_from_slice(&0u32.to_le_bytes()); // caps3
        out.extend_from_slice(&0u32.to_le_bytes()); // caps4
        out.extend_from_slice(&0u32.to_le_bytes()); // reserved2
        out
    }

    #[test]
    fn a_bc1_chain_slices_per_level_and_classifies_opaque() {
        // 8×8 with two levels: mip 0 is 4 blocks (32 B), mip 1 is 1 block (8 B).
        let mut payload = Vec::new();
        for _ in 0..4 {
            payload.extend_from_slice(&bc1_block(0x0000, 0xffff, 0x0000_0000));
        }
        payload.extend_from_slice(&bc1_block(0x0000, 0xffff, 0x5555_5555));
        let mut bytes = dds_bytes(8, 8, 2, b"DXT1");
        bytes.extend_from_slice(&payload);
        let image = BlockImage::parse(&bytes).unwrap();
        assert_eq!(image.format, PixelFormat::Bc1);
        assert_eq!(image.width, 8);
        assert_eq!(image.height, 8);
        assert_eq!(image.levels.len(), 2);
        assert_eq!(image.levels[0].data.len(), 32);
        assert_eq!(image.levels[1].data.len(), 8);
        assert_eq!(image.levels[1].width, 4);
        assert_eq!(image.levels[1].height, 4);
        // c0 < c1 with no index 3: drawn, no holes — a native candidate.
        assert!(image.alpha.is_fully_opaque());
        assert!(!image.alpha.is_translucent_sheet());
    }

    #[test]
    fn a_bc1_cut_out_is_classified_by_its_indices() {
        // c0 <= c1 with index 3 in texel 0 only (the rest index 0): a hole next to opaque texels.
        let mut bytes = dds_bytes(4, 4, 0, b"DXT1");
        bytes.extend_from_slice(&bc1_block(0x0000, 0xffff, 0x3));
        let image = BlockImage::parse(&bytes).unwrap();
        assert_eq!(image.levels.len(), 1, "a zero mip count is one surface");
        assert!(image.alpha.holes && image.alpha.opaque);
        assert!(!image.alpha.is_fully_opaque());
        // c0 > c1 is the always-four-colour form: every texel drawn, however the indices look.
        let mut bytes = dds_bytes(4, 4, 0, b"DXT1");
        bytes.extend_from_slice(&bc1_block(0xffff, 0x0000, 0xffff_ffff));
        let image = BlockImage::parse(&bytes).unwrap();
        assert!(image.alpha.is_fully_opaque());
    }

    #[test]
    fn a_bc2_alpha_nibble_classifies_and_a_bc3_alpha_block_follows_the_table() {
        // BC2: nibbles 0 / 8 / 15 in one block: holes, partial and opaque all at once.
        let mut bytes = dds_bytes(4, 4, 0, b"DXT3");
        bytes.extend_from_slice(&[0x08, 0xf0, 0x0f, 0, 0, 0, 0, 0]);
        bytes.extend_from_slice(&bc1_block(0x0000, 0xffff, 0));
        let image = BlockImage::parse(&bytes).unwrap();
        assert!(image.alpha.holes && image.alpha.partial && image.alpha.opaque);
        assert!(
            !image.alpha.is_translucent_sheet(),
            "an opaque texel means not a sheet"
        );

        // BC3, a0 <= a1 with the extreme endpoints: index 6 is the table's 0 (hole), index 7
        // its 255 (opaque), and the unset texels read a0 = 0 — a hole, not a partial value.
        let mut bytes = dds_bytes(4, 4, 0, b"DXT5");
        // texel 0: 6, texel 1: 7
        let indices: u64 = (6) | (7 << 3);
        bytes.extend_from_slice(&bc3_block(0, 255, indices));
        let image = BlockImage::parse(&bytes).unwrap();
        assert!(image.alpha.holes, "index 6 with a0 <= a1 is the table's 0");
        assert!(
            image.alpha.opaque,
            "index 7 with a0 <= a1 is the table's 255"
        );
        assert!(!image.alpha.partial, "no texel decodes between 0 and 255");

        // BC3, a0 > a1: the six-entry form. a0 = 200 itself is a partial value, and so is
        // everything the table interpolates between 200 and 10 — nothing hits 0 or 255.
        let mut bytes = dds_bytes(4, 4, 0, b"DXT5");
        let indices: u64 = (2 << 3) | (3 << 6);
        bytes.extend_from_slice(&bc3_block(200, 10, indices));
        let image = BlockImage::parse(&bytes).unwrap();
        assert!(image.alpha.partial && !image.alpha.opaque && !image.alpha.holes);
        assert!(image.alpha.is_translucent_sheet());
    }

    /// A threaded decode writes the same texels as a one-thread decode, whatever the surface's
    /// size does to the split (block rows that do not divide, a width and height that are not
    /// multiples of four).
    #[test]
    fn a_threaded_block_decode_equals_the_single_thread_one() {
        let mut seed = 0x2545_f491_u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        };
        for format in [PixelFormat::Bc4, PixelFormat::Bc5, PixelFormat::Bc7] {
            let per_block = if format == PixelFormat::Bc4 { 8 } else { 16 };
            for (w, h) in [(4u32, 4u32), (64, 4), (70, 66), (256, 260), (13, 301)] {
                let blocks = (w.div_ceil(4) * h.div_ceil(4)) as usize;
                let surface = BlockSurface {
                    width: w,
                    height: h,
                    data: (0..blocks * per_block).map(|_| next()).collect(),
                };
                let mut one = vec![0u8; (w * h * 4) as usize];
                decode_modern_on(format, &surface, &mut one, 1).unwrap();
                for threads in [2, 3, 7, 64] {
                    let mut many = vec![0u8; one.len()];
                    decode_modern_on(format, &surface, &mut many, threads).unwrap();
                    assert!(one == many, "{format:?} {w}x{h} on {threads} threads");
                }
            }
        }
    }

    #[test]
    fn a_truncated_payload_is_an_error_and_a_tga_is_not_a_block_image() {
        let mut bytes = dds_bytes(8, 8, 2, b"DXT1");
        bytes.extend_from_slice(&[0u8; 20]); // needs 40
        let error = BlockImage::parse(&bytes).unwrap_err();
        assert!(format!("{error}").contains("truncated"), "{error}");

        let error = BlockImage::parse(&[0x20, 0x00, 0x02, 0x00]).unwrap_err();
        assert!(format!("{error}").contains("dds"), "{error}");
    }

    #[test]
    fn an_uncompressed_dds_is_refused_not_silently_sliced() {
        let mut bytes = dds_bytes(4, 4, 0, b"DXT1");
        // Rewrite the pixel format flags to DDPF_RGB with a 32-bit count.
        let at = HEADER_BYTES - 52 + 4; // the flags word of the pixel format block
        bytes[at..at + 4].copy_from_slice(&0x40u32.to_le_bytes());
        let at = HEADER_BYTES - 40; // rgb bit count
        bytes[at..at + 4].copy_from_slice(&32u32.to_le_bytes());
        let error = BlockImage::parse(&bytes).unwrap_err();
        assert!(format!("{error}").contains("no block form"), "{error}");
    }

    /// A BC5 block carries x and y and **no alpha**: the decoder leaves a normal map's alpha at 0,
    /// and an alpha-weighted mip chain below it would zero the colour (RENDER-01-R28-normbc5-1).
    /// The decode marks a BC5 texel fully opaque; the RGB texels stay the two channels.
    #[test]
    fn a_bc5_decode_is_opaque_and_keeps_its_two_channels() {
        // One BC5 block: both channels' endpoints 0 and 255, every index 0 -> every texel (0, 0).
        let mut data = vec![0u8; 16];
        data[0] = 255; // red channel endpoint 0
        data[1] = 0; // red channel endpoint 1
        data[8] = 255; // green channel endpoint 0
        data[9] = 0; // green channel endpoint 1
        let surface = BlockSurface {
            width: 4,
            height: 4,
            data,
        };
        let mut rgba = vec![0u8; 4 * 4 * 4];
        decode_rows(PixelFormat::Bc5, &surface.data, 4, 4, &mut rgba).unwrap();
        for px in rgba.as_chunks::<4>().0 {
            assert_eq!((px[0], px[1], px[2], px[3]), (255, 255, 0, 255), "{px:?}");
        }
    }

    #[test]
    fn decode_mip0_is_the_decoders_own_texels() {
        // 4×4 BC1, one block: endpoints black/white, indices 0..15 (0xaaaa... low half).
        let mut bytes = dds_bytes(4, 4, 0, b"DXT1");
        bytes.extend_from_slice(&bc1_block(
            0x0000,
            0xffff,
            0b11100100_00010001_00000000_00000000,
        ));
        let image = BlockImage::parse(&bytes).unwrap();
        let decoded = image.decode_mip0().unwrap();
        assert_eq!((decoded.width, decoded.height), (4, 4));
        assert_eq!(decoded.pixels.len(), 4 * 4 * 4);
        // The same bytes through the container decode must agree texel for texel.
        let container = crate::decode_dds(&bytes).unwrap();
        assert_eq!(decoded.pixels, container.pixels);
    }

    /// A BC7 image of `width x height` with a full chain, every level's bytes distinct.
    fn bc7_chain(width: u32, height: u32) -> BlockImage {
        let mut levels = Vec::new();
        let mut level = 0u32;
        loop {
            let (w, h) = ((width >> level).max(1), (height >> level).max(1));
            let n = (w.div_ceil(4) as usize) * (h.div_ceil(4) as usize) * 16;
            levels.push(BlockSurface {
                width: w,
                height: h,
                data: (0..n)
                    .map(|i| (i as u8).wrapping_add(level as u8))
                    .collect(),
            });
            if w == 1 && h == 1 {
                break;
            }
            level += 1;
        }
        BlockImage {
            format: PixelFormat::Bc7,
            width,
            height,
            levels,
            alpha: AlphaCoverage {
                holes: true,
                opaque: true,
                partial: false,
            },
        }
    }

    #[test]
    fn the_level_bytes_form_round_trips_and_pads_every_row() {
        // 68 blocks a row is 1088 bytes, already a multiple of 256; 20 blocks is 320 and needs
        // padding, so the chain holds both a padded and an unpadded level.
        for (w, h) in [(80u32, 80u32), (8, 8), (4, 4), (320, 160)] {
            let image = bc7_chain(w, h);
            let levels = image.levels.clone();
            let bytes = image.clone().into_level_bytes();
            for (i, level) in levels.iter().enumerate() {
                let row = level.blocks_x() as usize * 16;
                let stride = bytes.strides[i];
                assert_eq!(stride % BLOCK_ROW_ALIGN, 0, "level {i} is padded");
                assert!(stride >= row);
            }
            let back = BlockImage::from_level_bytes(bytes).unwrap();
            assert_eq!(back, image, "{w}x{h}");
        }
    }

    #[test]
    fn a_truncated_level_bytes_buffer_is_refused() {
        let mut bytes = bc7_chain(64, 64).into_level_bytes();
        let len = bytes.data.len();
        bytes.data.truncate(len / 2);
        assert!(BlockImage::from_level_bytes(bytes).is_err());
    }
}
