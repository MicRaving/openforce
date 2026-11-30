// SPDX-License-Identifier: GPL-3.0-or-later
//! The DirectDraw Surface writer: RGBA8 in, the formats the game's own reader takes out.
//!
//! The reader ([`crate::dds`]) knows four pixel formats because the corpus holds four: `DXT1`
//! (2,531 files), `DXT3` (1,563), `DXT5` (256) and uncompressed 32-bit true colour (71, masks
//! `R=0x00ff0000, G=0x0000ff00, B=0x000000ff`). This module writes exactly those four, so a
//! texture the editor produces is a file the engine would have shipped: a mod's
//! `texture/<stem>.dds` is what `sf-render` reads for a mesh's texture (`art.rs`, the install's
//! lookup), and a block file without transparent texels is uploaded as its own blocks and mip
//! chain rather than decoded and re-mipped (`RENDER-01-22`).
//!
//! # Which format a picture gets ([`choose_format`])
//!
//! * every texel opaque -> `DXT1` (BC1), the cheapest and the corpus's majority;
//! * every texel's alpha 0 or 255 -> `DXT3` (BC2), whose four-bit explicit alpha holds a cut-out
//!   edge exactly while the colour block keeps all four colours (BC1's one-bit form would drop
//!   to three colours);
//! * any other alpha -> `DXT5` (BC3), interpolated alpha.
//!
//! Uncompressed BGRA8 is offered for a caller with no block budget; the import path does not
//! choose it.
//!
//! # The chain and the header
//!
//! [`mip_chain`] halves the picture with a 2x2 box filter down to 1x1. The header carries the
//! standard DirectX words (caps `TEXTURE`, plus `MIPMAP`/`COMPLEX` when the chain has more than
//! one level) and a pitch/linear size of the mip-0 surface, which is what the corpus's writer
//! did for block formats. None of the writer quirks the reader tolerates (`caps3 = "DDSX"`,
//! `rgb_bit_count = 256` on `DXT3`) is reproduced: they carry no information a reader uses.
//!
//! # Encoders
//!
//! The block encoders are this module's own, because `sf-assets`' curated encoders (BC4/BC5/BC7)
//! sit above this crate and cannot be called from it. They share the decoder's palette
//! ([`crate::dxt::colour_table`], [`crate::dxt::alpha_table`]), so an encoded block decodes to
//! the texels the encoder scored. Endpoints are the block's colour bounding box quantised to
//! 5:6:5; indices are the nearest palette entry. That is the straightforward encoder, not the
//! exhaustive one: the round-trip tests state the error it leaves. A BC1 block interpolates
//! along one line, so the error is bounded by about half the block's colour span plus the
//! 5:6:5 step (8); content that varies in two directions across one 4x4 block cannot be exact
//! in any BC1 encoding, and the tests use gentle ramps to state the bound they assert.

use crate::dds::{DdsHeader, DdsPixelFormat, HEADER_BYTES, MAGIC, MAX_MIP_LEVELS};
use crate::dxt::{alpha_table, colour_table, BLOCK_PIXELS, BLOCK_WIDTH};
use sf_core::error::{Error, ErrorKind, R};

/// `DDSD_CAPS`.
const DDSD_CAPS: u32 = 0x0000_0001;
/// `DDSD_HEIGHT`.
const DDSD_HEIGHT: u32 = 0x0000_0002;
/// `DDSD_WIDTH`.
const DDSD_WIDTH: u32 = 0x0000_0004;
/// `DDSD_PITCH`: the uncompressed surface's row pitch.
const DDSD_PITCH: u32 = 0x0000_0008;
/// `DDSD_PIXELFORMAT`.
const DDSD_PIXELFORMAT: u32 = 0x0000_1000;
/// `DDSD_MIPMAPCOUNT`.
const DDSD_MIPMAPCOUNT: u32 = 0x0002_0000;
/// `DDSD_LINEARSIZE`: a block-compressed surface's total size.
const DDSD_LINEARSIZE: u32 = 0x0008_0000;

/// `DDSCAPS_COMPLEX`.
const DDSCAPS_COMPLEX: u32 = 0x0000_0008;
/// `DDSCAPS_TEXTURE`.
const DDSCAPS_TEXTURE: u32 = 0x0000_1000;
/// `DDSCAPS_MIPMAP`.
const DDSCAPS_MIPMAP: u32 = 0x0040_0000;

/// `DDPF_ALPHAPIXELS`.
const DDPF_ALPHAPIXELS: u32 = 0x0000_0001;
/// `DDPF_FOURCC`.
const DDPF_FOURCC: u32 = 0x0000_0004;
/// `DDPF_RGB`.
const DDPF_RGB: u32 = 0x0000_0040;

/// The channel masks the corpus's uncompressed files carry (R, G, B, A), which put the bytes in
/// memory in `B, G, R, A` order.
pub const BGRA8_MASKS: [u32; 4] = [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000];

/// The sanity bound the reader applies to a dimension.
const MAX_DIMENSION: u32 = 1 << 15;

/// The encodings this writer produces: the four the game's reader accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DdsWriteFormat {
    /// `DXT1`: 8 bytes per 4x4 block, opaque (four colours).
    Bc1,
    /// `DXT3`: 16 bytes per block, four-bit explicit alpha and four colours.
    Bc2,
    /// `DXT5`: 16 bytes per block, interpolated alpha and four colours.
    Bc3,
    /// Uncompressed 32-bit true colour through [`BGRA8_MASKS`].
    Bgra8,
}

impl DdsWriteFormat {
    /// The FourCC a block format declares; `None` for the uncompressed one.
    pub fn four_cc(self) -> Option<[u8; 4]> {
        match self {
            DdsWriteFormat::Bc1 => Some(*b"DXT1"),
            DdsWriteFormat::Bc2 => Some(*b"DXT3"),
            DdsWriteFormat::Bc3 => Some(*b"DXT5"),
            DdsWriteFormat::Bgra8 => None,
        }
    }

    /// Whether the payload is block-compressed.
    pub fn is_block_compressed(self) -> bool {
        self != DdsWriteFormat::Bgra8
    }

    /// A short name for a summary line.
    pub fn label(self) -> &'static str {
        match self {
            DdsWriteFormat::Bc1 => "DXT1",
            DdsWriteFormat::Bc2 => "DXT3",
            DdsWriteFormat::Bc3 => "DXT5",
            DdsWriteFormat::Bgra8 => "BGRA8",
        }
    }
}

/// The encoding a picture needs: BC1 when it is opaque, BC2 when its alpha is only 0 or 255,
/// BC3 otherwise. Judged on the texels `rgba` holds.
pub fn choose_format(rgba: &[u8]) -> DdsWriteFormat {
    let mut has_holes = false;
    let mut translucent = false;
    for texel in rgba.as_chunks::<4>().0 {
        let alpha = texel.get(3).copied().unwrap_or(255);
        if alpha != 255 {
            has_holes = true;
            if alpha != 0 {
                translucent = true;
            }
        }
    }
    if translucent {
        DdsWriteFormat::Bc3
    } else if has_holes {
        DdsWriteFormat::Bc2
    } else {
        DdsWriteFormat::Bc1
    }
}

/// The texel count of a surface, or `None` when the size is out of bounds.
fn texel_count(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return None;
    }
    usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)
}

/// The 4x4 block count of a surface, or `None` when the size is out of bounds.
fn block_grid(width: u32, height: u32) -> Option<(u32, u32)> {
    texel_count(width, height)?;
    Some((width.div_ceil(BLOCK_WIDTH), height.div_ceil(BLOCK_WIDTH)))
}

/// The payload bytes one surface of `format` occupies, or `None` when the size does not fit.
fn surface_bytes(width: u32, height: u32, format: DdsWriteFormat) -> Option<usize> {
    let texels = texel_count(width, height)?;
    if format == DdsWriteFormat::Bgra8 {
        return texels.checked_mul(4);
    }
    let (bx, by) = block_grid(width, height)?;
    let blocks = usize::try_from(bx)
        .ok()?
        .checked_mul(usize::try_from(by).ok()?)?;
    blocks.checked_mul(if format == DdsWriteFormat::Bc1 { 8 } else { 16 })
}

fn bad(message: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Schema)
        .context("dds write")
        .context(message.to_string())
}

fn too_big(width: u32, height: u32) -> Error {
    Error::new(ErrorKind::Limit)
        .context("dds write")
        .context(format!(
            "{width}x{height} is outside the 1..={MAX_DIMENSION} texel bound"
        ))
}

/// One texel of `rgba` (clamped to the surface), opaque when it is not there.
fn texel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let at = (y as usize)
        .checked_mul(width as usize)
        .and_then(|row| row.checked_add(x as usize))
        .and_then(|i| i.checked_mul(4));
    match at.and_then(|i| rgba.get(i..i + 4)) {
        Some([r, g, b, a]) => [*r, *g, *b, *a],
        _ => [0, 0, 0, 255],
    }
}

/// The sixteen texels of the block at (`bx`, `by`), edge texels repeated into a partial block.
fn gather(rgba: &[u8], width: u32, height: u32, bx: u32, by: u32) -> [[u8; 4]; BLOCK_PIXELS] {
    std::array::from_fn(|i| {
        let x = (bx * BLOCK_WIDTH + (i as u32 % BLOCK_WIDTH)).min(width - 1);
        let y = (by * BLOCK_WIDTH + (i as u32 / BLOCK_WIDTH)).min(height - 1);
        texel(rgba, width, x, y)
    })
}

/// A channel quantised to 5 bits, rounding half up.
fn q5(value: u8) -> u16 {
    ((u32::from(value) * 31 + 127) / 255) as u16
}

/// A channel quantised to 6 bits, rounding half up.
fn q6(value: u8) -> u16 {
    ((u32::from(value) * 63 + 127) / 255) as u16
}

/// Three 8-bit channels packed as 5:6:5.
fn pack565(rgb: [u8; 3]) -> u16 {
    let [r, g, b] = rgb;
    (q5(r) << 11) | (q6(g) << 5) | q5(b)
}

/// The bounding box of the texels that matter, as two 5:6:5 endpoints (low, high).
///
/// `skip_holes` leaves texels of alpha below 128 out (BC1's transparent mode interpolates only
/// the drawn colours). An empty selection is black on both ends.
fn endpoints(texels: &[[u8; 4]; BLOCK_PIXELS], skip_holes: bool) -> (u16, u16) {
    let mut lo: Option<[u8; 3]> = None;
    let mut hi: Option<[u8; 3]> = None;
    for texel in texels {
        if skip_holes && texel.get(3).copied().unwrap_or(255) < 128 {
            continue;
        }
        let Some([r, g, b]) = texel.get(..3) else {
            continue;
        };
        let rgb = [*r, *g, *b];
        lo = Some(match lo {
            None => rgb,
            Some(l) => [l[0].min(rgb[0]), l[1].min(rgb[1]), l[2].min(rgb[2])],
        });
        hi = Some(match hi {
            None => rgb,
            Some(h) => [h[0].max(rgb[0]), h[1].max(rgb[1]), h[2].max(rgb[2])],
        });
    }
    match (lo, hi) {
        (Some(lo), Some(hi)) => (pack565(lo), pack565(hi)),
        _ => (0, 0),
    }
}

/// The squared RGB distance between two texels.
fn distance(a: [u8; 4], b: [u8; 4]) -> u32 {
    [0, 1, 2]
        .into_iter()
        .map(|c| {
            let x = u32::from(a.get(c).copied().unwrap_or(0));
            let y = u32::from(b.get(c).copied().unwrap_or(0));
            x.abs_diff(y).pow(2)
        })
        .sum()
}

/// The 2-bit index of the palette entry nearest to `texel`, over the first `entries` entries.
fn nearest(palette: &[[u8; 4]; 4], texel: [u8; 4], entries: usize) -> u64 {
    let mut best = (u32::MAX, 0u64);
    for (index, entry) in palette.iter().take(entries).enumerate() {
        let d = distance(*entry, texel);
        if d < best.0 {
            best = (d, index as u64);
        }
    }
    best.1
}

/// The 3-bit index of the entry nearest to `value` in an eight-entry alpha palette.
fn nearest_alpha(palette: &[u8; 8], value: u8) -> u64 {
    let mut best = (u32::MAX, 0u64);
    for (index, entry) in palette.iter().enumerate() {
        let d = u32::from(*entry).abs_diff(u32::from(value));
        if d < best.0 {
            best = (d, index as u64);
        }
    }
    best.1
}

/// The eight bytes of a colour block: the two 5:6:5 endpoints, then the six index bytes.
fn colour_bytes(c0: u16, c1: u16, bits: u64) -> [u8; 8] {
    let mut out = [0u8; 8];
    let words = [c0 as u8, (c0 >> 8) as u8, c1 as u8, (c1 >> 8) as u8];
    for (slot, byte) in out.iter_mut().zip(words) {
        *slot = byte;
    }
    let indices = bits.to_le_bytes();
    for (slot, byte) in out.iter_mut().skip(4).zip(indices) {
        *slot = byte;
    }
    out
}

/// A four-colour block: the texels' bounding box, and each texel's nearest palette entry.
fn four_colour_block(texels: &[[u8; 4]; BLOCK_PIXELS]) -> [u8; 8] {
    let (c0, c1) = endpoints(texels, false);
    let palette = colour_table(c0, c1, false);
    let mut bits = 0u64;
    for (i, texel) in texels.iter().enumerate() {
        bits |= nearest(&palette, *texel, 4) << (2 * i);
    }
    colour_bytes(c0, c1, bits)
}

/// A BC1 block: four colours when every texel is drawn, the three-colour form with index 3
/// transparent when a texel's alpha is below 128.
fn bc1_block(texels: &[[u8; 4]; BLOCK_PIXELS]) -> [u8; 8] {
    if !texels
        .iter()
        .any(|t| t.get(3).copied().unwrap_or(255) < 128)
    {
        // The four-colour form needs colour₀ above colour₁, so the bounding box's high end is
        // colour₀; a flat block is nudged instead.
        let (lo, hi) = endpoints(texels, false);
        let (mut c0, mut c1) = (hi, lo);
        if c0 <= c1 {
            if c0 == u16::MAX {
                c1 = c0 - 1;
            } else {
                c0 += 1;
            }
        }
        return four_colour_block_with(texels, c0, c1);
    }
    let (mut c0, mut c1) = endpoints(texels, true);
    // The three-colour form is the one whose first endpoint is not above the second.
    if c0 > c1 {
        std::mem::swap(&mut c0, &mut c1);
    }
    let palette = colour_table(c0, c1, true);
    let mut bits = 0u64;
    for (i, texel) in texels.iter().enumerate() {
        let index = if texel.get(3).copied().unwrap_or(255) < 128 {
            3
        } else {
            nearest(&palette, *texel, 3)
        };
        bits |= index << (2 * i);
    }
    colour_bytes(c0, c1, bits)
}

/// [`four_colour_block`] with the endpoints already chosen (BC1's flat-block nudge needs them).
fn four_colour_block_with(texels: &[[u8; 4]; BLOCK_PIXELS], c0: u16, c1: u16) -> [u8; 8] {
    let palette = colour_table(c0, c1, false);
    let mut bits = 0u64;
    for (i, texel) in texels.iter().enumerate() {
        bits |= nearest(&palette, *texel, 4) << (2 * i);
    }
    colour_bytes(c0, c1, bits)
}

/// A BC2 block: eight bytes of four-bit alpha, then a four-colour block.
fn bc2_block(texels: &[[u8; 4]; BLOCK_PIXELS]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (pair, slot) in out.iter_mut().take(8).enumerate() {
        let nibble = |at: usize| {
            let a = texels
                .get(at)
                .and_then(|t| t.get(3))
                .copied()
                .unwrap_or(255);
            ((u32::from(a) * 15 + 127) / 255) as u8
        };
        *slot = (nibble(pair * 2 + 1) << 4) | nibble(pair * 2);
    }
    for (slot, byte) in out.iter_mut().skip(8).zip(four_colour_block(texels)) {
        *slot = byte;
    }
    out
}

/// A BC3 block: the alpha endpoints and 3-bit indices, then a four-colour block.
fn bc3_block(texels: &[[u8; 4]; BLOCK_PIXELS]) -> [u8; 16] {
    let alpha = |t: &[u8; 4]| t.get(3).copied().unwrap_or(255);
    let a0 = texels.iter().map(alpha).max().unwrap_or(0);
    let a1 = texels.iter().map(alpha).min().unwrap_or(0);
    let palette = alpha_table(a0, a1);
    let mut bits = 0u64;
    for (i, texel) in texels.iter().enumerate() {
        bits |= nearest_alpha(&palette, alpha(texel)) << (3 * i);
    }
    let mut out = [0u8; 16];
    for (slot, byte) in out.iter_mut().zip([a0, a1]) {
        *slot = byte;
    }
    let indices = bits.to_le_bytes();
    for (slot, byte) in out.iter_mut().skip(2).take(6).zip(indices) {
        *slot = byte;
    }
    for (slot, byte) in out.iter_mut().skip(8).zip(four_colour_block(texels)) {
        *slot = byte;
    }
    out
}

/// One surface's payload: the blocks, or the pixels, in the file's own order.
fn encode_surface(rgba: &[u8], width: u32, height: u32, format: DdsWriteFormat) -> R<Vec<u8>> {
    let texels = texel_count(width, height).ok_or_else(|| too_big(width, height))?;
    let needed = texels
        .checked_mul(4)
        .ok_or_else(|| too_big(width, height))?;
    if rgba.len() != needed {
        return Err(bad(format!(
            "{width}x{height} needs {needed} bytes, {} given",
            rgba.len()
        )));
    }
    let capacity = surface_bytes(width, height, format).ok_or_else(|| too_big(width, height))?;
    if format == DdsWriteFormat::Bgra8 {
        let mut out = Vec::with_capacity(capacity);
        for texel in rgba.as_chunks::<4>().0 {
            let [r, g, b, a] = *texel;
            out.extend_from_slice(&[b, g, r, a]);
        }
        return Ok(out);
    }
    let (blocks_x, blocks_y) = block_grid(width, height).ok_or_else(|| too_big(width, height))?;
    let mut out = Vec::with_capacity(capacity);
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let block = gather(rgba, width, height, bx, by);
            match format {
                DdsWriteFormat::Bc1 => out.extend_from_slice(&bc1_block(&block)),
                DdsWriteFormat::Bc2 => out.extend_from_slice(&bc2_block(&block)),
                _ => out.extend_from_slice(&bc3_block(&block)),
            }
        }
    }
    Ok(out)
}

/// The 124-byte header for a surface of `format` with `level_count` mip surfaces.
fn header(width: u32, height: u32, format: DdsWriteFormat, level_count: u32) -> R<DdsHeader> {
    let mip0 = surface_bytes(width, height, format).ok_or_else(|| too_big(width, height))?;
    let mut flags = DDSD_CAPS | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PIXELFORMAT;
    let pitch_or_linear_size = if format.is_block_compressed() {
        flags |= DDSD_LINEARSIZE;
        u32::try_from(mip0).map_err(|_| too_big(width, height))?
    } else {
        flags |= DDSD_PITCH;
        width.checked_mul(4).ok_or_else(|| too_big(width, height))?
    };
    if level_count > 1 {
        flags |= DDSD_MIPMAPCOUNT;
    }
    let caps = DDSCAPS_TEXTURE
        | if level_count > 1 {
            DDSCAPS_COMPLEX | DDSCAPS_MIPMAP
        } else {
            0
        };
    let pixel_format = match format {
        DdsWriteFormat::Bgra8 => DdsPixelFormat {
            size: 32,
            flags: DDPF_RGB | DDPF_ALPHAPIXELS,
            four_cc: [0; 4],
            rgb_bit_count: 32,
            masks: BGRA8_MASKS,
        },
        block => DdsPixelFormat {
            size: 32,
            flags: DDPF_FOURCC,
            four_cc: block.four_cc().unwrap_or([0; 4]),
            rgb_bit_count: 0,
            masks: [0; 4],
        },
    };
    Ok(DdsHeader {
        size: 124,
        flags,
        height,
        width,
        pitch_or_linear_size,
        depth: 0,
        mip_map_count: level_count,
        reserved1: [0; 11],
        pixel_format,
        caps,
        caps2: 0,
        caps3: 0,
        caps4: 0,
        reserved2: 0,
        dx10: None,
    })
}

/// A 2x2 box-filtered half-size copy of a level (a 1-wide axis averages one texel).
fn downsample(rgba: &[u8], width: u32, height: u32) -> (u32, u32, Vec<u8>) {
    let (out_w, out_h) = ((width / 2).max(1), (height / 2).max(1));
    let mut out = Vec::with_capacity(out_w as usize * out_h as usize * 4);
    for y in 0..out_h {
        for x in 0..out_w {
            let mut sums = [0u32; 4];
            let mut count = 0u32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let sx = (x * 2 + dx).min(width - 1);
                    let sy = (y * 2 + dy).min(height - 1);
                    let t = texel(rgba, width, sx, sy);
                    for (sum, channel) in sums.iter_mut().zip(t) {
                        *sum += u32::from(channel);
                    }
                    count += 1;
                }
            }
            for sum in sums {
                out.push(((sum + count / 2) / count) as u8);
            }
        }
    }
    (out_w, out_h, out)
}

/// The mip chain of an RGBA8 picture: level 0 as given, then each half size down to 1x1.
pub fn mip_chain(rgba: &[u8], width: u32, height: u32) -> R<Vec<(u32, u32, Vec<u8>)>> {
    let texels = texel_count(width, height).ok_or_else(|| too_big(width, height))?;
    let needed = texels
        .checked_mul(4)
        .ok_or_else(|| too_big(width, height))?;
    if rgba.len() != needed {
        return Err(bad(format!(
            "{width}x{height} needs {needed} bytes, {} given",
            rgba.len()
        )));
    }
    let mut levels = vec![(width, height, rgba.to_vec())];
    while levels.len() < MAX_MIP_LEVELS as usize {
        let Some((w, h)) = levels.last().map(|(w, h, _)| (*w, *h)) else {
            break;
        };
        if w == 1 && h == 1 {
            break;
        }
        let next = match levels.last() {
            Some((_, _, pixels)) => downsample(pixels, w, h).2,
            None => break,
        };
        levels.push(((w / 2).max(1), (h / 2).max(1), next));
    }
    Ok(levels)
}

/// Encode a mip chain (level 0 first, each level its half size) as a `.dds` file.
///
/// The chain must be the surface's own sizes: level `n` is `max(1, width >> n)` by
/// `max(1, height >> n)` ([`mip_chain`] builds exactly that). Every level holds `width * height *
/// 4` RGBA8 bytes for its own size.
pub fn encode_dds(levels: &[(u32, u32, Vec<u8>)], format: DdsWriteFormat) -> R<Vec<u8>> {
    let Some((width, height, _)) = levels.first() else {
        return Err(bad("a DDS needs at least one mip level"));
    };
    let (width, height) = (*width, *height);
    if levels.len() > MAX_MIP_LEVELS as usize {
        return Err(Error::new(ErrorKind::Limit)
            .context("dds write")
            .context(format!(
                "{} mip levels exceeds the {MAX_MIP_LEVELS}-level bound",
                levels.len()
            )));
    }
    for (level, (w, h, _)) in levels.iter().enumerate() {
        let shift = u32::try_from(level).unwrap_or(u32::MAX);
        let expected = ((width >> shift).max(1), (height >> shift).max(1));
        if (*w, *h) != expected {
            return Err(bad(format!(
                "mip level {level} is {}x{}, the chain's size is {}x{}",
                w, h, expected.0, expected.1
            )));
        }
    }
    let mut payload = Vec::new();
    for (w, h, pixels) in levels {
        payload.extend(encode_surface(pixels, *w, *h, format)?);
    }
    let count = u32::try_from(levels.len()).map_err(|_| too_big(width, height))?;
    let header = header(width, height, format, count)?;
    let mut out = Vec::with_capacity(HEADER_BYTES + payload.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&header.encode());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Encode an RGBA8 picture as a `.dds` file, with its mip chain when `with_mips`.
pub fn write_dds(
    rgba: &[u8],
    width: u32,
    height: u32,
    format: DdsWriteFormat,
    with_mips: bool,
) -> R<Vec<u8>> {
    if with_mips {
        encode_dds(&mip_chain(rgba, width, height)?, format)
    } else {
        let texels = texel_count(width, height).ok_or_else(|| too_big(width, height))?;
        let needed = texels
            .checked_mul(4)
            .ok_or_else(|| too_big(width, height))?;
        if rgba.len() != needed {
            return Err(bad(format!(
                "{width}x{height} needs {needed} bytes, {} given",
                rgba.len()
            )));
        }
        encode_dds(&[(width, height, rgba.to_vec())], format)
    }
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
    use crate::{dds::Dds, decode_dds};

    /// A `w x h` RGBA picture built from `f(x, y)`.
    fn picture(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            for x in 0..w {
                out.extend_from_slice(&f(x, y));
            }
        }
        out
    }

    fn within(a: &[u8], b: &[u8], tolerance: u8) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= tolerance)
    }

    #[test]
    fn an_opaque_picture_survives_bc1_with_the_formats_own_rounding() {
        let source = picture(16, 16, |x, y| {
            [200 - (x as u8) * 3, 40 + (y as u8) * 4, 120, 255]
        });
        assert_eq!(choose_format(&source), DdsWriteFormat::Bc1);
        let bytes = write_dds(&source, 16, 16, DdsWriteFormat::Bc1, false).unwrap();
        let decoded = decode_dds(&bytes).unwrap();
        assert_eq!((decoded.width, decoded.height), (16, 16));
        assert_eq!(decoded.pixels.len(), source.len());
        // 5:6:5 endpoints and four interpolated levels: 12 per channel covers a smooth ramp.
        assert!(within(&decoded.pixels, &source, 12), "BC1 is too lossy");
        for texel in decoded.pixels.as_chunks::<4>().0 {
            assert_eq!(texel[3], 255, "an opaque picture stays opaque");
        }
    }

    #[test]
    fn a_cut_out_goes_to_bc2_and_keeps_its_holes() {
        let source = picture(8, 8, |x, _| {
            if x == 3 {
                [0, 0, 0, 0]
            } else {
                [230, 190, 30, 255]
            }
        });
        assert_eq!(choose_format(&source), DdsWriteFormat::Bc2);
        let bytes = write_dds(&source, 8, 8, DdsWriteFormat::Bc2, false).unwrap();
        let parsed = Dds::parse(&bytes).unwrap();
        assert_eq!(parsed.pixel_format().unwrap(), crate::PixelFormat::Bc2);
        let decoded = decode_dds(&bytes).unwrap();
        for (i, (got, want)) in decoded
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(source.as_chunks::<4>().0)
            .enumerate()
        {
            assert_eq!(got[3], want[3], "alpha of texel {i}");
            if want[3] == 255 {
                assert!(within(&got[..3], &want[..3], 8), "colour of texel {i}");
            }
        }
    }

    #[test]
    fn translucent_alpha_goes_to_bc3_and_keeps_its_ramp() {
        let source = picture(8, 8, |x, y| [90, 90, 90, (x * 36 + y) as u8]);
        assert_eq!(choose_format(&source), DdsWriteFormat::Bc3);
        let bytes = write_dds(&source, 8, 8, DdsWriteFormat::Bc3, true).unwrap();
        let parsed = Dds::parse(&bytes).unwrap();
        assert_eq!(parsed.pixel_format().unwrap(), crate::PixelFormat::Bc3);
        let decoded = decode_dds(&bytes).unwrap();
        for (i, (got, want)) in decoded
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(source.as_chunks::<4>().0)
            .enumerate()
        {
            // Eight alpha levels over a 36-step range: one step is 36, half of it is 18.
            assert!(got[3].abs_diff(want[3]) <= 18, "alpha of texel {i}");
        }
    }

    #[test]
    fn the_mip_chain_halves_to_one_texel_and_the_reader_takes_every_level() {
        let source = picture(16, 8, |x, y| [(x * 6) as u8, (y * 6) as u8, 7, 255]);
        let levels = mip_chain(&source, 16, 8).unwrap();
        let dims: Vec<(u32, u32)> = levels.iter().map(|l| (l.0, l.1)).collect();
        assert_eq!(dims, vec![(16, 8), (8, 4), (4, 2), (2, 1), (1, 1)]);
        let bytes = encode_dds(&levels, DdsWriteFormat::Bc1).unwrap();
        let parsed = Dds::parse(&bytes).unwrap();
        assert_eq!(parsed.header.mip_levels(), 5);
        assert_eq!(parsed.header.mip_map_count, 5);
        // The whole payload is the chain's, with nothing left over.
        assert_eq!(
            parsed.total_surface_bytes().unwrap() as usize,
            parsed.payload.len()
        );
        let image = crate::BlockImage::parse(&bytes).unwrap();
        assert_eq!(image.levels.len(), 5);
        assert_eq!(
            image
                .levels
                .iter()
                .map(|l| (l.width, l.height))
                .collect::<Vec<_>>(),
            dims
        );
        let decoded = image.decode_mip0().unwrap();
        assert!(within(&decoded.pixels, &source, 20));
    }

    #[test]
    fn a_single_level_file_declares_one_mip_and_an_uncompressed_file_is_exact() {
        let source = picture(4, 4, |x, y| [x as u8 * 20, y as u8 * 20, 99, 200]);
        let bytes = write_dds(&source, 4, 4, DdsWriteFormat::Bgra8, false).unwrap();
        let parsed = Dds::parse(&bytes).unwrap();
        assert_eq!(parsed.header.mip_levels(), 1);
        assert_eq!(parsed.header.pixel_format.masks, BGRA8_MASKS);
        assert_eq!(
            parsed.pixel_format().unwrap(),
            crate::PixelFormat::Masked { bits: 32 }
        );
        let decoded = decode_dds(&bytes).unwrap();
        assert_eq!(decoded.pixels, source, "BGRA8 is lossless");
    }

    #[test]
    fn a_partial_block_and_a_thin_surface_are_edge_clamped() {
        let source = picture(6, 2, |x, y| [(x * 6) as u8, (y * 6) as u8, 10, 255]);
        let bytes = write_dds(&source, 6, 2, DdsWriteFormat::Bc1, true).unwrap();
        let parsed = Dds::parse(&bytes).unwrap();
        assert_eq!(parsed.header.mip_levels(), 3);
        let decoded = decode_dds(&bytes).unwrap();
        assert_eq!((decoded.width, decoded.height), (6, 2));
        assert!(within(&decoded.pixels, &source, 20));
    }

    #[test]
    fn out_of_range_sizes_and_wrong_byte_counts_are_errors() {
        assert!(write_dds(&[0; 4], 0, 4, DdsWriteFormat::Bc1, false).is_err());
        assert!(write_dds(&[0; 4], 4, 4, DdsWriteFormat::Bc1, false).is_err());
        assert!(write_dds(&[0; 16], 4, 4, DdsWriteFormat::Bc1, false).is_err());
        assert!(write_dds(&[0; 64], 4, 4, DdsWriteFormat::Bc1, true).is_ok());
        assert!(write_dds(&[0; 4], 1 << 16, 1, DdsWriteFormat::Bc1, false).is_err());
        assert!(encode_dds(&[], DdsWriteFormat::Bc1).is_err());
        let level = (4u32, 4u32, vec![0u8; 4 * 4 * 4]);
        assert!(encode_dds(&[level.clone(), level], DdsWriteFormat::Bc1).is_err());
    }

    #[test]
    fn the_format_choice_follows_the_alpha_classes() {
        assert_eq!(
            choose_format(&[1, 2, 3, 255].repeat(4)),
            DdsWriteFormat::Bc1
        );
        assert_eq!(
            choose_format(&[[1, 2, 3, 255], [1, 2, 3, 0]].concat()),
            DdsWriteFormat::Bc2
        );
        assert_eq!(
            choose_format(&[[1, 2, 3, 40], [1, 2, 3, 0]].concat()),
            DdsWriteFormat::Bc3
        );
    }
}
