// SPDX-License-Identifier: GPL-3.0-or-later
//! The terrain ground array's BC7 form (`docs/spec/PERF-01.md`, PERF-01-GPU-61).
//!
//! The array's layers are the map's ground pictures at one square side. With the curated ground
//! file at hand (the HD upscale, else the converted ground cache `sfkit assets.convert` writes)
//! the layer carries that file's own BC7 blocks and the array uploads them as
//! `Bc7RgbaUnormSrgb`: a quarter of the fetch bandwidth and of the VRAM, and the picture the
//! GPU decodes is the one the RGBA8 upload held (the tier file's decode).
//!
//! Two layers have no file: a ground the map draws as a flat colour (the tile colour of a water
//! or unnamed ground) and a ground the editor registers at run time as a decoded picture. Both
//! are encoded here with the curated encoder and its settings ([`encode`]), so every layer of
//! one array is the same format. The mip chain is the one the RGBA8 upload builds
//! ([`crate::texprep::mip_chain_plain`]) cut at the last level with a whole 4x4 block - which is
//! exactly the chain the curated converter writes for a terrain level.

use sf_image::{BlockImage, BlockSurface, PixelFormat};

/// The block size every mip level of a BC7 texture must cover.
const BLOCK_SIDE: u32 = 4;

/// How many mip levels a `width x height` BC7 array holds: the plain chain (halve both sides
/// while both stay even) cut at the last level with a whole 4x4 block. A chain below 4x4 cannot
/// be written block-aligned; the sampler clamps at the last level (a 2x2 or 1x1 mip is
/// invisible).
pub fn block_level_count(width: u32, height: u32) -> u32 {
    let (mut w, mut h) = (width, height);
    let mut levels = 1;
    while w >= 2 * BLOCK_SIDE && h >= 2 * BLOCK_SIDE && w.is_multiple_of(2) && h.is_multiple_of(2) {
        w /= 2;
        h /= 2;
        levels += 1;
    }
    levels
}

/// The curated encoder's BC7 blocks of one RGBA8 picture, level 0 first: the plain chain cut at
/// 4x4, each level encoded (`sf_assets::bc_encode`, the objects' curated settings and the alpha
/// repair), so a layer this crate has no file for is the format the others already are.
pub fn encode(rgba: &[u8], width: u32, height: u32) -> Option<BlockImage> {
    if width < BLOCK_SIDE || height < BLOCK_SIDE || rgba.len() != (width * height * 4) as usize {
        return None;
    }
    let alpha = sf_image::ktx2::AlphaClass::of_rgba(rgba) != sf_image::ktx2::AlphaClass::Opaque;
    let mut levels = vec![BlockSurface {
        width,
        height,
        data: encode_level(rgba, width, height, alpha),
    }];
    for (w, h, px) in crate::texprep::mip_chain_plain(rgba, width, height) {
        if w < BLOCK_SIDE || h < BLOCK_SIDE {
            break;
        }
        levels.push(BlockSurface {
            width: w,
            height: h,
            data: encode_level(&px, w, h, alpha),
        });
    }
    Some(BlockImage {
        format: PixelFormat::Bc7,
        width,
        height,
        levels,
        alpha: alpha_coverage(rgba),
    })
}

fn encode_level(rgba: &[u8], width: u32, height: u32, alpha: bool) -> Vec<u8> {
    sf_assets::bc_encode::encode_bc7(rgba, width, height, alpha, |blocks, w, h| {
        let surface = BlockSurface {
            width: w,
            height: h,
            data: blocks.to_vec(),
        };
        let image = BlockImage {
            format: PixelFormat::Bc7,
            width: w,
            height: h,
            levels: vec![surface],
            alpha: sf_image::AlphaCoverage {
                holes: true,
                opaque: true,
                partial: true,
            },
        };
        image.decode_mip0().ok().map(|d| d.pixels)
    })
}

fn alpha_coverage(rgba: &[u8]) -> sf_image::AlphaCoverage {
    let mut coverage = sf_image::AlphaCoverage {
        holes: false,
        opaque: false,
        partial: false,
    };
    for px in rgba.as_chunks::<4>().0 {
        match px[3] {
            0 => coverage.holes = true,
            255 => coverage.opaque = true,
            _ => coverage.partial = true,
        }
    }
    coverage
}

/// The blocks of a `side x side` layer of one flat colour, or `None` when the encoder does not
/// reproduce the colour exactly: every level is that one block (a flat picture's plain chain is
/// flat too), so the layer costs 16 bytes per level instead of `side^2 / 2` bytes of blocks.
///
/// A flat layer is a water or unnamed ground's tile colour. Its decode must be the colour the
/// RGBA8 upload drew, texel for texel - a block that cannot say it exactly keeps the whole array
/// on the RGBA8 path rather than tinting a patch.
pub fn flat(colour: [u8; 4], side: u32) -> Option<BlockImage> {
    let mut texels = Vec::with_capacity(16 * 4);
    for _ in 0..16 {
        texels.extend_from_slice(&colour);
    }
    let block = encode_level(&texels, 4, 4, colour[3] != 255);
    let decoded = BlockImage {
        format: PixelFormat::Bc7,
        width: 4,
        height: 4,
        levels: vec![BlockSurface {
            width: 4,
            height: 4,
            data: block.clone(),
        }],
        alpha: alpha_coverage(&texels),
    }
    .decode_mip0()
    .ok()?;
    if decoded.pixels.as_slice() != texels.as_slice() {
        return None;
    }
    let mut levels = Vec::with_capacity(block_level_count(side, side) as usize);
    let mut level_side = side;
    while level_side >= BLOCK_SIDE {
        let blocks = (level_side / BLOCK_SIDE) as usize;
        levels.push(BlockSurface {
            width: level_side,
            height: level_side,
            data: block.repeat(blocks * blocks),
        });
        level_side /= 2;
    }
    Some(BlockImage {
        format: PixelFormat::Bc7,
        width: side,
        height: side,
        levels,
        alpha: alpha_coverage(&texels),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn the_chain_stops_at_the_last_whole_block() {
        assert_eq!(block_level_count(512, 512), 8);
        assert_eq!(block_level_count(256, 256), 7);
        assert_eq!(block_level_count(4, 4), 1);
        assert_eq!(block_level_count(1024, 1024), 9);
    }

    /// A flat layer's blocks decode to the colour, so replacing the RGBA8 layer changes nothing.
    #[test]
    fn a_flat_colour_is_exact_or_refused() {
        for colour in [
            [0u8, 0, 0, 255],
            [255, 255, 255, 255],
            [13, 38, 89, 255],
            [77, 128, 201, 255],
            [13, 38, 89, 128],
        ] {
            let Some(blocks) = flat(colour, 256) else {
                continue;
            };
            assert_eq!(blocks.levels.len(), 7);
            assert_eq!(blocks.format, PixelFormat::Bc7);
            let decoded = blocks.decode_mip0().unwrap();
            assert!(decoded.pixels.chunks(4).all(|px| px == colour));
            // Level 1 of a 256 px layer is 128 px: 32 x 32 blocks of 16 bytes.
            assert_eq!(blocks.levels[1].data.len(), 32 * 32 * 16);
        }
    }

    #[test]
    fn an_encoded_picture_keeps_its_levels_and_stays_close() {
        let side = 64u32;
        let rgba: Vec<u8> = (0..side * side)
            .flat_map(|i| {
                let x = (i % side) as u8;
                let y = (i / side) as u8;
                [x.wrapping_mul(4), y.wrapping_mul(4), 128, 255]
            })
            .collect();
        let blocks = encode(&rgba, side, side).unwrap();
        assert_eq!(blocks.levels.len(), block_level_count(side, side) as usize);
        let decoded = blocks.decode_mip0().unwrap();
        let worst = rgba
            .iter()
            .zip(&decoded.pixels)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(worst <= 8, "the block encode moved a channel by {worst}");
    }
}
