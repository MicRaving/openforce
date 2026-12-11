// SPDX-License-Identifier: GPL-3.0-or-later
//! Texture preparation before upload: colour bleeding under cut-out texels and the mip chain.
//!
//! The engine draws every material with the alpha test on (RENDER-01-03), so a texel with alpha 0
//! is never drawn. Its colour still reaches the screen through bilinear filtering at the edge of
//! a cut-out (a leaf, a strand of hair): many shipped textures keep white there, which shows as a
//! white fringe. The colour under a cut-out texel is therefore replaced by the mean of its drawn
//! neighbours (a few passes outward) before upload. That changes no drawn texel; it only picks
//! what the filter blends towards. Ours: the original filters the raw texels (on its own
//! hardware), and how much fringe it showed is not measured.
//!
//! The mip chain is a 2x2 box filter weighted by alpha, so a cut-out keeps its colour as it
//! shrinks. The engine ships its own DDS mip levels; this chain is ours (FORMATS §10 leaves the
//! renderer free to generate them).

/// How many texels outward a cut-out's edge colour is carried.
const BLEED_PASSES: usize = 4;
/// How far from a hole a soft texel still is the cut's edge band: the ring an artist's cut leaves
/// is one texel, two in an upscaled copy ([`bleed_soft_edge_colour`]).
const EDGE_BAND: usize = 2;
/// How much paler than the texels beside it a band texel of an upscaled copy must be to be a halo
/// (the sum of the channels: 24 is 8 of 255, what a BC-coded source's colours scatter).
const HALO_LUMA: u32 = 24;

/// A colour's brightness as the sum of its channels.
fn luma(rgb: [u8; 3]) -> u32 {
    rgb.into_iter().map(u32::from).sum()
}

/// Replace the colour of every alpha-0 texel within [`BLEED_PASSES`] texels of a drawn one by the
/// mean colour of its drawn (or already filled) 8-neighbours. Alpha is untouched. A texture with
/// no alpha-0 texel, or none drawn at all, is left as it is.
pub fn bleed_cut_out_colour(rgba: &mut [u8], width: usize, height: usize) {
    bleed_below(rgba, width, height, 1, None);
}

/// Alpha to 0 or 255 at the midpoint (colour untouched).
pub fn binarize_cut_out_alpha(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        px[3] = if px[3] >= 128 { 255 } else { 0 };
    }
}

/// Set the colour of every alpha-0 texel to black (alpha untouched): the colour the shipped
/// textures keep under the cut-out of a black sheet ([`is_black_sheet_cut_out`]), whose edge is drawn
/// alpha-blended and so shows that colour at its own low opacity.
pub fn blacken_cut_out_colour(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        if px[3] == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        }
    }
}

/// Whether a texture reads as a **cut-out with holes and mostly solid drawn texels**: the shape
/// the edge-decontamination may touch. A soft sheet (webs, smoke, hair cards) is mostly
/// mid-alpha texels and fails the share, so its colour is never rewritten.
fn mostly_solid_cut_out(rgba: &[u8]) -> bool {
    let (mut holes, mut drawn, mut solid) = (0usize, 0usize, 0usize);
    for px in rgba.as_chunks::<4>().0 {
        match px[3] {
            0 => holes += 1,
            255 => {
                drawn += 1;
                solid += 1;
            }
            _ => drawn += 1,
        }
    }
    holes > 0 && drawn > 0 && solid * 5 >= drawn * 3
}

/// A cut-out's **edge band carries no colour of its own** (round 47, look-r47; ASSETS-02): a
/// texel with 0 < alpha < 255 is the anti-aliased ring the artist's cut left, and its colour is
/// the cut's mix with the background — at draw the alpha is only coverage, so the outermost
/// drawn pixel shows that background (the owner's "leaves show the background colour at the
/// outermost pixel"). The band's colour is therefore replaced by the mean of the **solid**
/// (alpha 255) texels beside it — seeding only from solid texels keeps a contaminated band
/// texel from propagating its halo inward — and the alpha-0 holes fill as
/// [`bleed_cut_out_colour`] does. Alpha is untouched everywhere, so the edge keeps its shipped
/// softness; texels more than [`BLEED_PASSES`] from any solid texel (an interior soft area)
/// keep their colour. Only a texture with holes and mostly solid drawn texels is touched; soft
/// sheets keep their colour. Ours (the r44 HD rule at 128, widened to the whole band and
/// applied to the shipped textures too).
pub fn decontaminate_cut_out_edge(rgba: &mut [u8], width: usize, height: usize) {
    if rgba.len() != width * height * 4 {
        return;
    }
    if mostly_solid_cut_out(rgba) {
        bleed_below(rgba, width, height, 255, None);
    }
}

/// [`decontaminate_cut_out_edge`] for an **upscaled cut-out**: the upscaler anti-aliases a
/// leaf's edge into a band of low-alpha texels whose colour is a pale halo (the white under the
/// original's cut-out). Same rule, same guard (ASSETS-02 r44, r47), but only for that halo: a soft
/// texel more than [`EDGE_BAND`] texels from every hole, or no paler than the texels beside it
/// ([`HALO_LUMA`]), is the shaded inside of a leaf or a dark gap between leaves, and keeps the
/// copy's own colour. Refilled, such texels became flat blocks of the leaf's colour on the shipped
/// grid (the square patches in the owner's bush, ASSETS-02-3).
pub fn bleed_soft_edge_colour(rgba: &mut [u8], width: usize, height: usize) {
    if rgba.len() == width * height * 4 && mostly_solid_cut_out(rgba) {
        bleed_below(rgba, width, height, 255, Some(EDGE_BAND));
    }
}

/// Fill the colour of every texel whose alpha is below `min_alpha` and within [`BLEED_PASSES`]
/// texels of a texel at or above it; texels still unfilled after the passes flood from the
/// nearest known one, but only where they are holes (see the mark before the flood). With a
/// `band`, a drawn texel farther than that from every hole, or no paler than its filled neighbours,
/// is left as it is.
fn bleed_below(rgba: &mut [u8], width: usize, height: usize, min_alpha: u8, band: Option<usize>) {
    if rgba.len() != width * height * 4 {
        return;
    }
    let alpha = |data: &[u8], i: usize| data.get(i * 4 + 3).copied().unwrap_or(255);
    let mut known: Vec<bool> = (0..width * height)
        .map(|i| alpha(rgba, i) >= min_alpha)
        .collect();
    if known.iter().all(|k| *k) || !known.iter().any(|k| *k) {
        return;
    }
    // Drawn texels off the edge band are neither refilled nor a source of colour.
    let keep: Vec<bool> = band.map_or_else(Vec::new, |band| {
        let near = near_holes(rgba, width, height, band);
        (0..width * height)
            .map(|i| alpha(rgba, i) > 0 && !near.get(i).copied().unwrap_or(true))
            .collect()
    });
    for _ in 0..BLEED_PASSES {
        let mut filled: Vec<(usize, [u8; 3])> = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let i = y * width + x;
                if known.get(i).copied().unwrap_or(true) || keep.get(i).copied().unwrap_or(false) {
                    continue;
                }
                let mut sum = [0u32; 3];
                let mut n = 0u32;
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                        if (dx, dy) == (0, 0)
                            || nx < 0
                            || ny < 0
                            || nx >= width as i64
                            || ny >= height as i64
                        {
                            continue;
                        }
                        let j = ny as usize * width + nx as usize;
                        if !known.get(j).copied().unwrap_or(false) {
                            continue;
                        }
                        for (c, s) in sum.iter_mut().enumerate() {
                            *s += u32::from(rgba.get(j * 4 + c).copied().unwrap_or(0));
                        }
                        n += 1;
                    }
                }
                if n > 0 {
                    let mean = sum.map(|s| (s / n) as u8);
                    // With a band, a drawn texel no paler than what is beside it is no halo: it
                    // keeps its own colour.
                    let own = band
                        .filter(|_| alpha(rgba, i) > 0)
                        .and_then(|_| rgba.get(i * 4..i * 4 + 3))
                        .and_then(|c| <[u8; 3]>::try_from(c).ok())
                        .filter(|own| luma(*own) <= luma(mean) + HALO_LUMA);
                    filled.push((i, own.unwrap_or(mean)));
                }
            }
        }
        if filled.is_empty() {
            break;
        }
        for (i, rgb) in filled {
            if let Some(px) = rgba.get_mut(i * 4..i * 4 + 3) {
                px.copy_from_slice(&rgb);
            }
            if let Some(k) = known.get_mut(i) {
                *k = true;
            }
        }
    }
    // The flood carries colour only into the **holes**: a texel the passes did not reach whose
    // alpha is above 0 is drawn content (an interior soft area of a decontaminated cut-out),
    // not a hole — its colour stays. For `min_alpha` 1 this marks nothing (every texel below
    // the mark is a hole); for 255 it keeps a mid-alpha interior intact.
    for i in 0..width * height {
        if !known.get(i).copied().unwrap_or(true) && alpha(rgba, i) > 0 {
            if let Some(k) = known.get_mut(i) {
                *k = true;
            }
        }
    }
    flood_fill_colour(rgba, width, height, &mut known);
}

/// Which texels are within `band` texels (a square) of a hole (alpha 0).
fn near_holes(rgba: &[u8], width: usize, height: usize, band: usize) -> Vec<bool> {
    let mut near: Vec<bool> = rgba.as_chunks::<4>().0.iter().map(|p| p[3] == 0).collect();
    // The square as two passes: along the rows, then along the columns.
    for (count, length, step, stride) in [(height, width, 1, width), (width, height, width, 1)] {
        let before = near.clone();
        for line in 0..count {
            for k in 0..length {
                let low = k.saturating_sub(band);
                let high = (k + band).min(length - 1);
                let at = |k: usize| line * stride + k * step;
                let hit = (low..=high).any(|k| before.get(at(k)).copied().unwrap_or(false));
                if let Some(slot) = near.get_mut(at(k)) {
                    *slot = hit;
                }
            }
        }
    }
    near
}

/// Carry the colour of the nearest known texel into every texel still unknown (multi-source
/// flood over the 4-neighbours, in order of distance). A mip level or a bilinear tap at a cut-out's
/// edge reads hole texels beyond [`BLEED_PASSES`]: an upscaler's background there (a pale or sky
/// blue) leaked into the edge as a one-pixel light rim round the leaves of an HD tree texture
/// (ASSETS-02 r45). Alpha is untouched.
fn flood_fill_colour(rgba: &mut [u8], width: usize, height: usize, known: &mut [bool]) {
    let mut queue: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for i in 0..width * height {
        if !known.get(i).copied().unwrap_or(true) {
            continue;
        }
        let (x, y) = (i % width, i / width);
        let edge = [
            (x > 0).then(|| i - 1),
            (x + 1 < width).then(|| i + 1),
            (y > 0).then(|| i - width),
            (y + 1 < height).then(|| i + width),
        ]
        .into_iter()
        .flatten()
        .any(|j| !known.get(j).copied().unwrap_or(true));
        if edge {
            queue.push_back(i);
        }
    }
    while let Some(i) = queue.pop_front() {
        let (x, y) = (i % width, i / width);
        let rgb: [u8; 3] = match rgba.get(i * 4..i * 4 + 3) {
            Some(&[r, g, b]) => [r, g, b],
            Some(_) => continue,
            None => continue,
        };
        for j in [
            (x > 0).then(|| i - 1),
            (x + 1 < width).then(|| i + 1),
            (y > 0).then(|| i - width),
            (y + 1 < height).then(|| i + width),
        ]
        .into_iter()
        .flatten()
        {
            if known.get(j).copied().unwrap_or(true) {
                continue;
            }
            if let Some(px) = rgba.get_mut(j * 4..j * 4 + 3) {
                px.copy_from_slice(&rgb);
            }
            if let Some(k) = known.get_mut(j) {
                *k = true;
            }
            queue.push_back(j);
        }
    }
}

/// The alpha at or below which a cut-out texel is the sheet's faint edge, not the drawn picture
/// (the engine's alpha test paints every texel above 0 at full opacity, so an anti-aliased edge
/// shows whatever colour the texture keeps under it).
const FAINT_EDGE_ALPHA: u8 = 48;
/// The share of a texture's faint-edge texels that must be black for it to read as a black sheet.
const BLACK_EDGE_SHARE: f32 = 0.8;
/// The faint-edge texels a texture must have before the rule applies (a few stray texels are not a
/// sheet).
const MIN_FAINT_EDGE: usize = 96;
/// A texel's mean channel at or below which it counts as black in [`is_black_sheet_cut_out`].
const BLACK_LUMA: u32 = 50;

/// Whether a cut-out texture is an **opaque black sheet**: it keeps a black colour under its
/// cut-out edge, so the engine's `ALPHAREF 0` alpha test paints a black rim around every drawn
/// shape (the owner's round-36 "black borders on dead tree branches", RENDER-01-07). The dead
/// trees' branch cards are the shipped case: their DXT3 alpha is a soft mask and their colour
/// under it is black, against the leaves' DXT1 1-bit alpha (0 or 255) whose edge texels carry the
/// leaf's own colour. A texture with a cut-out (alpha 0) region, a drawn picture and a black
/// faint edge is one; the caller draws it alpha-blended, so the black rim sits at its own 1..19 %
/// opacity instead of full. Ours: the engine's own rule for these blocks is not read; the
/// reasoning is the same texture-based one as `Material::promote_translucent_sheet` (RENDER-01-03).
pub fn is_black_sheet_cut_out(rgba: &[u8], width: usize, height: usize) -> bool {
    if rgba.len() != width * height * 4 || width == 0 || height == 0 {
        return false;
    }
    let (mut zero, mut faint, mut black_faint) = (0usize, 0usize, 0usize);
    for px in rgba.as_chunks::<4>().0 {
        let a = px[3];
        if a == 0 {
            zero += 1;
        } else if a <= FAINT_EDGE_ALPHA {
            faint += 1;
            let luma = (u32::from(px[0]) + u32::from(px[1]) + u32::from(px[2])) / 3;
            if luma <= BLACK_LUMA {
                black_faint += 1;
            }
        }
    }
    zero > 0 && faint >= MIN_FAINT_EDGE && black_faint as f32 >= BLACK_EDGE_SHARE * faint as f32
}

/// Whether a texture stem is one level of a terrain ground (`landscape_<ground>_l<N>`, the files
/// of `texture/terrain/`). Its alpha is data, not coverage: a `...D` map's alpha holds the
/// ragged border strips the ground blend reads (RENDER-02-11), so the colour under a zero alpha
/// is drawn as ground. Such a texture gets no cut-out treatment (no bleed, no black-sheet mask)
/// and a plain mip chain ([`mip_chain_plain`]); round 46: the bleed smeared the colour under
/// the strip columns into horizontal bars that the ground drew as "stretched" texture.
pub fn is_terrain_level(stem: &str) -> bool {
    sf_assets::curated_textures::is_terrain_level_stem(stem)
}

/// Whether `rgba` is a **cut-out mask**: at least one hole (alpha 0) and one fully drawn texel
/// (alpha 255). The shipped hair, leaves and fences are such masks under a DXT1 1-bit or a DXT3
/// 4-bit alpha; an upscale of one keeps its mask ([`take_cut_out_mask`]).
pub fn is_cut_out_mask(rgba: &[u8]) -> bool {
    let (mut hole, mut solid) = (false, false);
    for p in rgba.as_chunks::<4>().0 {
        match p[3] {
            0 => hole = true,
            255 => solid = true,
            _ => {}
        }
        if hole && solid {
            return true;
        }
    }
    false
}

/// Whether an upscaled cut-out **draws texels its source does not**: a texel of the *source* grid
/// that is a hole there and drawn in the copy (some texel of its block above the renderer's
/// curated alpha floor, [`sf_image::ktx2::BC7_ALPHA_FLOOR`] - a copy texel at 1..=4 is cut). Those
/// are the upscaler's spill in the holes, which the cut-out coverage draws at full opacity
/// (`cutout_coverage` normalises a lone faint texel to 1) - the "perforated" HD strands the owner
/// saw. `false` when the grids do not compare or the source is no mask.
pub fn cut_out_mask_spills(
    copy: &[u8],
    width: usize,
    height: usize,
    source: &[u8],
    sw: usize,
    sh: usize,
) -> bool {
    cut_out_mask_spill_count(copy, width, height, source, sw, sh) > 0
}

/// How many of the source's **holes** the copy draws: each source texel with alpha 0 whose block
/// in the copy holds a texel above the renderer's floor counts once. This is the rule's own defect
/// count - 0 after a copy takes the shipped mask - and what a repair reports as spilled holes
/// (the owner's "6,091 spilled texels" on the headband are the mask texels the rule rewrites, a
/// different count: 308 holes drawn there against 6,091 rewritten texels).
#[allow(clippy::indexing_slicing)] // every index is bounded by the length check below
pub fn cut_out_mask_spill_count(
    copy: &[u8],
    width: usize,
    height: usize,
    source: &[u8],
    sw: usize,
    sh: usize,
) -> usize {
    if copy.len() != width * height * 4 || source.len() != sw * sh * 4 || !is_cut_out_mask(source) {
        return 0;
    }
    let Some((kx, ky)) = upscale_factor(width, height, sw, sh) else {
        return 0;
    };
    let floor = sf_image::ktx2::BC7_ALPHA_FLOOR;
    // A source texel is drawn in the copy when any texel of its block is above the floor.
    let drawn_at = |sx: usize, sy: usize| {
        (sy * ky..(sy + 1) * ky)
            .any(|y| (sx * kx..(sx + 1) * kx).any(|x| copy[(y * width + x) * 4 + 3] > floor))
    };
    let mut spilled = 0;
    for sy in 0..sh {
        for sx in 0..sw {
            if source[(sy * sw + sx) * 4 + 3] == 0 && drawn_at(sx, sy) {
                spilled += 1;
            }
        }
    }
    spilled
}

/// The factor an upscale's grid is finer than its source's in both directions, when it is a whole
/// number (`None`: not an integer multiple, so the two grids are not comparable texel by texel).
fn upscale_factor(hw: usize, hh: usize, sw: usize, sh: usize) -> Option<(usize, usize)> {
    if sw == 0 || sh == 0 || !hw.is_multiple_of(sw) || !hh.is_multiple_of(sh) {
        return None;
    }
    Some((hw / sw, hh / sh))
}

/// Whether an upscaled cut-out's **drawn set** is the source's: every hole of the source is a hole
/// of the copy, and every drawn source texel is drawn in it ([`take_cut_out_mask`]). `false` also
/// when the two grids do not compare (not an integer multiple).
#[allow(clippy::indexing_slicing)] // every index is bounded by the length check above
pub fn cut_out_mask_agrees(
    copy: &[u8],
    width: usize,
    height: usize,
    source: &[u8],
    sw: usize,
    sh: usize,
) -> bool {
    if copy.len() != width * height * 4 || source.len() != sw * sh * 4 {
        return false;
    }
    let Some((kx, ky)) = upscale_factor(width, height, sw, sh) else {
        return false;
    };
    for sy in 0..sh {
        for sx in 0..sw {
            let drawn = source[(sy * sw + sx) * 4 + 3] > 0;
            for y in sy * ky..(sy + 1) * ky {
                for x in sx * kx..(sx + 1) * kx {
                    if (copy[(y * width + x) * 4 + 3] > 0) != drawn {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// An upscale of a cut-out takes the **shipped cut-out's mask**: each copy texel gets the alpha of
/// the source texel it covers ([`cut_out_mask_agrees`]). Ours: the engine draws a texel of a
/// cut-out material whenever its alpha is above 0 (`ALPHAREF 0`, RENDER-01-03), and a shipped
/// cut-out's mask is the artist's own (a 1-bit DXT1 mask, a 4-bit DXT3 band). A learned upscaler
/// does not know the mask: it leaves faint texels (alpha 1..3) inside the holes, which the engine
/// draws as specks round the strands (the owner's "perforated" HD hair), and it rounds solid
/// texels into the band. The copy's colour and its finer band stay; where its drawn set differs,
/// the mask comes from the source. Returns how many texels changed alpha.
#[allow(clippy::indexing_slicing)] // every index is bounded by the length check above
pub fn take_cut_out_mask(
    copy: &mut [u8],
    width: usize,
    height: usize,
    source: &[u8],
    sw: usize,
    sh: usize,
) -> usize {
    if copy.len() != width * height * 4 || source.len() != sw * sh * 4 {
        return 0;
    }
    let Some((kx, ky)) = upscale_factor(width, height, sw, sh) else {
        return 0;
    };
    let mut changed = 0;
    for y in 0..height {
        for x in 0..width {
            let a = source[((y / ky) * sw + x / kx) * 4 + 3];
            let px = &mut copy[(y * width + x) * 4 + 3];
            if *px != a {
                *px = a;
                changed += 1;
            }
        }
    }
    changed
}

/// The mip levels below `rgba` with every channel the plain mean of its 2x2 block (no alpha
/// weighting): for textures whose alpha is data, not coverage ([`is_terrain_level`]).
pub fn mip_chain_plain(rgba: &[u8], width: u32, height: u32) -> Vec<(u32, u32, Vec<u8>)> {
    let mut out: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    let (mut w, mut h) = (width, height);
    let mut level: Vec<u8> = rgba.to_vec();
    while w > 1 && h > 1 && w.is_multiple_of(2) && h.is_multiple_of(2) {
        let (nw, nh) = (w / 2, h / 2);
        let mut next = Vec::with_capacity(nw as usize * nh as usize * 4);
        for y in 0..nh as usize {
            for x in 0..nw as usize {
                for c in 0..4 {
                    let mut sum = 0u32;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let i = ((y * 2 + dy) * w as usize + x * 2 + dx) * 4 + c;
                        sum += u32::from(level.get(i).copied().unwrap_or(0));
                    }
                    next.push(((sum + 2) / 4) as u8);
                }
            }
        }
        out.push((nw, nh, next.clone()));
        level = next;
        w = nw;
        h = nh;
    }
    out
}

/// The mip levels below `rgba` (`width x height`): each halves both sides while both are even,
/// down to 1x1. Colour is averaged weighted by alpha; alpha is the plain mean.
pub fn mip_chain(rgba: &[u8], width: u32, height: u32) -> Vec<(u32, u32, Vec<u8>)> {
    let mut out: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    let (mut w, mut h) = (width, height);
    let mut level: Vec<u8> = rgba.to_vec();
    while w > 1 && h > 1 && w.is_multiple_of(2) && h.is_multiple_of(2) {
        let (nw, nh) = (w / 2, h / 2);
        let mut next = Vec::with_capacity(nw as usize * nh as usize * 4);
        for y in 0..nh as usize {
            for x in 0..nw as usize {
                let mut colour = [0u32; 3];
                let mut alpha = 0u32;
                let mut plain = [0u32; 3];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let i = ((y * 2 + dy) * w as usize + x * 2 + dx) * 4;
                    let px = |c: usize| u32::from(level.get(i + c).copied().unwrap_or(0));
                    let a = px(3);
                    for (c, (sum, raw)) in colour.iter_mut().zip(plain.iter_mut()).enumerate() {
                        *sum += px(c) * a;
                        *raw += px(c);
                    }
                    alpha += a;
                }
                for (sum, raw) in colour.iter().zip(&plain) {
                    let v = sum.checked_div(alpha).unwrap_or(raw / 4);
                    next.push(v.min(255) as u8);
                }
                next.push((alpha / 4) as u8);
            }
        }
        out.push((nw, nh, next.clone()));
        level = next;
        w = nw;
        h = nh;
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_black_sheet_keeps_black_under_its_holes_and_a_one_bit_mask() {
        let mut t = vec![
            50, 120, 40, 255, 90, 160, 200, 0, 70, 70, 70, 200, 10, 10, 10, 20,
        ];
        binarize_cut_out_alpha(&mut t);
        blacken_cut_out_colour(&mut t);
        assert_eq!(&t[..4], &[50, 120, 40, 255]);
        assert_eq!(&t[4..8], &[0, 0, 0, 0], "hole: black, alpha 0");
        assert_eq!(t[11], 255, "alpha 200 rises to 255");
        assert_eq!(&t[8..11], &[70, 70, 70], "colour of a non-hole texel kept");
        assert_eq!(&t[12..16], &[0, 0, 0, 0], "alpha 20 falls to a black hole");
    }

    #[test]
    fn a_hole_far_from_the_drawn_texels_takes_the_nearest_drawn_colour() {
        // 12x1: green drawn at x=0, then ten holes of sky blue, then red drawn at x=11.
        let mut t = vec![0u8; 12 * 4];
        t[..4].copy_from_slice(&[0, 200, 0, 255]);
        for x in 1..11 {
            t[x * 4..x * 4 + 4].copy_from_slice(&[100, 140, 200, 0]);
        }
        t[44..48].copy_from_slice(&[200, 0, 0, 255]);
        bleed_cut_out_colour(&mut t, 12, 1);
        for x in 1..11 {
            let c = &t[x * 4..x * 4 + 4];
            assert_eq!(c[3], 0, "alpha kept at {x}");
            assert!(c[2] < 100, "no sky blue left at {x}: {c:?}");
        }
        assert_eq!(&t[..4], &[0, 200, 0, 255]);
    }

    #[test]
    fn a_cut_out_texel_takes_its_drawn_neighbours_colour() {
        // 3x1: red drawn, white cut out, blue drawn.
        let mut t = vec![255, 0, 0, 255, 255, 255, 255, 0, 0, 0, 255, 255];
        bleed_cut_out_colour(&mut t, 3, 1);
        assert_eq!(&t[4..8], &[127, 0, 127, 0], "mean of the two, alpha kept");
        assert_eq!(&t[0..4], &[255, 0, 0, 255], "drawn texels unchanged");
    }

    #[test]
    fn a_soft_edge_texel_of_a_cut_out_takes_the_solid_colour_beside_it() {
        // Solid green, a pale soft edge (alpha 40), then a hole: the edge becomes green; alpha stays.
        let mut t: Vec<u8> = Vec::new();
        for _ in 0..6 {
            t.extend_from_slice(&[0, 200, 0, 255]);
        }
        t.extend_from_slice(&[250, 250, 250, 40]);
        t.extend_from_slice(&[255, 255, 255, 0]);
        bleed_soft_edge_colour(&mut t, 8, 1);
        assert_eq!(&t[24..28], &[0, 200, 0, 40]);
        // A soft sheet (no solid texel) keeps its colour.
        let mut web: Vec<u8> = vec![250, 250, 250, 60, 255, 255, 255, 0];
        let before = web.clone();
        bleed_soft_edge_colour(&mut web, 2, 1);
        assert_eq!(web, before);
    }

    /// ASSETS-02-3: in an upscaled copy a soft texel off the edge band keeps the
    /// copy's colour (a dark gap between leaves), the band beside the hole takes the solid one.
    #[test]
    fn an_upscaled_soft_texel_off_the_edge_band_keeps_its_colour() {
        // One row: twelve solid green (a mostly solid cut-out), four dark soft (alpha 85), two pale
        // band texels, two holes.
        let mut t: Vec<u8> = Vec::new();
        for _ in 0..12 {
            t.extend_from_slice(&[0, 200, 0, 255]);
        }
        for _ in 0..4 {
            t.extend_from_slice(&[20, 20, 20, 85]);
        }
        for _ in 0..2 {
            t.extend_from_slice(&[250, 250, 250, 40]);
        }
        for _ in 0..2 {
            t.extend_from_slice(&[255, 255, 255, 0]);
        }
        let mut shipped = t.clone();
        bleed_soft_edge_colour(&mut t, 20, 1);
        for x in 12..16 {
            assert_eq!(&t[x * 4..x * 4 + 4], &[20, 20, 20, 85], "texel {x}");
        }
        // A shipped texture's own rule is unchanged: the whole soft run beside solid is refilled.
        decontaminate_cut_out_edge(&mut shipped, 20, 1);
        assert_eq!(&shipped[12 * 4..12 * 4 + 4], &[0, 200, 0, 85]);
        // A dark texel beside the hole keeps its colour too.
        let mut dark: Vec<u8> = Vec::new();
        for _ in 0..6 {
            dark.extend_from_slice(&[0, 200, 0, 255]);
        }
        dark.extend_from_slice(&[10, 20, 10, 120]);
        dark.extend_from_slice(&[255, 255, 255, 0]);
        bleed_soft_edge_colour(&mut dark, 8, 1);
        assert_eq!(&dark[24..28], &[10, 20, 10, 120]);
        // The pale band between a solid leaf and its hole is refilled as before.
        let mut leaf: Vec<u8> = Vec::new();
        for _ in 0..6 {
            leaf.extend_from_slice(&[0, 200, 0, 255]);
        }
        leaf.extend_from_slice(&[250, 250, 250, 120]);
        leaf.extend_from_slice(&[250, 250, 250, 40]);
        leaf.extend_from_slice(&[255, 255, 255, 0]);
        bleed_soft_edge_colour(&mut leaf, 9, 1);
        assert_eq!(&leaf[24..28], &[0, 200, 0, 120]);
        assert_eq!(&leaf[28..32], &[0, 200, 0, 40]);
    }

    /// The round-47 leaf rim (look-r47): a cut-out's whole edge band (alpha 1..254) carries the
    /// cut's mix with the background, so its colour is replaced from the solid texels; alpha is
    /// untouched, an interior soft area beyond the passes keeps its colour, and a soft sheet is
    /// not touched at all.
    #[test]
    fn a_cut_outs_edge_band_takes_the_solid_colour_and_keeps_its_alpha() {
        // 14x1: five solid green, a band texel the cut contaminated with magenta (alpha 200),
        // five holes, a soft interior texel (alpha 100, more than BLEED_PASSES from any solid),
        // two holes.
        let mut t: Vec<u8> = Vec::new();
        for _ in 0..5 {
            t.extend_from_slice(&[0, 200, 0, 255]);
        }
        t.extend_from_slice(&[200, 0, 200, 200]);
        for _ in 0..5 {
            t.extend_from_slice(&[200, 0, 200, 0]);
        }
        t.extend_from_slice(&[0, 0, 90, 100]);
        for _ in 0..2 {
            t.extend_from_slice(&[200, 0, 200, 0]);
        }
        decontaminate_cut_out_edge(&mut t, 14, 1);
        assert_eq!(
            &t[20..24],
            &[0, 200, 0, 200],
            "band texel: solid colour, alpha kept"
        );
        assert_eq!(
            &t[24..28],
            &[0, 200, 0, 0],
            "hole takes the solid colour, stays a hole"
        );
        assert_eq!(
            &t[44..48],
            &[0, 0, 90, 100],
            "interior soft texel beyond the passes keeps its colour"
        );
        // A texture of mostly mid-alpha texels (a soft sheet with holes) is not touched.
        let mut sheet: Vec<u8> = Vec::new();
        for _ in 0..7 {
            sheet.extend_from_slice(&[250, 250, 250, 60]);
        }
        sheet.extend_from_slice(&[0, 200, 0, 255]);
        sheet.extend_from_slice(&[255, 255, 255, 0]);
        let before = sheet.clone();
        decontaminate_cut_out_edge(&mut sheet, 9, 1);
        assert_eq!(sheet, before, "soft sheet keeps its colour");
    }

    #[test]
    fn an_opaque_texture_is_left_alone() {
        let mut t = vec![10, 20, 30, 255, 40, 50, 60, 255];
        let before = t.clone();
        bleed_cut_out_colour(&mut t, 2, 1);
        assert_eq!(t, before);
    }

    /// A black-sheet cut-out (the dead trees' branch cards): a black faint edge around a drawn
    /// picture, against a leaf whose faint edge carries its own colour, and an opaque texture.
    #[test]
    fn a_black_faint_edge_marks_a_black_sheet_cut_out() {
        // 16x16: 128 cut out (alpha 0), 128 faint edge (alpha 17); `black` of the faint ones black.
        let build = |black: usize| -> Vec<u8> {
            let mut t = Vec::new();
            for i in 0..256usize {
                let (rgb, a) = if i <= 127 {
                    ([0, 0, 0], 0)
                } else if i - 128 < black {
                    ([0, 0, 0], 17)
                } else {
                    ([200, 200, 200], 17)
                };
                t.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
            }
            t
        };
        assert!(is_black_sheet_cut_out(&build(120), 16, 16), "120/128 black");
        assert!(!is_black_sheet_cut_out(&build(80), 16, 16), "80/128 black");
        // A faint edge that carries the drawn colour is a normal cut-out, not a black sheet.
        let leaf: Vec<u8> = (0..256)
            .flat_map(|i| {
                if i <= 127 {
                    [0, 0, 0, 0]
                } else {
                    [180, 200, 120, 17]
                }
            })
            .collect();
        assert!(!is_black_sheet_cut_out(&leaf, 16, 16));
        // An opaque texture is not a sheet, and neither is one with too few faint texels.
        let opaque: Vec<u8> = (0..256).flat_map(|_| [10u8, 20, 30, 255]).collect();
        assert!(!is_black_sheet_cut_out(&opaque, 16, 16));
        assert!(!is_black_sheet_cut_out(&[0, 0, 0, 0, 0, 0, 0, 17], 2, 1));
    }

    #[test]
    fn the_mip_chain_halves_to_one_texel_and_weighs_colour_by_alpha() {
        // 2x2: one opaque green texel, three cut-out white ones.
        let t = vec![
            0, 255, 0, 255, 255, 255, 255, 0, 255, 255, 255, 0, 255, 255, 255, 0,
        ];
        let chain = mip_chain(&t, 2, 2);
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].0, 1);
        assert_eq!(chain[0].2, vec![0, 255, 0, 63]);
        assert_eq!(
            mip_chain(&[0; 4 * 6], 3, 2).len(),
            0,
            "odd sides keep one level"
        );
    }

    /// Our rule (ASSETS-02, the HD upscale): a copy that draws a **speck** in the shipped holes
    /// takes the shipped mask, so its drawn set is the shipped one; a copy whose only difference
    /// is its own band (or a ring beside its drawn shape) keeps it and is left byte-identical, and
    /// a grid that does not compare changes nothing.
    #[test]
    fn an_upscaled_cut_out_takes_the_shipped_mask() {
        // Shipped 6x6: opaque except a 3x3 hole in the middle.
        let mask = |x: usize, y: usize| {
            if (1..=3).contains(&x) && (1..=3).contains(&y) {
                0
            } else {
                255
            }
        };
        let source: Vec<u8> = (0..36)
            .flat_map(|i| [0, 0, 0, mask(i % 6, i / 6)])
            .collect();
        assert!(is_cut_out_mask(&source));
        // The copy 12x12: the source's texels at 254, its holes 0 - and the hole's centre texel
        // made faintly drawn by the upscaler: one speck at the source grid.
        let mut copy = vec![0u8; 12 * 12 * 4];
        let put = |copy: &mut Vec<u8>, sx: usize, sy: usize, a: u8| {
            for y in sy * 2..sy * 2 + 2 {
                for x in sx * 2..sx * 2 + 2 {
                    copy[(y * 12 + x) * 4 + 3] = a;
                }
            }
        };
        for sy in 0..6 {
            for sx in 0..6 {
                put(&mut copy, sx, sy, if mask(sx, sy) == 0 { 0 } else { 254 });
            }
        }
        put(&mut copy, 2, 2, 90);
        // The count is in **source** texels (the unit the owner's acceptance uses), one per hole
        // the copy draws: the speck is one.
        assert_eq!(cut_out_mask_spill_count(&copy, 12, 12, &source, 6, 6), 1);
        assert!(cut_out_mask_spills(&copy, 12, 12, &source, 6, 6));
        assert_eq!(take_cut_out_mask(&mut copy, 12, 12, &source, 6, 6), 112);
        assert!(!cut_out_mask_spills(&copy, 12, 12, &source, 6, 6));
        assert_eq!(copy[3], 255);
        assert_eq!(copy[(2 * 12 + 2) * 4 + 3], 0, "the speck is a hole");
        // A copy whose spilled coverage is a *ring* beside the hole is the same defect: it
        // draws texels the source does not (the fringe the owner saw).
        let mut ring = copy.clone();
        for (sx, sy) in [
            (1, 1),
            (2, 1),
            (3, 1),
            (1, 2),
            (3, 2),
            (1, 3),
            (2, 3),
            (3, 3),
        ] {
            put(&mut ring, sx, sy, 90);
        }
        assert!(cut_out_mask_spills(&ring, 12, 12, &source, 6, 6));
        assert_eq!(
            cut_out_mask_spill_count(&ring, 12, 12, &source, 6, 6),
            8,
            "the ring draws the eight holes round the centre"
        );
        // A copy whose only difference is its own band (the same texels, other values) spills
        // nothing: the upscaler's finer edge is kept.
        let mut band = copy.clone();
        put(&mut band, 0, 0, 40);
        assert!(!cut_out_mask_spills(&band, 12, 12, &source, 6, 6));
        // A grid that is not a whole multiple: nothing is compared or changed.
        let mut odd = vec![9u8; 3 * 3 * 4];
        assert!(!cut_out_mask_spills(&odd, 3, 3, &source, 6, 6));
        assert_eq!(take_cut_out_mask(&mut odd, 3, 3, &source, 6, 6), 0);
        assert!(odd.iter().skip(3).step_by(4).all(|a| *a == 9));
    }

    #[test]
    fn a_cut_out_mask_needs_a_hole_and_an_opaque_texel() {
        assert!(is_cut_out_mask(&[0, 0, 0, 0, 0, 0, 0, 255]));
        assert!(
            !is_cut_out_mask(&[0, 0, 0, 0, 0, 0, 0, 90]),
            "no opaque texel"
        );
        assert!(!is_cut_out_mask(&[0, 0, 0, 90, 0, 0, 0, 255]), "no hole");
    }

    #[test]
    fn a_terrain_level_is_named_by_its_folder_pattern() {
        assert!(is_terrain_level("landscape_island_001_based_l8"));
        assert!(is_terrain_level("landscape_island_001_base_l1.tga"));
        assert!(!is_terrain_level(
            "landscape_attachment_bridge_stone_crippled"
        ));
        assert!(!is_terrain_level("nature_tree_mountain_fir_id1"));
        assert!(!is_terrain_level("landscape_island_001_based_l"));
    }

    #[test]
    fn the_plain_chain_ignores_alpha_when_it_averages_colour() {
        // A ground's strip column (alpha 0) keeps its colour in the mean.
        let px = [200, 100, 50, 0, 0, 0, 0, 255, 200, 100, 50, 0, 0, 0, 0, 255];
        let chain = mip_chain_plain(&px, 2, 2);
        assert_eq!(chain, vec![(1, 1, vec![100, 50, 25, 128])]);
        // The alpha-weighted chain would have dropped the zero-alpha colour.
        assert_eq!(mip_chain(&px, 2, 2)[0].2[..3], [0, 0, 0]);
    }

    /// A normal map's chain goes up as BC5 (RENDER-01-R28-normbc5-1): the upload path decodes a
    /// BC5 level to RGBA8 first (`sf_image::BlockImage::decode_mip0`), which marks the texel fully
    /// opaque, so the alpha-weighted [`mip_chain`] halves the two channels instead of zeroing them.
    #[test]
    fn a_bc5_normal_map_keeps_its_two_channels_through_the_mip_chain() {
        let image = sf_image::DecodedImage {
            format: sf_image::PixelFormat::Masked { bits: 32 },
            width: 16,
            height: 16,
            mip_levels: 1,
            faces: 1,
            pixels: (0..16 * 16).flat_map(|_| [128u8, 200, 0, 255]).collect(),
            raw: Vec::new(),
        };
        let map = crate::scene::TextureData::packed_normal_map("n", &image, 0, 1).unwrap();
        // The decoded mip 0 is opaque, and the alpha-weighted chain keeps the two channels.
        let texels = map.texels().unwrap();
        for px in texels.as_chunks::<4>().0 {
            assert_eq!(px[3], 255, "a decoded BC5 texel must be opaque");
        }
        let chain = mip_chain(&texels, 16, 16);
        for (_, _, level) in &chain {
            for px in level.as_chunks::<4>().0 {
                assert_eq!(px[0], 128, "the red channel was zeroed in a mip");
                assert_eq!(px[1], 200, "the green channel was zeroed in a mip");
            }
        }
    }
}
