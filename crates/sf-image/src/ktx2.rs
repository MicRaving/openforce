// SPDX-License-Identifier: GPL-3.0-or-later
//! KTX2 containers for OpenForce's curated textures (`docs/spec/ASSETS-02-CURATED.md`).
//!
//! The converter (`sfkit assets.convert`) writes every texture of the install as a KTX2 file
//! holding BC7 (colour, sRGB), BC5 (two-channel normals) or BC4 (single channel) blocks with a
//! full mip chain, each level zstd-compressed (`supercompressionScheme` 2). This module is the
//! container only: it reads such a file into per-level block bytes the GPU takes as they are,
//! and writes one from encoded levels. No pixel is encoded or filtered here.
//!
//! Layout (KTX 2.0 specification, sections 2-3): 80-byte header, the level index (level 0
//! first, 24 bytes each), the data format descriptor, the key/value data, then the level
//! payloads **smallest level first**, each 16-byte aligned. Only 2D, one layer, one face.
//!
//! The reader accepts exactly what the writer emits (the three formats, no supercompression or
//! zstd) and refuses everything else with `Unsupported`; it never panics on input and bounds
//! every length before allocating.

use crate::{AlphaCoverage, BlockImage, BlockSurface, PixelFormat};
use sf_core::error::{Error, ErrorKind, R};

/// The twelve-byte file identifier.
pub const IDENTIFIER: [u8; 12] = [
    0xAB, b'K', b'T', b'X', b' ', b'2', b'0', 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
];

/// The alpha at or below which a decoded BC7 texel counts as alpha 0 (ASSETS-02, RENDER-01-03).
///
/// The engine's alpha test draws every texel above 0. BC7's alpha endpoints share a p-bit with
/// the colour in the modes that carry alpha, so a texel the source holds at 0 decodes to 1..4 in
/// a block that mixes colours; drawn at full opacity those are the stray pixels around branches
/// and decals. A curated BC7 texture is therefore tested against this floor instead of 0, and the
/// converter's check reads "drawn" the same way. Source texels at 1..=4 (the faintest edge) are
/// the price; the alpha-blended sheets keep them at their own opacity.
pub const BC7_ALPHA_FLOOR: u8 = 4;

/// Most mip levels accepted (a 16384-wide texture has 15).
pub const MAX_LEVELS: u32 = 16;
/// Largest side accepted.
pub const MAX_SIDE: u32 = 16384;

const HEADER_BYTES: usize = 80;
const LEVEL_INDEX_BYTES: usize = 24;
const SUPERCOMPRESSION_ZSTD: u32 = 2;
const LEVEL_ALIGN: usize = 16;

/// The block formats the converter writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ktx2Format {
    /// `VK_FORMAT_BC7_SRGB_BLOCK` (146): colour with alpha.
    Bc7Srgb,
    /// `VK_FORMAT_BC5_UNORM_BLOCK` (143): two channels (tangent-space normals).
    Bc5,
    /// `VK_FORMAT_BC4_UNORM_BLOCK` (139): one channel.
    Bc4,
}

impl Ktx2Format {
    /// The Vulkan format number the header carries.
    pub fn vk_format(self) -> u32 {
        match self {
            Ktx2Format::Bc7Srgb => 146,
            Ktx2Format::Bc5 => 143,
            Ktx2Format::Bc4 => 139,
        }
    }

    fn from_vk(vk: u32) -> Option<Ktx2Format> {
        [Ktx2Format::Bc7Srgb, Ktx2Format::Bc5, Ktx2Format::Bc4]
            .into_iter()
            .find(|f| f.vk_format() == vk)
    }

    /// Bytes per 4x4 block.
    pub fn block_bytes(self) -> usize {
        match self {
            Ktx2Format::Bc4 => 8,
            _ => 16,
        }
    }

    /// The matching [`PixelFormat`].
    pub fn pixel_format(self) -> PixelFormat {
        match self {
            Ktx2Format::Bc7Srgb => PixelFormat::Bc7,
            Ktx2Format::Bc5 => PixelFormat::Bc5,
            Ktx2Format::Bc4 => PixelFormat::Bc4,
        }
    }

    /// Bytes one `width x height` level occupies.
    pub fn level_bytes(self, width: u32, height: u32) -> Option<usize> {
        let blocks = (width.div_ceil(4) as usize).checked_mul(height.div_ceil(4) as usize)?;
        blocks.checked_mul(self.block_bytes())
    }

    /// The Khronos data-format colour model, and the sample list `(offset bit, length bit,
    /// channel)` of the one block.
    fn descriptor(self) -> (u8, &'static [(u16, u8, u8)]) {
        match self {
            Ktx2Format::Bc7Srgb => (134, &[(0, 127, 0)]),
            Ktx2Format::Bc5 => (132, &[(0, 63, 0), (64, 63, 1)]),
            Ktx2Format::Bc4 => (131, &[(0, 63, 0)]),
        }
    }
}

/// The alpha class of the source, kept as key/value `OFAlpha` so the loader needs no scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaClass {
    /// Every texel opaque.
    Opaque,
    /// Fully opaque and fully transparent texels, nothing between (leaves, fences).
    CutOut,
    /// Some partial alpha.
    Translucent,
    /// Some partial alpha and no opaque texel (cobwebs).
    Sheet,
}

impl AlphaClass {
    fn label(self) -> &'static str {
        match self {
            AlphaClass::Opaque => "opaque",
            AlphaClass::CutOut => "cutout",
            AlphaClass::Translucent => "translucent",
            AlphaClass::Sheet => "sheet",
        }
    }

    fn from_label(s: &str) -> Option<AlphaClass> {
        [
            AlphaClass::Opaque,
            AlphaClass::CutOut,
            AlphaClass::Translucent,
            AlphaClass::Sheet,
        ]
        .into_iter()
        .find(|c| c.label() == s)
    }

    /// The classification of RGBA8 texels' alpha.
    pub fn of_rgba(rgba: &[u8]) -> AlphaClass {
        let (mut holes, mut opaque, mut partial) = (false, false, false);
        for px in rgba.as_chunks::<4>().0 {
            match px[3] {
                0 => holes = true,
                255 => opaque = true,
                _ => partial = true,
            }
        }
        match (holes, opaque, partial) {
            (_, false, true) => AlphaClass::Sheet,
            (_, _, true) => AlphaClass::Translucent,
            (true, _, false) => AlphaClass::CutOut,
            _ => AlphaClass::Opaque,
        }
    }

    /// The coverage the block scan would report for this class.
    pub fn coverage(self) -> AlphaCoverage {
        match self {
            AlphaClass::Opaque => AlphaCoverage {
                holes: false,
                opaque: true,
                partial: false,
            },
            AlphaClass::CutOut => AlphaCoverage {
                holes: true,
                opaque: true,
                partial: false,
            },
            AlphaClass::Translucent => AlphaCoverage {
                holes: false,
                opaque: true,
                partial: true,
            },
            AlphaClass::Sheet => AlphaCoverage {
                holes: false,
                opaque: false,
                partial: true,
            },
        }
    }
}

/// A KTX2 texture: block bytes per level, level 0 first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ktx2Image {
    pub format: Ktx2Format,
    pub width: u32,
    pub height: u32,
    /// Uncompressed block bytes of each level, level 0 first.
    pub levels: Vec<Vec<u8>>,
    pub alpha: AlphaClass,
    /// The texel-only verdicts (`black_sheet`, `ground_decal`), written as the `OFVerdicts` key
    /// when the converter knows them: a streamed texture reads them without a decode
    /// (PERF-01-RAM). `None` writes no key.
    pub verdicts: Option<(bool, bool)>,
}

fn bad(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Parse)
        .context("ktx2")
        .context(msg.into())
}

fn unsupported(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Unsupported)
        .context("ktx2")
        .context(msg.into())
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(s.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    let s = b.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes(s.try_into().ok()?))
}

fn align(n: usize, to: usize) -> usize {
    n.div_ceil(to) * to
}

/// Mip level `level`'s side for a base side.
pub fn level_side(base: u32, level: u32) -> u32 {
    (base >> level.min(31)).max(1)
}

/// How many levels a full chain of `width x height` has.
pub fn full_level_count(width: u32, height: u32) -> u32 {
    32 - width.max(height).max(1).leading_zeros()
}

impl Ktx2Image {
    /// Whether `bytes` starts like a KTX2 file.
    pub fn is_ktx2(bytes: &[u8]) -> bool {
        bytes.starts_with(&IDENTIFIER)
    }

    /// The file's format and mip 0 size, read off the header: no level is inflated (the shape a
    /// streaming load needs before it reads the file, PERF-01-RAM).
    pub fn shape(bytes: &[u8]) -> R<(Ktx2Format, u32, u32)> {
        Self::shape_with_alpha(bytes).map(|(f, w, h, _)| (f, w, h))
    }

    /// [Ktx2Image::shape] with the alpha class the file's key/value data declares (the
    /// verdicts a streamed texture carries before any texel is read; PERF-01-RAM).
    /// The number of mip levels a KTX2 file declares (0 when it is not one): the levels a
    /// streamed upload writes against the file's own (PERF-01-RAM's mip check).
    pub fn shape_levels(bytes: &[u8]) -> Option<u32> {
        if !Self::is_ktx2(bytes) {
            return None;
        }
        u32_at(bytes, 40)
    }

    pub fn shape_with_alpha(bytes: &[u8]) -> R<(Ktx2Format, u32, u32, AlphaClass)> {
        if !Self::is_ktx2(bytes) {
            return Err(bad("no KTX2 identifier"));
        }
        let field = |at: usize| u32_at(bytes, at).ok_or_else(|| bad("truncated header"));
        let vk = field(12)?;
        let (width, height, depth) = (field(20)?, field(24)?, field(28)?);
        let (layers, faces, level_count, scheme) = (field(32)?, field(36)?, field(40)?, field(44)?);
        let format = Ktx2Format::from_vk(vk)
            .ok_or_else(|| unsupported(format!("vkFormat {vk} is not BC7 sRGB, BC5 or BC4")))?;
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(bad(format!("dimensions {width}x{height}")));
        }
        if depth > 1 || layers > 1 || faces > 1 {
            return Err(unsupported("only 2D single-layer single-face textures"));
        }
        if level_count == 0 || level_count > MAX_LEVELS {
            return Err(bad(format!("{level_count} levels")));
        }
        if scheme != 0 && scheme != SUPERCOMPRESSION_ZSTD {
            return Err(unsupported(format!("supercompression scheme {scheme}")));
        }
        Ok((format, width, height, alpha_of(bytes)))
    }

    /// [`Ktx2Image::parse`] with only mip 0 inflated: for a consumer that reads no other level
    /// (the effect layers, the CPU decodes; PERF-01-RAM). The other levels are left out.
    pub fn parse_mip0(bytes: &[u8]) -> R<Ktx2Image> {
        let mut image = Self::parse_levels(bytes, 1)?;
        image.levels.truncate(1);
        Ok(image)
    }

    /// Read a KTX2 file written by [`Ktx2Image::write`] (or an equivalent tool).
    pub fn parse(bytes: &[u8]) -> R<Ktx2Image> {
        Self::parse_levels(bytes, MAX_LEVELS)
    }

    /// [`Ktx2Image::parse`] for the first `levels` levels only (the rest of the file is not
    /// inflated).
    fn parse_levels(bytes: &[u8], levels_wanted: u32) -> R<Ktx2Image> {
        if !Self::is_ktx2(bytes) {
            return Err(bad("no KTX2 identifier"));
        }
        let field = |at: usize| u32_at(bytes, at).ok_or_else(|| bad("truncated header"));
        let vk = field(12)?;
        let (width, height, depth) = (field(20)?, field(24)?, field(28)?);
        let (layers, faces, level_count, scheme) = (field(32)?, field(36)?, field(40)?, field(44)?);
        let format = Ktx2Format::from_vk(vk)
            .ok_or_else(|| unsupported(format!("vkFormat {vk} is not BC7 sRGB, BC5 or BC4")))?;
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(bad(format!("dimensions {width}x{height}")));
        }
        if depth > 1 || layers > 1 || faces > 1 {
            return Err(unsupported("only 2D single-layer single-face textures"));
        }
        if level_count == 0 || level_count > MAX_LEVELS {
            return Err(bad(format!("{level_count} levels")));
        }
        if scheme != 0 && scheme != SUPERCOMPRESSION_ZSTD {
            return Err(unsupported(format!("supercompression scheme {scheme}")));
        }
        let kvd_off = field(56)? as usize;
        let kvd_len = field(60)? as usize;
        let alpha = kvd_off
            .checked_add(kvd_len)
            .and_then(|end| bytes.get(kvd_off..end))
            .map_or(AlphaClass::Opaque, read_alpha);
        let mut levels = Vec::with_capacity(level_count as usize);
        for level in 0..level_count.min(levels_wanted) {
            let at = HEADER_BYTES + level as usize * LEVEL_INDEX_BYTES;
            let off = u64_at(bytes, at).ok_or_else(|| bad("truncated level index"))? as usize;
            let len = u64_at(bytes, at + 8).ok_or_else(|| bad("truncated level index"))? as usize;
            let raw_len =
                u64_at(bytes, at + 16).ok_or_else(|| bad("truncated level index"))? as usize;
            let want = format
                .level_bytes(level_side(width, level), level_side(height, level))
                .ok_or_else(|| bad("level size overflows"))?;
            if raw_len != want {
                return Err(bad(format!(
                    "level {level} declares {raw_len} bytes, the format needs {want}"
                )));
            }
            let stored = off
                .checked_add(len)
                .and_then(|end| bytes.get(off..end))
                .ok_or_else(|| bad(format!("level {level} lies outside the file")))?;
            let data = if scheme == SUPERCOMPRESSION_ZSTD {
                zstd::bulk::decompress(stored, want)
                    .map_err(|e| bad(format!("level {level} zstd: {e}")))?
            } else {
                stored.to_vec()
            };
            if data.len() != want {
                return Err(bad(format!(
                    "level {level} holds {} bytes, expected {want}",
                    data.len()
                )));
            }
            levels.push(data);
        }
        Ok(Ktx2Image {
            format,
            width,
            height,
            levels,
            alpha,
            verdicts: None,
        })
    }

    /// Serialise with zstd level `zstd_level` (3 is a good size/speed point).
    pub fn write(&self, zstd_level: i32) -> R<Vec<u8>> {
        let count = self.levels.len() as u32;
        if count == 0 || count > MAX_LEVELS {
            return Err(bad(format!("{count} levels")));
        }
        let mut packed = Vec::with_capacity(self.levels.len());
        for (i, data) in self.levels.iter().enumerate() {
            let want = self
                .format
                .level_bytes(
                    level_side(self.width, i as u32),
                    level_side(self.height, i as u32),
                )
                .ok_or_else(|| bad("level size overflows"))?;
            if data.len() != want {
                return Err(bad(format!(
                    "level {i} has {} bytes, needs {want}",
                    data.len()
                )));
            }
            packed.push(
                zstd::bulk::compress(data, zstd_level)
                    .map_err(|e| bad(format!("level {i} zstd: {e}")))?,
            );
        }
        let dfd = self.data_format_descriptor();
        let kvd = key_values(self.alpha, self.verdicts);
        let index_end = HEADER_BYTES + self.levels.len() * LEVEL_INDEX_BYTES;
        let dfd_off = index_end;
        let kvd_off = align(dfd_off + dfd.len(), 4);
        let mut cursor = align(kvd_off + kvd.len(), LEVEL_ALIGN);
        // Smallest level first in the file.
        let mut offsets = vec![0usize; packed.len()];
        for (slot, data) in offsets.iter_mut().zip(&packed).rev() {
            *slot = cursor;
            cursor = align(cursor + data.len(), LEVEL_ALIGN);
        }
        let mut out = vec![0u8; cursor];
        let mut put = |at: usize, data: &[u8]| {
            if let Some(dst) = out.get_mut(at..at + data.len()) {
                dst.copy_from_slice(data);
            }
        };
        put(0, &IDENTIFIER);
        for (at, value) in [
            (12, self.format.vk_format()),
            (16, 1), // typeSize
            (20, self.width),
            (24, self.height),
            (28, 0),
            (32, 0),
            (36, 1),
            (40, count),
            (44, SUPERCOMPRESSION_ZSTD),
            (48, dfd_off as u32),
            (52, dfd.len() as u32),
            (56, kvd_off as u32),
            (60, kvd.len() as u32),
        ] {
            put(at, &value.to_le_bytes());
        }
        // sgdByteOffset / sgdByteLength stay 0.
        for (i, ((data, &offset), raw)) in packed.iter().zip(&offsets).zip(&self.levels).enumerate()
        {
            let at = HEADER_BYTES + i * LEVEL_INDEX_BYTES;
            put(at, &(offset as u64).to_le_bytes());
            put(at + 8, &(data.len() as u64).to_le_bytes());
            put(at + 16, &(raw.len() as u64).to_le_bytes());
            put(offset, data);
        }
        put(dfd_off, &dfd);
        put(kvd_off, &kvd);
        Ok(out)
    }

    fn data_format_descriptor(&self) -> Vec<u8> {
        let (model, samples) = self.format.descriptor();
        let block_size = 24 + 16 * samples.len() as u32;
        let total = 4 + block_size;
        let mut d = Vec::with_capacity(total as usize);
        d.extend_from_slice(&total.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes()); // vendor Khronos, type basic
        d.extend_from_slice(&(2u32 | (block_size << 16)).to_le_bytes()); // version 1.3 (2), size
        let transfer: u32 = if self.format == Ktx2Format::Bc7Srgb {
            2
        } else {
            1
        };
        d.extend_from_slice(&(u32::from(model) | (1 << 8) | (transfer << 16)).to_le_bytes());
        d.extend_from_slice(&[3, 3, 0, 0]); // 4x4x1 block, stored minus one
        d.extend_from_slice(&[self.format.block_bytes() as u8, 0, 0, 0, 0, 0, 0, 0]);
        for &(offset, length, channel) in samples {
            d.extend_from_slice(&offset.to_le_bytes());
            d.push(length);
            d.push(channel);
            d.extend_from_slice(&[0, 0, 0, 0]);
            d.extend_from_slice(&0u32.to_le_bytes());
            d.extend_from_slice(&u32::MAX.to_le_bytes());
        }
        d
    }

    /// The image as the renderer's [`BlockImage`]: the same block bytes, the levels sliced.
    pub fn into_block_image(self) -> BlockImage {
        let (w, h) = (self.width, self.height);
        let alpha = match self.format {
            Ktx2Format::Bc7Srgb => self.alpha.coverage(),
            _ => AlphaClass::Opaque.coverage(),
        };
        let levels = self
            .levels
            .into_iter()
            .enumerate()
            .map(|(i, data)| BlockSurface {
                width: level_side(w, i as u32),
                height: level_side(h, i as u32),
                data,
            })
            .collect();
        BlockImage {
            format: self.format.pixel_format(),
            width: w,
            height: h,
            levels,
            alpha,
        }
    }
}

/// The key/value block: `KTXwriter` and `OFAlpha`, sorted by key (the specification's rule).
/// The texel verdicts a converted file carries as its `OFVerdicts` key (`black_sheet` and
/// `ground_decal` as `0`/`1`, comma-separated): a streamed texture reads them without a decode
/// (PERF-01-RAM). The other verdicts follow from the alpha class.
pub fn verdicts_of(bytes: &[u8]) -> Option<crate::TexelVerdicts> {
    if !Ktx2Image::is_ktx2(bytes) {
        return None;
    }
    let kvd_off = u32_at(bytes, 56)? as usize;
    let kvd_len = u32_at(bytes, 60)? as usize;
    let kvd = bytes.get(kvd_off..kvd_off.checked_add(kvd_len)?)?;
    let mut at = 0usize;
    while let Some(len) = u32_at(kvd, at).map(|l| l as usize) {
        let entry = at
            .checked_add(4)
            .and_then(|s| s.checked_add(len).and_then(|e| kvd.get(s..e)))?;
        let mut parts = entry.splitn(2, |b| *b == 0);
        if parts.next() == Some(b"OFVerdicts".as_slice()) {
            let value = parts.next().unwrap_or(&[]);
            let value = value.strip_suffix(&[0]).unwrap_or(value);
            let text = std::str::from_utf8(value).ok()?;
            let (black, decal) = text.split_once(',')?;
            let alpha = alpha_of(bytes).coverage();
            return Some(crate::TexelVerdicts {
                fully_opaque: !alpha.holes && !alpha.partial,
                translucent_sheet: !alpha.opaque && alpha.partial,
                cut_out: alpha.holes && alpha.opaque && !alpha.partial,
                ground_decal: decal.trim() == "1",
                black_sheet: black.trim() == "1",
            });
        }
        at = align(at + 4 + len, 4);
    }
    None
}

fn key_values(alpha: AlphaClass, verdicts: Option<(bool, bool)>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut entries = vec![
        ("KTXwriter", "OpenForce sfkit assets.convert".to_string()),
        ("OFAlpha", alpha.label().to_string()),
    ];
    if let Some((black, decal)) = verdicts {
        entries.push((
            "OFVerdicts",
            format!("{},{}", u8::from(black), u8::from(decal)),
        ));
    }
    for (key, value) in entries {
        let value = value.as_str();
        let len = key.len() + 1 + value.len() + 1;
        out.extend_from_slice(&(len as u32).to_le_bytes());
        out.extend_from_slice(key.as_bytes());
        out.push(0);
        out.extend_from_slice(value.as_bytes());
        out.push(0);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    out
}

/// The alpha class a KTX2 file's key/value data declares (one reader for the header probe and
/// the full parse).
fn alpha_of(bytes: &[u8]) -> AlphaClass {
    let kvd_off = u32_at(bytes, 56).map(|v| v as usize).unwrap_or(0);
    let kvd_len = u32_at(bytes, 60).map(|v| v as usize).unwrap_or(0);
    kvd_off
        .checked_add(kvd_len)
        .and_then(|end| bytes.get(kvd_off..end))
        .map_or(AlphaClass::Opaque, read_alpha)
}

fn read_alpha(kvd: &[u8]) -> AlphaClass {
    let mut at = 0usize;
    while let Some(len) = u32_at(kvd, at).map(|l| l as usize) {
        let Some(entry) = at
            .checked_add(4)
            .and_then(|s| s.checked_add(len).and_then(|e| kvd.get(s..e)))
        else {
            break;
        };
        let mut parts = entry.splitn(2, |b| *b == 0);
        if parts.next() == Some(b"OFAlpha") {
            let value = parts.next().unwrap_or(&[]);
            let value = value.strip_suffix(&[0]).unwrap_or(value);
            if let Some(class) = std::str::from_utf8(value)
                .ok()
                .and_then(AlphaClass::from_label)
            {
                return class;
            }
        }
        at = align(at + 4 + len, 4);
    }
    AlphaClass::Opaque
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// The converter's `OFVerdicts` key: written when the verdicts are known, read back without
    /// a decode, and absent when they are not (PERF-01-RAM).
    #[test]
    fn the_verdicts_key_round_trips_and_is_absent_when_unknown() {
        let mut image = sample(Ktx2Format::Bc7Srgb, 8, 8, AlphaClass::CutOut);
        assert!(
            verdicts_of(&image.write(1).unwrap()).is_none(),
            "no key, no verdicts"
        );
        image.verdicts = Some((true, false));
        let read = verdicts_of(&image.write(1).unwrap()).unwrap_or(crate::TexelVerdicts {
            fully_opaque: false,
            translucent_sheet: false,
            cut_out: false,
            ground_decal: false,
            black_sheet: false,
        });
        assert!(read.black_sheet);
        assert!(!read.ground_decal);
        assert!(read.cut_out, "the alpha class still answers the rest");
        assert!(!read.fully_opaque);
    }

    fn sample(format: Ktx2Format, w: u32, h: u32, alpha: AlphaClass) -> Ktx2Image {
        let count = full_level_count(w, h);
        let levels = (0..count)
            .map(|i| {
                let n = format
                    .level_bytes(level_side(w, i), level_side(h, i))
                    .unwrap_or(0);
                (0..n)
                    .map(|b| (b as u32).wrapping_mul(31).wrapping_add(i) as u8)
                    .collect()
            })
            .collect();
        Ktx2Image {
            format,
            width: w,
            height: h,
            levels,
            alpha,
            verdicts: None,
        }
    }

    #[test]
    fn every_format_round_trips_with_its_alpha_class() {
        for (format, alpha) in [
            (Ktx2Format::Bc7Srgb, AlphaClass::CutOut),
            (Ktx2Format::Bc7Srgb, AlphaClass::Sheet),
            (Ktx2Format::Bc5, AlphaClass::Opaque),
            (Ktx2Format::Bc4, AlphaClass::Opaque),
        ] {
            for (w, h) in [(256, 256), (64, 16), (4, 4), (1, 1), (100, 36)] {
                let image = sample(format, w, h, alpha);
                let bytes = image.write(3).unwrap();
                assert!(Ktx2Image::is_ktx2(&bytes));
                assert_eq!(
                    Ktx2Image::parse(&bytes).unwrap(),
                    image,
                    "{format:?} {w}x{h}"
                );
            }
        }
    }

    #[test]
    fn level_payloads_sit_smallest_first_and_aligned() {
        let bytes = sample(Ktx2Format::Bc7Srgb, 64, 64, AlphaClass::Opaque)
            .write(1)
            .unwrap();
        let off = |l: usize| u64_at(&bytes, HEADER_BYTES + l * LEVEL_INDEX_BYTES).unwrap();
        assert!(off(6) < off(5) && off(1) < off(0));
        assert!((0..7).all(|l| off(l) % 16 == 0));
        assert_eq!(u32_at(&bytes, 12), Some(146));
        assert_eq!(u32_at(&bytes, 44), Some(2));
    }

    #[test]
    fn a_block_image_keeps_the_levels() {
        let image = sample(Ktx2Format::Bc7Srgb, 32, 16, AlphaClass::Opaque);
        let blocks = image.clone().into_block_image();
        assert_eq!(blocks.format, PixelFormat::Bc7);
        assert_eq!(blocks.levels.len(), 6);
        assert_eq!((blocks.levels[1].width, blocks.levels[1].height), (16, 8));
        assert_eq!(blocks.levels[0].data, image.levels[0]);
        assert!(blocks.alpha.is_fully_opaque());
    }

    #[test]
    fn damaged_files_are_refused_not_panicked_on() {
        let good = sample(Ktx2Format::Bc5, 32, 32, AlphaClass::Opaque)
            .write(1)
            .unwrap();
        assert!(Ktx2Image::parse(&good[..40]).is_err());
        assert!(Ktx2Image::parse(&[]).is_err());
        for cut in [79, 100, good.len() - 40] {
            assert!(Ktx2Image::parse(&good[..cut]).is_err(), "cut at {cut}");
        }
        let mut wrong = good.clone();
        wrong[12..16].copy_from_slice(&37u32.to_le_bytes()); // RGBA8
        assert_eq!(
            Ktx2Image::parse(&wrong).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
        let mut huge = good.clone();
        huge[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Ktx2Image::parse(&huge).is_err());
        let mut garbage = good;
        let n = garbage.len();
        for b in &mut garbage[n - 40..] {
            *b ^= 0x5a;
        }
        let _ = Ktx2Image::parse(&garbage);
    }

    #[test]
    fn the_alpha_class_reads_the_texels() {
        let px = |a: &[u8]| a.iter().flat_map(|&a| [9, 9, 9, a]).collect::<Vec<u8>>();
        assert_eq!(AlphaClass::of_rgba(&px(&[255, 255])), AlphaClass::Opaque);
        assert_eq!(AlphaClass::of_rgba(&px(&[255, 0])), AlphaClass::CutOut);
        assert_eq!(
            AlphaClass::of_rgba(&px(&[255, 128])),
            AlphaClass::Translucent
        );
        assert_eq!(AlphaClass::of_rgba(&px(&[0, 128])), AlphaClass::Sheet);
        assert!(AlphaClass::Sheet.coverage().is_translucent_sheet());
        assert!(!AlphaClass::CutOut.coverage().is_fully_opaque());
    }
}
