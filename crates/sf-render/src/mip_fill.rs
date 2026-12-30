// SPDX-License-Identifier: GPL-3.0-or-later
//! The mip levels a streamed texture's file does not carry (ours, blackrect152).
//!
//! The streaming load (PERF-01-RAM) creates each texture's GPU placeholder from the file's
//! *shape* before any texel is read, with the whole block chain its size allows
//! ([`full_block_levels`]): a 2048x2048 BC1 texture gets 10 levels. The fill then writes the
//! file's own levels. A file that ships fewer levels than that - a mod's DDS saved without mips
//! (Resurrection 3.0: 2,404 of its 4,333 DDS files carry one level) - left every lower level as
//! wgpu created it: zeroed, and a zeroed BC1 block is opaque black. Seen from the game camera the
//! sampler reads those levels, so the Greyfell monument, its floor decal and the figures in mod
//! armour drew as black silhouettes (the "black rectangle"); a close camera, or the non-streamed
//! load (which creates a one-level texture), showed them right.
//!
//! [`complete_chain`] gives such a file the levels it lacks, in its own block format, before the
//! upload: level 0 is decoded, box-filtered down ([`sf_image::mip_chain`]) and each missing level
//! encoded ([`sf_image::encode_dds`]). The file's own levels are kept byte for byte. The live
//! window runs it on its texture-reader threads, so the render thread pays nothing for it.
//! [`encode_level`] is the same encoder for the fill's own fallback (a file whose format or size
//! disagrees with the placeholder), which must never leave a level unwritten either.

use sf_image::{Dds, DdsWriteFormat, PixelFormat};

/// `DDSD_MIPMAPCOUNT`: the header's mip count field is valid.
const DDSD_MIPMAPCOUNT: u32 = 0x0002_0000;
/// `DDSCAPS_COMPLEX | DDSCAPS_MIPMAP`: the file holds a mip chain.
const DDSCAPS_CHAIN: u32 = 0x0000_0008 | 0x0040_0000;

/// The mip levels a streamed block texture of `width x height` is created with: halving while
/// both sides are at least 8, so the last level still holds a whole 4x4 block. The same count
/// the renderer's placeholder takes (`gpu::scene_texture_levels`).
pub fn full_block_levels(width: u32, height: u32) -> u32 {
    let (mut w, mut h) = (width.max(1), height.max(1));
    let mut n = 1u32;
    while w >= 8 && h >= 8 {
        w /= 2;
        h /= 2;
        n += 1;
    }
    n
}

/// The DDS writer's form of a block format, for the three a shipped DDS uses.
fn write_format(format: PixelFormat) -> Option<DdsWriteFormat> {
    match format {
        PixelFormat::Bc1 => Some(DdsWriteFormat::Bc1),
        PixelFormat::Bc2 => Some(DdsWriteFormat::Bc2),
        PixelFormat::Bc3 => Some(DdsWriteFormat::Bc3),
        _ => None,
    }
}

/// `bytes` with the mip levels its block chain lacks, when it is a 2-D BC1/BC2/BC3 DDS whose
/// sides are whole blocks and that ships fewer levels than [`full_block_levels`]. `None` when
/// the file needs nothing (a full chain, a KTX2, a TGA, an uncompressed or odd-sized DDS) or
/// cannot be read; the caller then uploads `bytes` as they are.
pub fn complete_chain(bytes: &[u8]) -> Option<Vec<u8>> {
    let dds = Dds::parse(bytes).ok()?;
    let header = dds.header;
    if header.dx10.is_some() || header.is_cube_map() || header.depth > 1 {
        return None;
    }
    let (width, height) = (header.width, header.height);
    if width == 0 || height == 0 || !width.is_multiple_of(4) || !height.is_multiple_of(4) {
        return None;
    }
    let format = write_format(dds.pixel_format().ok()?)?;
    let blocks = sf_image::BlockImage::from_dds(&dds).ok()?;
    let have = u32::try_from(blocks.levels.len()).ok()?;
    let want = full_block_levels(width, height);
    if have >= want || have == 0 {
        return None;
    }
    let image = blocks.decode_mip0().ok()?;
    let chain = sf_image::mip_chain(&image.pixels, image.width, image.height).ok()?;
    let missing: Vec<(u32, u32, Vec<u8>)> = chain
        .into_iter()
        .skip(have as usize)
        .take((want - have) as usize)
        .collect();
    if missing.len() != (want - have) as usize {
        return None;
    }
    // The missing levels as one DDS of their own (its chain starts at level `have`'s size), so
    // the writer checks their sizes; its payload is appended after the file's own surfaces.
    let tail = sf_image::encode_dds(&missing, format).ok()?;
    let tail_payload = Dds::parse(&tail).ok()?.payload.to_vec();
    let own_bytes: usize = blocks.levels.iter().map(|l| l.data.len()).sum();
    let mut out_header = header;
    out_header.mip_map_count = want;
    out_header.flags |= DDSD_MIPMAPCOUNT;
    out_header.caps |= DDSCAPS_CHAIN;
    let mut out = Vec::with_capacity(4 + 124 + own_bytes + tail_payload.len());
    out.extend_from_slice(bytes.get(..4)?);
    out.extend_from_slice(&out_header.encode());
    out.extend_from_slice(dds.payload.get(..own_bytes)?);
    out.extend_from_slice(&tail_payload);
    Some(out)
}

/// The block bytes of one RGBA8 level (`width x height`, `width * height * 4` bytes) in the GPU
/// block format `target`, row-major blocks as `write_texture` takes them. `None` for a format
/// this has no encoder for.
pub fn encode_level(
    rgba: &[u8],
    width: u32,
    height: u32,
    target: wgpu::TextureFormat,
) -> Option<Vec<u8>> {
    use wgpu::TextureFormat as F;
    let dds = |format: DdsWriteFormat| -> Option<Vec<u8>> {
        let file = sf_image::encode_dds(&[(width, height, rgba.to_vec())], format).ok()?;
        Some(Dds::parse(&file).ok()?.payload.to_vec())
    };
    match target {
        F::Bc1RgbaUnormSrgb | F::Bc1RgbaUnorm => dds(DdsWriteFormat::Bc1),
        F::Bc2RgbaUnormSrgb | F::Bc2RgbaUnorm => dds(DdsWriteFormat::Bc2),
        F::Bc3RgbaUnormSrgb | F::Bc3RgbaUnorm => dds(DdsWriteFormat::Bc3),
        F::Bc4RUnorm => Some(sf_assets::bc_encode::encode_bc4(rgba, width, height, 0)),
        F::Bc5RgUnorm => Some(sf_assets::bc_encode::encode_bc5(rgba, width, height)),
        F::Bc7RgbaUnormSrgb | F::Bc7RgbaUnorm => {
            let alpha = rgba.as_chunks::<4>().0.iter().any(|px| px[3] != 255);
            Some(sf_assets::bc_encode::encode_bc7(
                rgba,
                width,
                height,
                alpha,
                |_, _, _| None,
            ))
        }
        _ => None,
    }
}

/// `rgba` (`from_w x from_h`) resampled to `to_w x to_h` by nearest texel: the fill's fallback
/// for a file whose size is not the placeholder's, so the texture shows the file's picture
/// rather than nothing.
pub fn resample_nearest(rgba: &[u8], from_w: u32, from_h: u32, to_w: u32, to_h: u32) -> Vec<u8> {
    let (fw, fh) = (from_w.max(1) as usize, from_h.max(1) as usize);
    let (tw, th) = (to_w.max(1) as usize, to_h.max(1) as usize);
    let mut out = Vec::with_capacity(tw * th * 4);
    for y in 0..th {
        let sy = (y * fh / th).min(fh - 1);
        for x in 0..tw {
            let sx = (x * fw / tw).min(fw - 1);
            let at = (sy * fw + sx) * 4;
            out.extend_from_slice(rgba.get(at..at + 4).unwrap_or(&[0, 0, 0, 255]));
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// A one-level DDS of a flat colour, the form Resurrection 3.0's textures take.
    fn single_level(side: u32, rgba: [u8; 4], format: DdsWriteFormat) -> Vec<u8> {
        let pixels: Vec<u8> = (0..side * side).flat_map(|_| rgba).collect();
        sf_image::encode_dds(&[(side, side, pixels)], format).unwrap()
    }

    #[test]
    fn the_full_chain_stops_at_the_last_whole_block() {
        assert_eq!(full_block_levels(2048, 2048), 10);
        assert_eq!(full_block_levels(1024, 1024), 9);
        assert_eq!(full_block_levels(512, 512), 8);
        assert_eq!(full_block_levels(1024, 256), 7);
        assert_eq!(full_block_levels(4, 4), 1);
    }

    /// The defect itself: every level the placeholder has is written with the picture, none is
    /// left zeroed (a zeroed BC1 block decodes to opaque black).
    #[test]
    fn a_single_level_file_gets_every_level_in_its_own_colour() {
        let file = single_level(256, [200, 120, 40, 255], DdsWriteFormat::Bc1);
        let done = complete_chain(&file).unwrap();
        let blocks = sf_image::BlockImage::parse(&done).unwrap();
        assert_eq!(blocks.format, PixelFormat::Bc1);
        assert_eq!(blocks.levels.len() as u32, full_block_levels(256, 256));
        // Level 0 is the file's own bytes, untouched.
        let original = sf_image::BlockImage::parse(&file).unwrap();
        assert_eq!(blocks.levels[0], original.levels[0]);
        for (level, surface) in blocks.levels.iter().enumerate() {
            assert_eq!(surface.width, 256 >> level);
            assert!(
                surface.data.iter().any(|b| *b != 0),
                "level {level} is all zero (black)"
            );
            // The level decodes to the file's colour, not to black.
            let one = sf_image::BlockImage {
                format: blocks.format,
                width: surface.width,
                height: surface.height,
                levels: vec![surface.clone()],
                alpha: blocks.alpha,
            };
            let texels = one.decode_mip0().unwrap().pixels;
            let px = &texels[0..4];
            assert!(
                (i32::from(px[0]) - 200).abs() <= 8 && (i32::from(px[1]) - 120).abs() <= 8,
                "level {level} decodes to {px:?}"
            );
        }
    }

    #[test]
    fn a_dxt5_file_keeps_its_format_and_alpha() {
        let file = single_level(64, [10, 20, 30, 128], DdsWriteFormat::Bc3);
        let done = complete_chain(&file).unwrap();
        let blocks = sf_image::BlockImage::parse(&done).unwrap();
        assert_eq!(blocks.format, PixelFormat::Bc3);
        assert_eq!(blocks.levels.len(), 5);
        let last = blocks.levels.last().unwrap();
        // BC3 alpha endpoints: the first two bytes of the block.
        assert_eq!(last.data[0], 128);
    }

    #[test]
    fn a_full_chain_and_other_files_are_left_alone() {
        let pixels: Vec<u8> = (0..64 * 64).flat_map(|_| [1u8, 2, 3, 255]).collect();
        let full = sf_image::write_dds(&pixels, 64, 64, DdsWriteFormat::Bc1, true).unwrap();
        assert!(complete_chain(&full).is_none(), "nothing missing");
        assert!(complete_chain(b"not a dds").is_none());
        let rgba = sf_image::write_dds(&pixels, 64, 64, DdsWriteFormat::Bgra8, false).unwrap();
        assert!(
            complete_chain(&rgba).is_none(),
            "uncompressed: decoded path"
        );
    }

    #[test]
    fn every_target_format_has_an_encoder() {
        let rgba: Vec<u8> = (0..16 * 16).flat_map(|_| [90u8, 60, 30, 255]).collect();
        for (format, block) in [
            (wgpu::TextureFormat::Bc1RgbaUnormSrgb, 8),
            (wgpu::TextureFormat::Bc2RgbaUnormSrgb, 16),
            (wgpu::TextureFormat::Bc3RgbaUnormSrgb, 16),
            (wgpu::TextureFormat::Bc4RUnorm, 8),
            (wgpu::TextureFormat::Bc5RgUnorm, 16),
            (wgpu::TextureFormat::Bc7RgbaUnormSrgb, 16),
        ] {
            let bytes = encode_level(&rgba, 16, 16, format).unwrap();
            assert_eq!(bytes.len(), 16 * block, "{format:?}");
        }
        assert!(encode_level(&rgba, 16, 16, wgpu::TextureFormat::Rgba8UnormSrgb).is_none());
    }

    #[test]
    fn resampling_keeps_the_picture() {
        let rgba = vec![9u8, 8, 7, 255, 1, 2, 3, 255];
        let out = resample_nearest(&rgba, 2, 1, 4, 2);
        assert_eq!(out.len(), 4 * 2 * 4);
        assert_eq!(&out[0..4], &[9, 8, 7, 255]);
        assert_eq!(&out[12..16], &[1, 2, 3, 255]);
    }
}
