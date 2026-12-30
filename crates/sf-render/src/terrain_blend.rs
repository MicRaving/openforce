// SPDX-License-Identifier: GPL-3.0-or-later
//! Terrain texture blending (docs/spec/MAP-01.md, MAP-01-T2).
//!
//! The engine bakes one texture per tile id from up to three landscape textures (the tile table's
//! bytes 0..=2 name the slots, bytes 4 and 5 are the second and third textures' weights; chunk
//! `0x4` maps a slot to a landscape material) and lays that texture over the cell. Cell borders
//! between two grounds then show a hard step. This module keeps the engine's per-tile mix
//! ([`tile_mix`]) and, on top of it, softens every border: the ground weights of a point are the
//! bilinear (smoothstepped) interpolation of the four nearest cell centres' mixes
//! ([`texel_weights`]). The terrain is baked into 32x32-cell chunk textures ([`bake_chunk`]) that
//! the live view draws as one material each.

use crate::live::tile_texture_slot;
use crate::scene::TextureData;
use std::collections::BTreeMap;

/// Cells along one side of a baked chunk.
pub const CHUNK_CELLS: usize = 32;
/// Texels per cell in a baked chunk.
pub const TEXELS_PER_CELL: usize = 16;

/// A landscape material number (`landscape_island_<n>_*`) or a flat stand-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ground {
    /// A landscape texture, by number.
    Landscape(u8),
    /// A tile without a texture: a flat colour keyed by the tile id.
    Flat(u8),
    /// A water cell.
    Water,
    /// A landscape ground drawn from its `...D` block (round 47, look-r47): the tile table's
    /// second half (slots `32..=62`) names the `D`-variant rows — the same ground's strip
    /// texture, whose RGB is the ground's own picture at the `D` block's 4x tiling. The
    /// engine's edge tiles (ids 224+) reference these slots (0x0089F4E0 bakes their byte-0
    /// slot's texture, and the shipped edge entries carry `32+i`), so an edge cell shows the
    /// `...D` picture, not the base map. Last on purpose: the layer arrays collect grounds in
    /// `Ground` order, and the shader takes the `D`-variant layers' picture from the second
    /// stage alone (one scale, one repeat; see `TerrainSurface::d_variant_from`).
    LandscapeD(u8),
}

/// The ground a texture slot stands for. Slots `32..=62` (chunk `0x4`'s second table) hold the
/// first table's numbers plus `0x77` (the `D`-variant rows) and stand for that ground's `...D`
/// picture; slots `0..=31` stand for the base map.
pub(crate) fn slot_ground(numbers: &[u8], slot: u8) -> Option<Ground> {
    let n = *numbers.get(usize::from(slot))?;
    let n = if slot >= 32 { n.checked_sub(0x77)? } else { n };
    (n != 0).then_some(if slot >= 32 {
        Ground::LandscapeD(n)
    } else {
        Ground::Landscape(n)
    })
}

/// The mix of grounds a tile id is made of: `(ground, weight)`, weights summing to 1.
///
/// The engine's rule (0x0089F4E0): slot A = byte 0; if slot B (byte 1) is set the texture is
/// `lerp(A, B, byte4/255)`, and if slot C (byte 2) is set that is `lerp(.., C, byte5/255)`.
/// A tile whose byte 0 names no texture falls back to its base tile's slot (byte 7).
pub fn tile_mix(tile: u8, entry: &[u8; 14], numbers: &[u8]) -> Vec<(Ground, f32)> {
    if tile == 0 {
        return vec![(Ground::Flat(0), 1.0)];
    }
    let a = slot_ground(numbers, entry[0]).or_else(|| {
        tile_texture_slot(entry)
            .and_then(|s| numbers.get(usize::from(s)).copied().filter(|n| *n != 0))
            .map(Ground::Landscape)
    });
    let Some(a) = a else {
        return vec![(Ground::Flat(tile), 1.0)];
    };
    let mut mix: Vec<(Ground, f32)> = vec![(a, 1.0)];
    if let Some(b) = slot_ground(numbers, entry[1]).filter(|_| entry[1] != 0) {
        let t = f32::from(entry[4]) / 255.0;
        mix = vec![(a, 1.0 - t), (b, t)];
        if let Some(c) = slot_ground(numbers, entry[2]).filter(|_| entry[2] != 0) {
            let t2 = f32::from(entry[5]) / 255.0;
            for m in &mut mix {
                m.1 *= 1.0 - t2;
            }
            mix.push((c, t2));
        }
    }
    let mut merged: BTreeMap<Ground, f32> = BTreeMap::new();
    for (n, w) in mix {
        *merged.entry(n).or_insert(0.0) += w;
    }
    merged.into_iter().filter(|(_, w)| *w > 0.0).collect()
}

/// What a walker on such a mix treads on and its share of the mix (TRACES-01-2): the step's sound
/// and the footprint both ask here.
pub fn walked_ground(mix: &[(Ground, f32)]) -> Option<(sf_map::ground::Ground, f32)> {
    sf_map::ground::Ground::of_mix(mix.iter().filter_map(|(ground, weight)| match ground {
        Ground::Landscape(n) | Ground::LandscapeD(n) => Some((*n, *weight)),
        Ground::Flat(_) | Ground::Water => None,
    }))
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// The ground weights at cell-space point `(fx, fy)` (cell `(x, y)` covers `[x, x+1)`), from a
/// per-cell mix lookup: the four nearest cell centres, bilinear with a smoothstep shaped falloff.
/// Cells outside the grid reuse the nearest inside one.
pub fn texel_weights<F>(fx: f32, fy: f32, side: usize, mix_of: F) -> Vec<(Ground, f32)>
where
    F: Fn(usize, usize) -> Vec<(Ground, f32)>,
{
    let (gx, gy) = (fx - 0.5, fy - 0.5);
    let (x0, y0) = (gx.floor(), gy.floor());
    let (tx, ty) = (smooth(gx - x0), smooth(gy - y0));
    let clamp = |v: f32| (v.max(0.0) as usize).min(side.saturating_sub(1));
    let mut acc: BTreeMap<Ground, f32> = BTreeMap::new();
    for (dy, wy) in [(0.0, 1.0 - ty), (1.0, ty)] {
        for (dx, wx) in [(0.0, 1.0 - tx), (1.0, tx)] {
            let w = wx * wy;
            if w <= 0.0 {
                continue;
            }
            for (g, gw) in mix_of(clamp(x0 + dx), clamp(y0 + dy)) {
                *acc.entry(g).or_insert(0.0) += w * gw;
            }
        }
    }
    acc.into_iter().collect()
}

/// A ground's image, sampled bilinearly and tiled every `repeat` cells.
#[derive(Clone)]
pub struct GroundImage {
    pub width: usize,
    pub height: usize,
    pub rgba8: Vec<u8>,
}

impl GroundImage {
    pub fn from_texture(t: &TextureData) -> Option<Self> {
        Some(Self {
            width: t.width as usize,
            height: t.height as usize,
            rgba8: t.texels().ok()?.into_owned(),
        })
    }

    fn texel(&self, x: isize, y: isize) -> [f32; 3] {
        let (w, h) = (self.width as isize, self.height as isize);
        let (x, y) = (
            x.rem_euclid(w.max(1)) as usize,
            y.rem_euclid(h.max(1)) as usize,
        );
        let at = (y * self.width + x) * 4;
        let px = |c: usize| self.rgba8.get(at + c).copied().map_or(0.0, f32::from) / 255.0;
        [px(0), px(1), px(2)]
    }

    /// The texel's alpha (the blend strip), wrapped like [`Self::texel`].
    fn texel_alpha(&self, x: isize, y: isize) -> f32 {
        let (w, h) = (self.width as isize, self.height as isize);
        let (x, y) = (
            x.rem_euclid(w.max(1)) as usize,
            y.rem_euclid(h.max(1)) as usize,
        );
        self.rgba8
            .get((y * self.width + x) * 4 + 3)
            .copied()
            .map_or(0.0, f32::from)
            / 255.0
    }

    /// The colour at texture coordinates `(u, v)` (repeating).
    pub fn sample(&self, u: f32, v: f32) -> [f32; 3] {
        self.sample_rgba(u, v).0
    }

    /// The colour and alpha at texture coordinates `(u, v)` (repeating): the alpha is the
    /// ground's blend strip and resamples with the colour (`resample_square`).
    pub fn sample_rgba(&self, u: f32, v: f32) -> ([f32; 3], f32) {
        if self.width == 0 || self.height == 0 {
            return ([0.0; 3], 0.0);
        }
        let (px, py) = (u * self.width as f32 - 0.5, v * self.height as f32 - 0.5);
        let (x0, y0) = (px.floor(), py.floor());
        let (fx, fy) = (px - x0, py - y0);
        let (x0, y0) = (x0 as isize, y0 as isize);
        let mut out = [0.0; 3];
        let mut alpha = 0.0;
        for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
            for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
                let t = self.texel(x0 + dx, y0 + dy);
                for (o, v) in out.iter_mut().zip(t) {
                    *o += v * wx * wy;
                }
                alpha += self.texel_alpha(x0 + dx, y0 + dy) * wx * wy;
            }
        }
        (out, alpha)
    }
}

/// The inputs of a bake: how to colour a ground and what each cell is made of.
pub struct BakeSource<'a, M, C>
where
    M: Fn(usize, usize) -> Vec<(Ground, f32)>,
    C: Fn(Ground) -> GroundColour<'a>,
{
    /// Cells per map side.
    pub side: usize,
    /// The mix of a cell.
    pub mix_of: M,
    /// A ground's colour source.
    pub colour_of: C,
    /// Cells of terrain one texture repeat covers.
    pub repeat_cells: f32,
}

/// A ground's colour source.
pub enum GroundColour<'a> {
    Image(&'a GroundImage),
    Flat([f32; 3]),
}

/// Bake the chunk whose first cell is `(cx0, cy0)` and which is `nx x ny` cells: RGBA8, row 0 at
/// the chunk's smallest `y`.
pub fn bake_chunk<'a, M, C>(
    src: &BakeSource<'a, M, C>,
    cx0: usize,
    cy0: usize,
    nx: usize,
    ny: usize,
) -> TextureData
where
    M: Fn(usize, usize) -> Vec<(Ground, f32)>,
    C: Fn(Ground) -> GroundColour<'a>,
{
    let (w, h) = (nx * TEXELS_PER_CELL, ny * TEXELS_PER_CELL);
    let mut rgba8 = Vec::with_capacity(w * h * 4);
    // The cell mixes of the chunk and the ring around it, looked up once instead of four times
    // per texel (the same values `texel_weights` would ask `mix_of` for).
    let last = src.side.saturating_sub(1);
    let (lo_x, lo_y) = (cx0.saturating_sub(1), cy0.saturating_sub(1));
    let (hi_x, hi_y) = ((cx0 + nx + 1).min(last), (cy0 + ny + 1).min(last));
    let (win_w, win_h) = (hi_x.saturating_sub(lo_x) + 1, hi_y.saturating_sub(lo_y) + 1);
    let window: Vec<Vec<(Ground, f32)>> = (0..win_w * win_h)
        .map(|i| (src.mix_of)(lo_x + i % win_w, lo_y + i / win_w))
        .collect();
    let mix_at = |x: usize, y: usize| -> Option<&Vec<(Ground, f32)>> {
        if x < lo_x || y < lo_y || x > hi_x || y > hi_y {
            return None;
        }
        window.get((y - lo_y) * win_w + (x - lo_x))
    };
    // Ground colours are looked up per distinct ground of a texel, in `Ground` order.
    let mut acc: Vec<(Ground, f32)> = Vec::with_capacity(16);
    let clamp = |v: f32| (v.max(0.0) as usize).min(last);
    for ty in 0..h {
        for tx in 0..w {
            let fx = cx0 as f32 + (tx as f32 + 0.5) / TEXELS_PER_CELL as f32;
            let fy = cy0 as f32 + (ty as f32 + 0.5) / TEXELS_PER_CELL as f32;
            // `texel_weights`, over the cached mixes and without its per-texel allocations.
            let (gx, gy) = (fx - 0.5, fy - 0.5);
            let (x0, y0) = (gx.floor(), gy.floor());
            let (sx, sy) = (smooth(gx - x0), smooth(gy - y0));
            acc.clear();
            for (dy, wy) in [(0.0, 1.0 - sy), (1.0, sy)] {
                for (dx, wx) in [(0.0, 1.0 - sx), (1.0, sx)] {
                    let wt = wx * wy;
                    if wt <= 0.0 {
                        continue;
                    }
                    let (mx, my) = (clamp(x0 + dx), clamp(y0 + dy));
                    let fallback;
                    let mix = match mix_at(mx, my) {
                        Some(m) => m,
                        None => {
                            fallback = (src.mix_of)(mx, my);
                            &fallback
                        }
                    };
                    for (g, gw) in mix {
                        match acc.iter_mut().find(|(k, _)| k == g) {
                            Some(slot) => slot.1 += wt * gw,
                            None => acc.push((*g, wt * gw)),
                        }
                    }
                }
            }
            acc.sort_by_key(|entry| entry.0);
            let mut rgb = [0.0f32; 3];
            for (g, wt) in acc.iter().copied() {
                let c = match (src.colour_of)(g) {
                    GroundColour::Image(img) => {
                        img.sample(fx / src.repeat_cells, fy / src.repeat_cells)
                    }
                    GroundColour::Flat(c) => c,
                };
                for (o, v) in rgb.iter_mut().zip(c) {
                    *o += v * wt;
                }
            }
            for c in rgb {
                rgba8.push((c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            }
            rgba8.push(255);
        }
    }
    TextureData {
        name: format!("terrain chunk {cx0},{cy0}"),
        width: w as u32,
        height: h as u32,
        pixels: crate::scene::TexturePixels::rgba(rgba8),
        verdicts: None,
    }
}

/// The terrain as the GPU blends it: every ground a layer of one texture array at full
/// resolution, and per cell the up to three grounds of its mix with their weights. The shader
/// mixes the four nearest cell centres with the same smoothstep falloff as [`texel_weights`],
/// so a border cross-fades over one cell, and samples each ground at the texture's own
/// resolution with mipmaps and anisotropic filtering (no bake).
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainSurface {
    /// Cells per map side.
    pub side: usize,
    /// One square RGBA image per ground, all the same size: the ground's base map. Shared
    /// (Arc): a scene hand-over clones the scene, and the 264 MB of ground images were 235 ms of
    /// that clone and a second copy in RAM (PERF-01-SCENE-61); a writer uses Arc::make_mut.
    pub layers: std::sync::Arc<Vec<TextureData>>,
    /// Per ground, the same size: its second stage (the `...D` map), mixed in as
    /// `BASE_SHARE * base + (1 - BASE_SHARE) * second`.
    pub detail_layers: std::sync::Arc<Vec<TextureData>>,
    /// Per ground: its generated normal map of the **second stage** (`<...D>_n.ktx2`, ours,
    /// `RENDER-01-83`), one slice per detail layer at the same slice indices. A ground without a
    /// generated map (a painted or flat picture, or no HD tier) holds the neutral `(128, 128)`
    /// texel, which is exactly no tilt; empty draws no detail normal at all. The bundle is capped
    /// at 256² (`ground_array::NORMAL_SIDE`), unlike the colour stages.
    pub normal_layers: std::sync::Arc<Vec<TextureData>>,
    /// Per ground: its second stage repeats its base's texels (the ground ships no `...D` map),
    /// so the renderer binds the base's array to both (PERF-01-RAM).
    pub detail_is_base: Vec<bool>,
    /// Per ground: its base map's and its second stage's rows run bottom first
    /// ([`crate::art::GroundFile::mirrored`]). Shorter than the layers: the rest are not.
    pub mirrored: Vec<[bool; 2]>,
    /// The first layer index that is a `Ground::LandscapeD` layer (round 47): layers from here
    /// on draw the `...D` picture alone, at the second stage's repeat — the engine's edge-tile
    /// look — instead of the base/second mix at two scales. Layers before it blend as before.
    pub d_variant_from: usize,
    /// Per cell (`y * side + x`): the layer of each mix entry (unused entries 0, weight 0).
    pub cell_layers: Vec<[u8; 4]>,
    /// Per cell: the weight of each mix entry, `0..=255`.
    pub cell_weights: Vec<[u8; 4]>,
    /// Cells one repeat of the second stage covers.
    pub repeat_cells: f32,
    /// Base-map repeats per second-stage repeat: the blocks' tilings are cells per repeat, so
    /// `d / base` = 4 / 16 for the shipped grounds (`live::ground_periods`, MAP-01-T2).
    pub base_repeats: f32,
    /// The scene mesh the terrain pipeline draws (other terrain-kind nodes, the water, are not).
    pub mesh: usize,
    /// The landscape light map ([`crate::lighting`]); `None` draws the ground unlit.
    pub lightmap: Option<crate::lighting::Lightmap>,
    /// The raw height field the light map was swept from (`side x side`, row-major); the
    /// renderer re-sweeps the sun plane from it as the day passes. Empty: the light map stays.
    pub heights: Vec<u16>,
    /// The contact ground under placed things (RENDER-01-02x, `crate::terrain::contact_map`):
    /// `side * CONTACT_TEXELS_PER_CELL` squared darkening bytes, row-major; empty draws none.
    pub contact: Vec<u8>,
    /// The engine's ground overlay (MAP-01-T2, `crate::terrain_overlay`): per 2x2 block the
    /// slots' fans with their per-vertex blend values and strip states. Empty: the shader keeps
    /// the cell blend above.
    pub overlay: crate::terrain_overlay::TerrainOverlay,
}

/// One cell's ground mix, as the renderer's two data textures hold it
/// ([`TerrainSurface::cell_layers`] and [`TerrainSurface::cell_weights`], one texel per cell).
///
/// A tile stroke changes a handful of cells; [`crate::GpuRenderer::update_terrain_cells`] writes
/// exactly those texels, so a painted tile shows in the next frame instead of after a scene
/// rebuild.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellPaint {
    /// The cell's column, `0..side`.
    pub x: u16,
    /// The cell's row, `0..side`.
    pub y: u16,
    /// The layer of each mix entry (unused entries 0, weight 0), as [`encode_mix`] makes them;
    /// the fourth byte is an edge tile's under ground.
    pub layers: [u8; 4],
    /// The weight of each mix entry, `0..=255`; the fourth byte is the under-ground flag (255
    /// where `layers[3]` is in use).
    pub weights: [u8; 4],
}

impl CellPaint {
    /// The cell at `x, y` with `layers` and `weights`.
    pub fn new(x: u16, y: u16, layers: [u8; 4], weights: [u8; 4]) -> Self {
        Self {
            x,
            y,
            layers,
            weights,
        }
    }
}

/// The base map's share when a ground row has a second stage (0x008A13C0 hands the mix
/// 0x008A2170 the resampled `...D` buffer with 0x3F266666 = 0.65 and the base buffer with
/// 0x3EB33333 = 0.35: the `...D` map, the ground's picture, carries the larger share; the base
/// map is the fine grain repeated over it). Read the other way round before (0.65 base), the
/// ground lost the `...D` map's contrast: grass at the Greyfell start had a pixel spread of 12
/// against the original's 37..47 (RENDER-01-08).
pub const BASE_SHARE: f32 = 0.35;

/// A mix as up to three `(layer, weight)` entries, weights rounded to bytes that sum to 255 (the
/// largest absorbs the rounding).
pub fn encode_mix(mix: &[(usize, f32)]) -> ([u8; 4], [u8; 4]) {
    let mut entries: Vec<(usize, f32)> = mix.iter().copied().filter(|e| e.1 > 0.0).collect();
    entries.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    entries.truncate(3);
    let total: f32 = entries.iter().map(|e| e.1).sum();
    let mut layers = [0u8; 4];
    let mut weights = [0u8; 4];
    if total <= 0.0 {
        return (layers, weights);
    }
    let mut used = 0u32;
    for (i, (layer, w)) in entries.iter().enumerate().skip(1) {
        let byte = ((w / total) * 255.0).round().clamp(0.0, 255.0) as u8;
        if let (Some(l), Some(slot)) = (layers.get_mut(i), weights.get_mut(i)) {
            *l = u8::try_from(*layer).unwrap_or(u8::MAX);
            *slot = byte;
        }
        used += u32::from(byte);
    }
    if let Some((layer, _)) = entries.first() {
        layers[0] = u8::try_from(*layer).unwrap_or(u8::MAX);
        weights[0] = u8::try_from(255u32.saturating_sub(used)).unwrap_or(0);
    }
    (layers, weights)
}

/// `image` resampled bilinearly (repeating) to a `side x side` square.
pub fn resample_square(image: &GroundImage, side: usize) -> Vec<u8> {
    // The alpha resamples with the colour (round 47 round 2, look2-r47): a ground's alpha is
    // its blend strip (MAP-01-T2) and the terrain shader cuts the edge cells by it — this
    // function wrote opaque alpha for every texel, so the strip atlas never reached the GPU
    // and every strip cut stayed dead (`has_strip` 0, cut 1).
    let mut out = Vec::with_capacity(side * side * 4);
    for y in 0..side {
        for x in 0..side {
            let (u, v) = (
                (x as f32 + 0.5) / side as f32,
                (y as f32 + 0.5) / side as f32,
            );
            let (c, a) = if image.width == side && image.height == side {
                let at = (y * side + x) * 4;
                let px = |k: usize| image.rgba8.get(at + k).copied().map_or(0.0, f32::from) / 255.0;
                ([px(0), px(1), px(2)], px(3))
            } else {
                image.sample_rgba(u, v)
            };
            for ch in c {
                out.push((ch.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            }
            out.push((a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    #[test]
    fn a_mix_encodes_to_bytes_that_sum_to_255() {
        let (l, w) = encode_mix(&[(3, 0.25), (7, 0.75)]);
        assert_eq!((l[0], l[1]), (7, 3));
        assert_eq!(u32::from(w[0]) + u32::from(w[1]) + u32::from(w[2]), 255);
        assert_eq!(w[1], 64);
        let (l, w) = encode_mix(&[(5, 1.0)]);
        assert_eq!((l[0], w[0], w[1]), (5, 255, 0));
    }

    use super::*;

    fn numbers() -> Vec<u8> {
        let mut n = vec![0u8; 63];
        n[1] = 10;
        n[2] = 20;
        n[3] = 30;
        n[32] = 10 + 0x77;
        n
    }

    fn entry(b: [u8; 6], base: u8) -> [u8; 14] {
        let mut e = [0u8; 14];
        e[..6].copy_from_slice(&b);
        e[7] = base;
        e
    }

    #[test]
    fn a_base_tile_is_one_ground() {
        let m = tile_mix(1, &entry([1, 0, 0, 255, 0, 0], 1), &numbers());
        assert_eq!(m, vec![(Ground::Landscape(10), 1.0)]);
    }

    #[test]
    fn an_edge_variant_slot_is_the_d_picture() {
        // Retired 2026-11-06 (look-r47): the slot-32 rule said "the same ground" and drew the
        // base map. The shipped edge tiles carry slots `32..=62` (the `...D` rows) and the
        // original draws their picture — the `...D` map's RGB, tileable, at the 4-cell repeat
        // (Screenshots/ground.png vs orig_ground.png; the Greyfell start path's edge tiles
        // 245/251/229 decode to slots 53/59/37). The D-variant is its own ground.
        let m = tile_mix(224, &entry([32, 0, 0, 255, 0, 0], 1), &numbers());
        assert_eq!(m, vec![(Ground::LandscapeD(10), 1.0)]);
    }

    #[test]
    fn a_mixed_tile_lerps_by_byte_four() {
        let m = tile_mix(32, &entry([1, 2, 0, 127, 128, 0], 32), &numbers());
        assert_eq!(m.len(), 2);
        assert!((m[0].1 - (1.0 - 128.0 / 255.0)).abs() < 1e-6);
        assert!((m[1].1 - 128.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn a_third_texture_takes_byte_five_of_the_previous_mix() {
        let m = tile_mix(40, &entry([1, 2, 3, 0, 255, 51], 40), &numbers());
        let sum: f32 = m.iter().map(|x| x.1).sum();
        assert!((sum - 1.0).abs() < 1e-6);
        let c = m.iter().find(|x| x.0 == Ground::Landscape(30)).map(|x| x.1);
        assert!((c.unwrap_or(0.0) - 0.2).abs() < 1e-6);
    }

    #[test]
    fn an_unnamed_tile_falls_back_to_its_base_slot_or_flat() {
        let m = tile_mix(50, &entry([0, 0, 0, 0, 0, 0], 2), &numbers());
        assert_eq!(m, vec![(Ground::Landscape(20), 1.0)]);
        let m = tile_mix(51, &entry([0; 6], 0), &numbers());
        assert_eq!(m, vec![(Ground::Flat(51), 1.0)]);
    }

    fn two_grounds(x: usize, _y: usize) -> Vec<(Ground, f32)> {
        vec![(Ground::Landscape(if x < 2 { 1 } else { 2 }), 1.0)]
    }

    #[test]
    fn weights_are_pure_at_a_cell_centre_and_even_on_the_border() {
        let w = texel_weights(0.5, 0.5, 4, two_grounds);
        assert_eq!(w, vec![(Ground::Landscape(1), 1.0)]);
        let w = texel_weights(2.0, 1.5, 4, two_grounds);
        assert_eq!(w.len(), 2);
        assert!((w[0].1 - 0.5).abs() < 1e-6 && (w[1].1 - 0.5).abs() < 1e-6);
    }

    #[test]
    fn weights_sum_to_one_and_cross_fade_monotonically() {
        let mut last = 1.0;
        for i in 0..=10 {
            let fx = 1.5 + i as f32 / 10.0;
            let w = texel_weights(fx, 1.5, 4, two_grounds);
            let sum: f32 = w.iter().map(|x| x.1).sum();
            assert!((sum - 1.0).abs() < 1e-5);
            let left = w
                .iter()
                .find(|x| x.0 == Ground::Landscape(1))
                .map_or(0.0, |x| x.1);
            assert!(left <= last + 1e-6);
            last = left;
        }
        assert!(last < 1e-6);
    }

    #[test]
    fn a_baked_chunk_blends_two_flat_grounds_across_the_border() {
        let src = BakeSource {
            side: 4,
            mix_of: two_grounds,
            colour_of: |g| match g {
                Ground::Landscape(1) => GroundColour::Flat([1.0, 0.0, 0.0]),
                _ => GroundColour::Flat([0.0, 0.0, 1.0]),
            },
            repeat_cells: 3.0,
        };
        let t = bake_chunk(&src, 0, 0, 4, 1);
        assert_eq!((t.width, t.height), (64, 16));
        let texels = t.texels().unwrap();
        let px = |x: usize| texels[(x * 4)..(x * 4 + 3)].to_vec();
        assert_eq!(px(0), vec![255, 0, 0]);
        assert_eq!(px(63), vec![0, 0, 255]);
        let mid = px(32);
        assert!(mid[0] > 60 && mid[2] > 60, "border pixel is a mix: {mid:?}");
    }

    /// Three-way mixes that change cell to cell, so a chunk at the map edge and one in the middle
    /// both blend several grounds per texel.
    fn mixed(x: usize, y: usize) -> Vec<(Ground, f32)> {
        match (x * 3 + y * 5) % 4 {
            0 => vec![(Ground::Landscape(1), 1.0)],
            1 => vec![(Ground::Landscape(1), 0.25), (Ground::Landscape(2), 0.75)],
            2 => vec![(Ground::Landscape(2), 0.5), (Ground::Water, 0.5)],
            _ => vec![
                (Ground::Landscape(1), 0.2),
                (Ground::Landscape(2), 0.3),
                (Ground::Flat(7), 0.5),
            ],
        }
    }

    #[test]
    fn a_baked_chunk_is_the_texel_weights_blend_texel_for_texel() {
        let colour = |g: Ground| match g {
            Ground::Landscape(1) => GroundColour::Flat([0.9, 0.1, 0.3]),
            Ground::Landscape(2) => GroundColour::Flat([0.2, 0.7, 0.5]),
            Ground::Flat(_) => GroundColour::Flat([0.4, 0.4, 0.1]),
            _ => GroundColour::Flat([0.0, 0.2, 0.9]),
        };
        let src = BakeSource {
            side: 9,
            mix_of: mixed,
            colour_of: colour,
            repeat_cells: 3.0,
        };
        for (cx0, cy0, nx, ny) in [(0, 0, 4, 4), (3, 2, 4, 5), (5, 5, 3, 3)] {
            let t = bake_chunk(&src, cx0, cy0, nx, ny);
            let (w, h) = (nx * TEXELS_PER_CELL, ny * TEXELS_PER_CELL);
            let mut want = Vec::new();
            for ty in 0..h {
                for tx in 0..w {
                    let fx = cx0 as f32 + (tx as f32 + 0.5) / TEXELS_PER_CELL as f32;
                    let fy = cy0 as f32 + (ty as f32 + 0.5) / TEXELS_PER_CELL as f32;
                    let mut rgb = [0.0f32; 3];
                    for (g, wt) in texel_weights(fx, fy, src.side, mixed) {
                        let GroundColour::Flat(c) = colour(g) else {
                            continue;
                        };
                        for (o, v) in rgb.iter_mut().zip(c) {
                            *o += v * wt;
                        }
                    }
                    for c in rgb {
                        want.push((c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
                    }
                    want.push(255);
                }
            }
            assert_eq!(t.texels().unwrap(), want, "chunk {cx0},{cy0}");
        }
    }
}
