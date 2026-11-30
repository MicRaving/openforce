// SPDX-License-Identifier: GPL-3.0-or-later
//! DXT block decompression — BC1/DXT1, BC2/DXT3, BC3/DXT5 — to RGBA8.
//!
//! One function per block codec, each pure over a single 4×4 block: the container reader in
//! [`crate::dds`] walks the block grid and places the texels. No allocation, no panics; a
//! block that is too short is `None`, which the caller turns into a `Parse` error naming the
//! block offset.
//!
//! **Conventions.** The corpus carries no reference decode to arbitrate the choices, so they
//! are made here and stated:
//!
//! * 5:6:5 endpoints expand to 8 bits by bit replication (exactly `round(v·255/max)`);
//! * interpolated colours are computed in 8-bit space, rounding half up
//!   (`(2·c₀ + c₁ + 1)/3`); a decoder interpolating in the 5/6-bit space first differs by at
//!   most one least-significant bit per channel;
//! * DXT1's `colour₀ <= colour₁` form puts transparent black at index 3; BC2/BC3 always use
//!   the four-colour form because their alpha is carried explicitly;
//! * alpha that the format does not carry decodes to 255 (see [`crate::dds::Masked`]).

use crate::bytes::le_u16_at;

/// A DXT block covers 4×4 texels.
pub const BLOCK_WIDTH: u32 = 4;

/// Texels per block.
pub const BLOCK_PIXELS: usize = 16;

/// Expand one packed 5:6:5 channel pair to 8-bit RGB.
///
/// Bit replication (`r5 → r5<<3 | r5>>2`) is the exact inverse of the 5:6:5 quantisation and
/// therefore reproduces what a texture unit samples.
pub fn expand_565(packed: u16) -> [u8; 3] {
    let r5 = ((packed >> 11) & 0x1f) as u8;
    let g6 = ((packed >> 5) & 0x3f) as u8;
    let b5 = (packed & 0x1f) as u8;
    [
        (r5 << 3) | (r5 >> 2),
        (g6 << 2) | (g6 >> 4),
        (b5 << 3) | (b5 >> 2),
    ]
}

/// `wa·a + wb·b` over `(wa+wb)`, rounded half up — one interpolation in 8-bit space.
fn mix(a: u8, b: u8, weight_a: u32, weight_b: u32) -> u8 {
    let total = weight_a + weight_b;
    let num = u32::from(a) * weight_a + u32::from(b) * weight_b + total / 2;
    (num / total) as u8
}

/// The four colours of a DXT colour block, as RGBA.
///
/// `transparent_last` is the BC1 one-bit-alpha form: index 3 is transparent black and
/// index 2 is the midpoint.
pub(crate) fn colour_table(c0: u16, c1: u16, transparent_last: bool) -> [[u8; 4]; 4] {
    let [r0, g0, b0] = expand_565(c0);
    let [r1, g1, b1] = expand_565(c1);
    let (index2, index3) = if transparent_last {
        (
            [mix(r0, r1, 1, 1), mix(g0, g1, 1, 1), mix(b0, b1, 1, 1), 255],
            [0, 0, 0, 0],
        )
    } else {
        (
            [mix(r0, r1, 2, 1), mix(g0, g1, 2, 1), mix(b0, b1, 2, 1), 255],
            [mix(r0, r1, 1, 2), mix(g0, g1, 1, 2), mix(b0, b1, 1, 2), 255],
        )
    };
    [[r0, g0, b0, 255], [r1, g1, b1, 255], index2, index3]
}

/// The eight entries of a BC3 alpha block.
pub(crate) fn alpha_table(a0: u8, a1: u8) -> [u8; 8] {
    let mut table = [0u8; 8];
    table[0] = a0;
    table[1] = a1;
    // The weight of a₀ in entry i is (8−i), of a₁ is (i−1); the scale is 7.
    let last = if a0 > a1 { 8 } else { 6 };
    for (i, slot) in table.iter_mut().enumerate().skip(2) {
        if i < last {
            let weight_a0 = (8 - i) as u32;
            let weight_a1 = (i - 1) as u32;
            *slot = mix(a0, a1, weight_a0, weight_a1);
        }
    }
    if a0 <= a1 {
        table[6] = 0;
        table[7] = 255;
    }
    table
}

/// The 2-bit colour indices of a BC1-style colour block, texel 0 first.
pub(crate) fn colour_indices(block: &[u8], first: usize) -> Option<u32> {
    let b = block.get(first..first.checked_add(4)?)?;
    Some(u32::from_le_bytes([
        b.first().copied().unwrap_or(0),
        b.get(1).copied().unwrap_or(0),
        b.get(2).copied().unwrap_or(0),
        b.get(3).copied().unwrap_or(0),
    ]))
}

/// Decode one BC1 block (8 bytes) to sixteen RGBA texels, row-major.
///
/// The one-bit-alpha form is detected from the endpoints (`colour₀ <= colour₁`), exactly as
/// a texture unit does: index 3 then decodes to transparent black and index 2 to the
/// midpoint. BC2/BC3 never use it, because their alpha is carried explicitly.
pub fn bc1_block(block: &[u8]) -> Option<[[u8; 4]; BLOCK_PIXELS]> {
    let c0 = le_u16_at(block, 0)?;
    let c1 = le_u16_at(block, 2)?;
    let indices = colour_indices(block, 4)?;
    let table = colour_table(c0, c1, c0 <= c1);
    let mut out = [[0u8; 4]; BLOCK_PIXELS];
    for (i, texel) in out.iter_mut().enumerate() {
        let entry = ((indices >> (2 * i)) & 0x3) as usize;
        *texel = table.get(entry).copied().unwrap_or([0, 0, 0, 0]);
    }
    Some(out)
}

/// Decode one BC2 block (16 bytes) to sixteen RGBA texels, row-major.
///
/// The leading eight bytes are the explicit 4-bit alpha, texel-major; the trailing eight are
/// an always-four-colour BC1 colour block.
pub fn bc2_block(block: &[u8]) -> Option<[[u8; 4]; BLOCK_PIXELS]> {
    let c0 = le_u16_at(block, 8)?;
    let c1 = le_u16_at(block, 10)?;
    let indices = colour_indices(block, 12)?;
    let table = colour_table(c0, c1, false);
    let alpha = block.get(..8)?;
    let mut out = [[0u8; 4]; BLOCK_PIXELS];
    for (i, texel) in out.iter_mut().enumerate() {
        let entry = ((indices >> (2 * i)) & 0x3) as usize;
        *texel = table.get(entry).copied().unwrap_or([0, 0, 0, 0]);
        // Byte i/2 holds texels 2i and 2i+1; the low nibble is the even one.
        let nibble = alpha.get(i / 2).copied().unwrap_or(0);
        let four_bits = if i % 2 == 0 {
            nibble & 0x0f
        } else {
            nibble >> 4
        };
        texel[3] = (four_bits << 4) | four_bits;
    }
    Some(out)
}

/// Decode one BC3 block (16 bytes) to sixteen RGBA texels, row-major.
///
/// The leading eight bytes are the interpolated alpha endpoint pair plus 48 bits of 3-bit
/// indices, texel-major; the trailing eight are an always-four-colour BC1 colour block.
pub fn bc3_block(block: &[u8]) -> Option<[[u8; 4]; BLOCK_PIXELS]> {
    let c0 = le_u16_at(block, 8)?;
    let c1 = le_u16_at(block, 10)?;
    let indices = colour_indices(block, 12)?;
    let table = colour_table(c0, c1, false);

    let a0 = block.first().copied()?;
    let a1 = block.get(1).copied()?;
    let alphas = alpha_table(a0, a1);
    // The 48 indices are a little-endian bit stream, three bits per texel.
    let mut bits: u64 = 0;
    for (i, byte) in block.get(2..8)?.iter().enumerate() {
        bits |= u64::from(*byte) << (8 * i);
    }

    let mut out = [[0u8; 4]; BLOCK_PIXELS];
    for (i, texel) in out.iter_mut().enumerate() {
        let colour = ((indices >> (2 * i)) & 0x3) as usize;
        let alpha = ((bits >> (3 * i)) & 0x7) as usize;
        *texel = table.get(colour).copied().unwrap_or([0, 0, 0, 0]);
        texel[3] = alphas.get(alpha).copied().unwrap_or(0);
    }
    Some(out)
}
