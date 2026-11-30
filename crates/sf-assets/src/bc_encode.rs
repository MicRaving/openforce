// SPDX-License-Identifier: GPL-3.0-or-later
//! The curated texture encoders (`docs/spec/ASSETS-02-CURATED.md`): the BC7 colour and alpha
//! blocks, the BC4 and BC5 sidecars, the content class of an RGBA8 texture, the FNV-1a hash that
//! keys the conversion manifest, and the BC7 alpha repair.
//!
//! These are pure functions over RGBA8 levels. The KTX2 container, the mip chain and the manifest
//! belong to the curated pipeline (`apps/sfkit/src/assets_convert.rs`), and the editor's texture
//! import calls the same functions, so an imported texture gets the same alpha rules.
//!
//! The alpha repair has to decode the BC7 level it repairs. The decoder is `sf-image`'s, which
//! sits on this crate's layer, so the caller decodes and passes the decoded RGBA in
//! ([`repair_level`], [`encode_bc7`]).
//!
//! The mode 5 block and the repair rule were written from the alpha test the engine applies
//! (RENDER-01-03): a texel above [`BC7_ALPHA_FLOOR`] is drawn, anything else is not.

// The fixed 16-texel, 3-channel and 4-level arrays are indexed by loop counters bounded by
// their length; the level walks are bounded by the level's own size.
#![allow(
    clippy::indexing_slicing,
    reason = "fixed 16-texel, 3-channel and 4-level arrays indexed by loop counters bounded by their length"
)]

use serde::{Deserialize, Serialize};

/// The alpha a BC7 texel must decode above to be drawn. Equal to `sf_image::ktx2::BC7_ALPHA_FLOOR`
/// (the curated pipeline's tests assert the two agree).
pub const BC7_ALPHA_FLOOR: u8 = 4;

/// Interpolation weights of a 2-bit index (BC7 spec, out of 64).
const W2: [u32; 4] = [0, 21, 43, 64];

/// The class a texture's content gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Colour,
    /// Every texel grey and opaque: also written as a one-channel BC4 sidecar.
    Grey,
    /// A tangent-space normal map: also written as a two-channel BC5 sidecar.
    Normal,
}

/// FNV-1a over the source bytes (the manifest's change key).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The class of RGBA8 texels by content (the name only breaks the tie for normal maps).
pub fn classify(name: &str, rgba: &[u8]) -> Class {
    let texels = rgba.as_chunks::<4>().0;
    if texels.is_empty() || texels.iter().any(|p| p[3] != 255) {
        return Class::Colour;
    }
    if texels.iter().all(|p| p[0] == p[1] && p[1] == p[2]) {
        return Class::Grey;
    }
    let lower = name.to_ascii_lowercase();
    if ["normal", "_nrm", "bump"].iter().any(|k| lower.contains(k)) {
        let n = texels.len() as u64;
        let mean = |c: usize| {
            texels
                .iter()
                .map(|p| u64::from(p.get(c).copied().unwrap_or(0)))
                .sum::<u64>()
                / n
        };
        let (r, g, b) = (mean(0), mean(1), mean(2));
        if b >= 200 && r.abs_diff(128) <= 40 && g.abs_diff(128) <= 40 {
            return Class::Normal;
        }
    }
    Class::Colour
}

/// A BC4 block of 16 single-channel values: the eight-value mode, endpoints at the extremes.
pub fn bc4_block(values: &[u8; 16]) -> [u8; 8] {
    let hi = values.iter().copied().max().unwrap_or(0);
    let lo = values.iter().copied().min().unwrap_or(0);
    // `hi > lo` selects the eight-value mode; a flat block uses the six-value one, whose
    // palette holds the flat value exactly.
    let (e0, e1) = (hi, lo);
    let palette: [f32; 8] = if e0 > e1 {
        std::array::from_fn(|i| match i {
            0 => f32::from(e0),
            1 => f32::from(e1),
            _ => ((8 - i) as f32 * f32::from(e0) + (i - 1) as f32 * f32::from(e1)) / 7.0,
        })
    } else {
        std::array::from_fn(|i| match i {
            0 => f32::from(e0),
            1 => f32::from(e1),
            2..=5 => ((6 - i) as f32 * f32::from(e0) + (i - 1) as f32 * f32::from(e1)) / 5.0,
            6 => 0.0,
            _ => 255.0,
        })
    };
    let mut bits = 0u64;
    for (texel, &v) in values.iter().enumerate() {
        let best = palette
            .iter()
            .enumerate()
            .min_by(|a, b| {
                (a.1 - f32::from(v))
                    .abs()
                    .total_cmp(&(b.1 - f32::from(v)).abs())
            })
            .map_or(0, |(i, _)| i) as u64;
        bits |= best << (3 * texel);
    }
    let mut out = [0u8; 8];
    out[0] = e0;
    out[1] = e1;
    out[2..8].copy_from_slice(&bits.to_le_bytes()[..6]);
    out
}

/// One channel (`channel` 0..3) of a `w x h` RGBA8 level as BC4 blocks (`w`, `h` multiples of
/// 4 or edge-clamped).
pub fn encode_bc4(rgba: &[u8], w: u32, h: u32, channel: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for by in 0..h.div_ceil(4) {
        for bx in 0..w.div_ceil(4) {
            out.extend_from_slice(&bc4_block(&gather(rgba, w, h, bx, by, channel)));
        }
    }
    out
}

/// Channels 0 and 1 as BC5 blocks (red block, then green block).
pub fn encode_bc5(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for by in 0..h.div_ceil(4) {
        for bx in 0..w.div_ceil(4) {
            out.extend_from_slice(&bc4_block(&gather(rgba, w, h, bx, by, 0)));
            out.extend_from_slice(&bc4_block(&gather(rgba, w, h, bx, by, 1)));
        }
    }
    out
}

fn gather(rgba: &[u8], w: u32, h: u32, bx: u32, by: u32, channel: usize) -> [u8; 16] {
    std::array::from_fn(|i| {
        let x = (bx * 4 + (i as u32 % 4)).min(w - 1) as usize;
        let y = (by * 4 + (i as u32 / 4)).min(h - 1) as usize;
        rgba.get((y * w as usize + x) * 4 + channel)
            .copied()
            .unwrap_or(0)
    })
}

/// BC7 blocks of one RGBA8 level, the curated encoder's settings: the basic opaque profile, or
/// the basic alpha profile when `alpha` is set, followed by the alpha repair.
///
/// `decode` decodes the blocks it is given (`w x h` after padding, as one BC7 level) to RGBA8;
/// `None` skips the repair, as a level that will not decode keeps the encoder's blocks.
///
/// A level that is not a whole number of 4x4 blocks (a 2000 px texture's 250 px mip) is padded by
/// repeating its last row and column, so the block count is the container's (ceil(w / 4)).
pub fn encode_bc7(
    rgba: &[u8],
    w: u32,
    h: u32,
    alpha: bool,
    decode: impl Fn(&[u8], u32, u32) -> Option<Vec<u8>>,
) -> Vec<u8> {
    let (pw, ph) = (w.next_multiple_of(4), h.next_multiple_of(4));
    let padded;
    let (rgba, w, h) = if (pw, ph) == (w, h) {
        (rgba, w, h)
    } else {
        let mut out = Vec::with_capacity(pw as usize * ph as usize * 4);
        for y in 0..ph.min(h + 3) {
            let sy = y.min(h - 1) as usize;
            for x in 0..pw {
                let sx = x.min(w - 1) as usize;
                let i = (sy * w as usize + sx) * 4;
                out.extend_from_slice(rgba.get(i..i + 4).unwrap_or(&[0, 0, 0, 255]));
            }
        }
        padded = out;
        (padded.as_slice(), pw, ph)
    };
    let surface = intel_tex_2::RgbaSurface {
        data: rgba,
        width: w,
        height: h,
        stride: w * 4,
    };
    let settings = if alpha {
        intel_tex_2::bc7::alpha_basic_settings()
    } else {
        intel_tex_2::bc7::opaque_basic_settings()
    };
    let mut blocks = intel_tex_2::bc7::compress_blocks(&settings, &surface);
    if alpha {
        if let Some(decoded) = decode(&blocks, w, h) {
            repair_level(rgba, w, h, &mut blocks, &decoded);
        }
    }
    blocks
}

/// Interpolate a 2-bit index's level between two 8-bit alpha endpoints.
fn lerp(a: u32, b: u32, w: u32) -> u32 {
    ((64 - w) * a + w * b + 32) >> 6
}

/// A 7-bit endpoint channel as the decoder expands it.
fn expand7(v: u32) -> u32 {
    (v << 1) | (v >> 6)
}

/// Packs the bit fields of a BC7 block, least significant bit first.
struct Bits {
    value: u128,
    at: u32,
}

impl Bits {
    fn put(&mut self, v: u32, n: u32) {
        self.value |= u128::from(v & ((1u32 << n) - 1)) << self.at;
        self.at += n;
    }
}

/// The mode 5 block for `texels` (16 RGBA, row-major in the block): a separate alpha channel
/// with 8-bit endpoints at the block's own minimum and maximum alpha, and four 2-bit colour
/// levels along the drawn texels' principal axis.
pub fn mode5_block(texels: &[[u8; 4]; 16]) -> [u8; 16] {
    // Alpha: endpoints at the block's min and max.
    let amin = texels.iter().map(|p| p[3]).min().unwrap_or(0);
    let amax = texels.iter().map(|p| p[3]).max().unwrap_or(0);
    let mut alpha_idx = [0u32; 16];
    for (slot, p) in alpha_idx.iter_mut().zip(texels) {
        let a = u32::from(p[3]);
        let mut best = (u32::MAX, 0u32);
        for (i, w) in W2.iter().enumerate() {
            let level = lerp(u32::from(amin), u32::from(amax), *w);
            let drawn = p[3] > BC7_ALPHA_FLOOR;
            if drawn && level <= u32::from(BC7_ALPHA_FLOOR) {
                continue;
            }
            if !drawn && p[3] == 0 && level > 0 {
                continue;
            }
            let d = a.abs_diff(level);
            if d < best.0 {
                best = (d, i as u32);
            }
        }
        *slot = best.1;
    }
    // Colour: the drawn texels' principal axis.
    let drawn: Vec<&[u8; 4]> = texels.iter().filter(|p| p[3] > BC7_ALPHA_FLOOR).collect();
    let basis: Vec<&[u8; 4]> = if drawn.is_empty() {
        texels.iter().collect()
    } else {
        drawn
    };
    let n = basis.len() as f32;
    let mean = [0, 1, 2].map(|c| basis.iter().map(|p| f32::from(p[c])).sum::<f32>() / n);
    let mut axis = [1.0f32, 1.0, 1.0];
    for _ in 0..4 {
        let mut next = [0.0f32; 3];
        for p in &basis {
            let d = [0, 1, 2].map(|c| f32::from(p[c]) - mean[c]);
            let dot = d[0] * axis[0] + d[1] * axis[1] + d[2] * axis[2];
            for c in 0..3 {
                next[c] += d[c] * dot;
            }
        }
        let len = (next[0] * next[0] + next[1] * next[1] + next[2] * next[2]).sqrt();
        if len < 1e-3 {
            break;
        }
        axis = next.map(|v| v / len);
    }
    let proj = |p: &[u8; 4]| {
        (0..3)
            .map(|c| (f32::from(p[c]) - mean[c]) * axis[c])
            .sum::<f32>()
    };
    let lo = basis
        .iter()
        .min_by(|a, b| proj(a).total_cmp(&proj(b)))
        .copied()
        .unwrap_or(&texels[0]);
    let hi = basis
        .iter()
        .max_by(|a, b| proj(a).total_cmp(&proj(b)))
        .copied()
        .unwrap_or(&texels[0]);
    let q = |v: u8| ((u32::from(v) * 127 + 127) / 255).min(127);
    let mut e0 = [0, 1, 2].map(|c| q(lo[c]));
    let mut e1 = [0, 1, 2].map(|c| q(hi[c]));
    let colour_idx = |e0: &[u32; 3], e1: &[u32; 3]| -> [u32; 16] {
        let mut out = [0u32; 16];
        for (slot, p) in out.iter_mut().zip(texels) {
            let mut best = (u32::MAX, 0u32);
            for (i, w) in W2.iter().enumerate() {
                let d: u32 = (0..3)
                    .map(|c| {
                        let v = lerp(expand7(e0[c]), expand7(e1[c]), *w);
                        v.abs_diff(u32::from(p[c])).pow(2)
                    })
                    .sum();
                if d < best.0 {
                    best = (d, i as u32);
                }
            }
            *slot = best.1;
        }
        out
    };
    let mut cidx = colour_idx(&e0, &e1);
    // The anchor texel's index keeps its top bit clear: flip the endpoints instead.
    if cidx[0] >= 2 {
        std::mem::swap(&mut e0, &mut e1);
        for i in &mut cidx {
            *i = 3 - *i;
        }
    }
    let (mut a0, mut a1) = (u32::from(amin), u32::from(amax));
    if alpha_idx[0] >= 2 {
        std::mem::swap(&mut a0, &mut a1);
        for i in &mut alpha_idx {
            *i = 3 - *i;
        }
    }
    let mut b = Bits { value: 0, at: 0 };
    b.put(1 << 5, 6);
    b.put(0, 2); // rotation
    for c in 0..3 {
        b.put(e0[c], 7);
        b.put(e1[c], 7);
    }
    b.put(a0, 8);
    b.put(a1, 8);
    for (i, v) in cidx.iter().enumerate() {
        b.put(*v, if i == 0 { 1 } else { 2 });
    }
    for (i, v) in alpha_idx.iter().enumerate() {
        b.put(*v, if i == 0 { 1 } else { 2 });
    }
    b.value.to_le_bytes()
}

/// Re-encode every block of `blocks` (the BC7 level `w x h`, both whole blocks) whose alpha test
/// differs from `source`'s, judged on `decoded`, the RGBA8 the level decodes to. Returns how many
/// blocks were replaced.
///
/// A block is wrong when a source-0 texel decodes drawn, or a drawn texel decodes at or below
/// [`BC7_ALPHA_FLOOR`]. Such a block is re-encoded as mode 5, so only the bad blocks lose colour
/// precision.
pub fn repair_level(source: &[u8], w: u32, h: u32, blocks: &mut [u8], decoded: &[u8]) -> usize {
    let (w, h) = (w as usize, h as usize);
    let at = |data: &[u8], x: usize, y: usize| -> [u8; 4] {
        let i = (y * w + x) * 4;
        data.get(i..i + 4)
            .map_or([0; 4], |s| [s[0], s[1], s[2], s[3]])
    };
    let floor = BC7_ALPHA_FLOOR;
    let mut fixed = 0;
    for by in 0..h / 4 {
        for bx in 0..w / 4 {
            let mut texels = [[0u8; 4]; 16];
            let mut bad = false;
            for (i, t) in texels.iter_mut().enumerate() {
                let (x, y) = (bx * 4 + i % 4, by * 4 + i / 4);
                *t = at(source, x, y);
                let d = at(decoded, x, y)[3];
                bad |= (t[3] == 0 && d > floor) || (t[3] > floor && d <= floor);
            }
            if !bad {
                continue;
            }
            let start = (by * (w / 4) + bx) * 16;
            if let Some(dst) = blocks.get_mut(start..start + 16) {
                dst.copy_from_slice(&mode5_block(&texels));
                fixed += 1;
            }
        }
    }
    fixed
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_mode5_block_starts_with_the_mode_5_bits() {
        // The repair's point: a texel of source alpha 0 is the block's own endpoint, so it
        // decodes to exactly 0 (the endpoints are the block's min and max).
        let mut texels = [[0u8; 4]; 16];
        for (i, t) in texels.iter_mut().enumerate() {
            let a = match i % 4 {
                0 => 0,
                1 => 2,
                2 => 130,
                _ => 255,
            };
            *t = [(i * 15) as u8, 200 - (i * 9) as u8, 40, a];
        }
        let block = mode5_block(&texels);
        // Mode 5: the low six bits are the mode bit (bit 5) with rotation 0.
        assert_eq!(block[0] & 0x3f, 1 << 5);
        assert_eq!(block.len(), 16);
    }

    #[test]
    fn a_repair_with_a_clean_decode_changes_nothing() {
        let rgba: Vec<u8> = (0..8 * 8).flat_map(|i| [i as u8, 0, 0, 255]).collect();
        let mut blocks = vec![0u8; 4 * 16];
        assert_eq!(repair_level(&rgba, 8, 8, &mut blocks, &rgba), 0);
        assert!(blocks.iter().all(|&b| b == 0));
    }

    #[test]
    fn a_stray_alpha_is_repaired_into_a_mode5_block() {
        // One 4x4 block. Texel 0 is source alpha 0 but decodes drawn, so the block is bad and
        // is re-encoded as mode 5 from its own texels.
        let mut source = vec![0u8; 4 * 4 * 4];
        for i in 0..16 {
            source[i * 4 + 3] = 255;
        }
        source[3] = 0;
        let mut decoded = source.clone();
        decoded[3] = 255;
        let mut blocks = vec![0u8; 16];
        assert_eq!(repair_level(&source, 4, 4, &mut blocks, &decoded), 1);
        let texels: [[u8; 4]; 16] = std::array::from_fn(|i| {
            let s = &source[i * 4..i * 4 + 4];
            [s[0], s[1], s[2], s[3]]
        });
        assert_eq!(blocks.as_slice(), mode5_block(&texels).as_slice());
    }

    #[test]
    fn the_hash_is_fnv1a_and_the_floor_is_the_engine_floor() {
        // FNV-1a of the empty input is the offset basis; the floor is the value the renderer
        // uses (sf-image's `BC7_ALPHA_FLOOR`, asserted equal in sfkit's tests).
        assert_eq!(fnv1a64(&[]), 0xcbf2_9ce4_8422_2325);
        assert_eq!(BC7_ALPHA_FLOOR, 4);
    }

    #[test]
    fn classes_follow_content_and_name() {
        let grey = [9u8, 9, 9, 255, 40, 40, 40, 255];
        assert_eq!(classify("x", &grey), Class::Grey);
        let normal = [128u8, 127, 240, 255, 130, 126, 245, 255];
        assert_eq!(classify("wall_normal", &normal), Class::Normal);
        assert_eq!(classify("wall", &normal), Class::Colour);
        let holey = [9u8, 9, 9, 0];
        assert_eq!(classify("x", &holey), Class::Colour);
    }

    #[test]
    fn a_flat_bc4_block_decodes_to_its_value_and_a_gradient_keeps_its_ends() {
        let flat = bc4_block(&[77u8; 16]);
        assert_eq!((flat[0], flat[1]), (77, 77));
        let ramp: [u8; 16] = std::array::from_fn(|i| (i * 17) as u8);
        let block = bc4_block(&ramp);
        assert_eq!((block[0], block[1]), (255, 0));
    }

    #[test]
    fn bc4_and_bc5_sizes_follow_the_block_count() {
        let rgba = vec![5u8; 8 * 4 * 4];
        assert_eq!(encode_bc4(&rgba, 8, 4, 0).len(), 2 * 8);
        assert_eq!(encode_bc5(&rgba, 8, 4).len(), 2 * 2 * 8);
    }
}
