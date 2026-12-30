// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's minimap overview (chunk `0x35`): read, replace, regenerate.
//!
//! # What the chunk is
//!
//! `{prefix} + u32 width + u32 height + width·height·3` raster bytes (`docs/FORMATS.md` §6, Wave
//! AK/AN). The terminal tuple is **uniquely locatable** and every shipped raster is
//! `128 × 128 × 3 = 49,152 B`; `121 of 181` corpus maps carry the chunk, Greyfell does not. The
//! prefix is a list of labelled cell groups (the map's player seats and its labels), kept
//! **byte for byte**: only the picture is replaced.
//!
//! **The raster's byte order is B, G, R** (a 24-bit D3D surface), not R, G, B: the engine's own
//! empty texel is the bytes `(100, 0, 0)`, and the HUD gives a chunk-less or zero texel the colour
//! `(0, 0, 100)` (UI-01-38) - the same blue, red and blue exchanged. The proof is quantitative:
//! matched against the ground colours (which are RGBA with red first, [`tile_colours_textures`]),
//! the three `Coop_*` rasters sit **13.9** per channel from the swapped comparison and **22.4**
//! from the unswapped one. [`to_rgb`] converts a raster for display; [`generate`] writes the
//! file's own order.
//!
//! # What reads it
//!
//! The game **reads** the chunk in two places, so it is the map's minimap, not a spare raster:
//!
//! * the HUD minimap's per-cell colour (`CUiMinimap` raster builder `0x00B0A0C0`, UI-01-38): the
//!   overview texel at the cell (`16-bit 5-5-5`; `0` or no chunk gives `(0, 0, 100)`), then the
//!   water tint and the relief term;
//! * the LAN/free-game map list's picture (`imgMapShot_LANHost`, UI-01-66), stretched to
//!   `230 × 230`.
//!
//! # The rule the shipped rasters follow: tile colour plus relief
//!
//! The shipped picture is a **shaded classification**, not a flat average: a texel's colour is
//! its ground colour plus the engine's own **relief** term, exactly the sum the HUD adds when it
//! draws the minimap ([`relief_field`]; UI-01-38, `0x00B0A0C0`:
//! `((h - h(x, y+1)) + (h - h(x-1, y))) / 4`, clamped to ±128). The stored colour is
//! `ground · k + relief · s`; the two coefficients are fitted together against the three
//! `Coop_*` rasters ([`GROUND_GAIN`] 0.96, [`RELIEF_SCALE`] 0.90), and the relief averaged over
//! the cells a texel covers. With the right base (the ground rows' `D3DCOLOR`), the file's
//! B, G, R order and the water rule below, the three rasters come out at **4.45 / 2.93 / 3.64**
//! per channel (mean **3.67**, r68; the earlier rule without the gain sat at 4.52). Leaving one
//! map out of the fit moves the coefficients only to 0.88..0.92 and 0.96..0.97 and still improves
//! the held-out map, so the fit is not one map's accident.
//!
//! No shipped writer of the raster was decoded: the editor's `SaveMap` (Editor v1.52,
//! `0x0066E140` per `docs/FORMATS.md` §6) sits in a SecuROM-protected section (`.dcrtext` entry
//! stub, `XPROT`), so its body is not readable; the game has no writer at all. The rule above is
//! therefore **fitted**, and MAP-01-11 records the fit and its residual.
//!
//! # Water cells: the HUD's own tint
//!
//! A texel the map's water bodies cover is not its ground colour: it is the HUD's water tint
//! (UI-01-38, `0x00B0A0C0`: `r, g / 1.4`, `b = 150`, then the relief on every channel),
//! [`water_tint`]. The bodies come from the map's own `0x28` sources flooded over its heights
//! ([`water_cells`], the rule of [`super::water::flood`]). Fitted against the three `Coop_*`
//! rasters, the stored water texels give a slope of 0.70..0.71 on the ground row's `D3DCOLOR`
//! (`1 / 1.4 = 0.714`), a blue that plateaus at exactly 150 and a relief coefficient of 0.7..1.1.
//! The depth only decides *whether* a cell is water; the tint is the same in the shallows and in
//! the deep (the residual on the shore texels is the picture's soft edge, not a depth ramp).
//! Over the three maps the water mean |Δ| falls from **~50** (water drawn as land) to **~4.6**,
//! and the whole picture from 7.2 to 3.67 (r68's measurement).
//!
//! Three per-tile colour sources exist, in increasing fidelity:
//!
//! * [`tile_colours_palette`] — the editor's tiling palette ([`super::overlay::tile_colour`]); the
//!   fallback when no install art is open.
//! * [`tile_colours_blocks`] — the ground rows' flat `D3DCOLOR` (`mesh/landscape_island_textures.msb`,
//!   block byte `0xA2`: B, G, R; MAP-01-T2), mixed by `terrain_blend::tile_mix`'s weights — the
//!   engine's own texture factor for the ground.
//! * [`tile_colours_textures`] — the landscape textures' **average pixel colour**, the rule the
//!   game's own chunk-less minimap fallback uses (`apps/openforce/src/ingame/minimap.rs`,
//!   `ground_colours`, UI-01-38 (d)).
//!
//! The three are measured against the shipped rasters in
//! `a_corpus_map_regenerates_and_the_differences_are_measured`; the numbers live in
//! `docs/spec/MAP-01.md` (MAP-01-11). Over three `Coop_*` maps, in the file's own B, G, R order,
//! the flat `D3DCOLOR` rule sits at mean |Δ| **12.96** per channel, the texture average at 13.05
//! and the palette at 40.67 (each re-measured under the r55 centred texel window; the r52 table's
//! 13.41 was edge-aligned); the shaded, gained `D3DCOLOR` rule reaches **3.67** (r68; 4.52 with
//! the gain at 1.0, which is the r55 rule). The shaded rule is the default; the texture average is
//! the fallback when a ground row carries no colour and the palette the one without install art.

use std::collections::BTreeMap;

use sf_map::MapDocument;
use sf_render::art::Art;
use sf_render::terrain_blend::{tile_mix, Ground};

/// The shipped raster's side, texels (every corpus payload closes on this).
pub const SIDE: usize = 128;
/// The chunk's base id.
pub const CHUNK_ID: u16 = 0x35;
/// The bytes one texel costs.
pub const TEXEL: usize = 3;
/// The colour of a texel over the void, in the raster's own byte order (`B, G, R`): the engine's
/// empty blue `(0, 0, 100)` (UI-01-38; UI-01-66's modal corner colour, read as bytes).
pub const EMPTY: [u8; 3] = [100, 0, 0];
/// The largest raster side the parser accepts (a bound on the reader, not a claim).
pub const MAX_SIDE: u32 = 4096;
/// The block byte whose `D3DCOLOR` (B, G, R) is a ground's flat texture factor (MAP-01-T2; the
/// engine keeps it at the row's `+0xDC`, `sf_render::live`'s `BLOCK_COLOUR_AT`).
pub const BLOCK_COLOUR_AT: usize = 0xA2;
/// Terrain samples per texture when a texture average is taken (the app's own rule samples about
/// this many texels of a landscape map).
const TEXTURE_SAMPLES: usize = 4096;
/// How much of the engine's relief term the stored overviews carry, fitted **jointly** with
/// [`GROUND_GAIN`] (the two trade off against each other): the leave-one-map-out folds fit
/// 0.88..0.92, so 0.90 is the round value inside that interval (MAP-01-11, r68). The earlier 0.8
/// came from a per-channel regression with the base held at 1.0, which over-estimated the base and
/// therefore under-estimated the relief.
pub const RELIEF_SCALE: f32 = 0.90;
/// What the stored picture multiplies the ground row's `D3DCOLOR` by, fitted: the overview is a
/// **render**, so it is slightly darker than the flat texture factor (0.96 in the joint fit;
/// 0.96..0.97 in the leave-one-map-out folds; MAP-01-11, r68). The HUD applies nothing - it reads
/// the stored byte as it is.
pub const GROUND_GAIN: f32 = 0.96;
/// The relief term's own clamp, the engine's ±128 (UI-01-38).
pub const RELIEF_CLAMP: f32 = 128.0;
/// The divisor the HUD applies to a water cell's red and green before it adds the relief
/// (UI-01-38, `0x00B0A0C0`: `r, g / 1.4`). MAP-01-11 fits the same factor in the stored
/// rasters: 0.70..0.71 against the ground row's `D3DCOLOR` (`1 / 1.4 = 0.714`).
pub const WATER_TINT_DIVISOR: f32 = 1.4;
/// The blue a water cell is set to (the HUD's `b = 150`), before the relief is added.
/// The stored rasters' water texels plateau at exactly this byte.
pub const WATER_BLUE: f32 = 150.0;

/// Where the `width, height` tuple of a `0x35` payload is and what it declares:
/// `(offset, width, height)`, with `offset + 8 + width·height·3 == payload.len()`.
///
/// The tuple is searched from the end, so a prefix that happens to contain the same words cannot
/// steal the answer from the tuple the picture closes on.
pub fn raster_at(payload: &[u8]) -> Option<(usize, u32, u32)> {
    if payload.len() < 8 {
        return None;
    }
    let mut at = payload.len() - 8;
    loop {
        let word = |off: usize| -> Option<u32> {
            let b = payload.get(off..off + 4)?;
            Some(u32::from_le_bytes([
                *b.first()?,
                *b.get(1)?,
                *b.get(2)?,
                *b.get(3)?,
            ]))
        };
        let (Some(width), Some(height)) = (word(at), word(at + 4)) else {
            return None;
        };
        if width > 0
            && height > 0
            && width <= MAX_SIDE
            && height <= MAX_SIDE
            && (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(TEXEL))
                .and_then(|n| n.checked_add(at + 8))
                == Some(payload.len())
        {
            return Some((at, width, height));
        }
        at = at.checked_sub(1)?;
    }
}

/// The version word of an overview the editor adds to a map that carried none: the corpus's
/// current layout (`4`, labelled cells with two tags; `docs/FORMATS.md` MAP-01-11).
pub const NEW_CHUNK_VERSION: u16 = 4;

/// The payload of an overview the map did not carry: a prefix of four empty groups of labelled
/// cells (the corpus nests 4 to 8 groups; an empty list is a closed prefix), then the
/// `width, height` tuple and the raster.
pub fn new_payload(raster: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + 8 + raster.len());
    out.extend_from_slice(&[0u8; 16]);
    out.extend_from_slice(&(SIDE as u32).to_le_bytes());
    out.extend_from_slice(&(SIDE as u32).to_le_bytes());
    out.extend_from_slice(raster);
    out
}

/// The raster the payload carries, row-major in the file's own `B, G, R` order (see the module
/// docs; [`to_rgb`] converts it for display).
pub fn raster_of(payload: &[u8]) -> Vec<u8> {
    match raster_at(payload) {
        Some((at, _, _)) => payload.get(at + 8..).unwrap_or(&[]).to_vec(),
        None => Vec::new(),
    }
}

/// The payload with its raster replaced, the prefix (and the tuple) kept as they are. A payload
/// whose tuple does not close comes back unchanged.
pub fn replace_raster(payload: &[u8], raster: &[u8]) -> Vec<u8> {
    match raster_at(payload) {
        Some((at, width, height)) => {
            let want = (width as usize) * (height as usize) * TEXEL;
            if raster.len() != want {
                return payload.to_vec();
            }
            let mut out = Vec::with_capacity(at + 8 + want);
            out.extend_from_slice(payload.get(..at + 8).unwrap_or(&[]));
            out.extend_from_slice(raster);
            out
        }
        None => payload.to_vec(),
    }
}

/// Which rule colours a tile for the regenerated raster (see the module's docs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MinimapRule {
    /// The tile's ground colour plus the engine's relief term ([`RELIEF_SCALE`]); the rule the
    /// shipped rasters follow most closely (MAP-01-11).
    #[default]
    Shaded,
    /// The ground rows' flat `D3DCOLOR` (MAP-01-T2), without relief.
    Blocks,
    /// The landscape textures' average pixel colour (the game's chunk-less rule, UI-01-38 (d)).
    Textures,
    /// The editor's tiling palette; the fallback without install art.
    Palette,
}

impl MinimapRule {
    /// Every rule, in the panel's order.
    pub const ALL: [MinimapRule; 4] = [
        MinimapRule::Shaded,
        MinimapRule::Blocks,
        MinimapRule::Textures,
        MinimapRule::Palette,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MinimapRule::Shaded => "Shaded (tile + relief)",
            MinimapRule::Blocks => "D3DCOLOR",
            MinimapRule::Textures => "Texture average",
            MinimapRule::Palette => "Palette (no art)",
        }
    }

    /// The rule named by a scripted step (`terrain:minimap=textures`).
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "shaded" | "relief" => MinimapRule::Shaded,
            "d3dcolor" | "blocks" => MinimapRule::Blocks,
            "textures" | "texture" | "average" => MinimapRule::Textures,
            "palette" => MinimapRule::Palette,
            _ => return None,
        })
    }

    /// The per-tile colours this rule gives the map, `None` when the rule needs install art the
    /// caller does not have.
    pub fn colours(self, doc: &MapDocument, art: Option<&Art>) -> Option<TileColours> {
        match (self, art) {
            (MinimapRule::Shaded, Some(art)) => {
                Some(with_relief(tile_colours_blocks(doc, art), doc))
            }
            // Without art the palette still gives a plausible base; relief needs no art.
            (MinimapRule::Shaded, None) => Some(with_relief(tile_colours_palette(doc), doc)),
            (MinimapRule::Blocks, Some(art)) => Some(tile_colours_blocks(doc, art)),
            (MinimapRule::Textures, Some(art)) => Some(tile_colours_textures(doc, art)),
            (MinimapRule::Blocks | MinimapRule::Textures, None) => None,
            (MinimapRule::Palette, _) => Some(tile_colours_palette(doc)),
        }
    }
}

/// The colour of each tile id the map's own table uses, `0..=255`, from the grounds the tile
/// mixes; optionally the engine's per-cell relief ([`relief_field`]) the texel adds on top.
/// `source` names where the colours came from (for the panel and the scene's notes).
#[derive(Clone, Debug, PartialEq)]
pub struct TileColours {
    table: Vec<Option<[u8; 3]>>,
    relief: Option<Vec<f32>>,
    /// The map's flooded cells, row-major over the tile layer's side (`true` where a water body
    /// stands), when the rule tints water (the [`MinimapRule::Shaded`] rule). `None` otherwise.
    water: Option<Vec<bool>>,
    /// A short description of the rule, e.g. "landscape texture averages".
    pub source: &'static str,
    /// A picture that **stands in for the HUD's own drawing** (a map without a stored overview):
    /// the texel takes the base as it is, without [`GROUND_GAIN`], because the HUD applies no gain
    /// - it reads a stored byte, and this picture is what it would read.
    pub hud: bool,
}

impl TileColours {
    /// A tile's colour, `None` for the void (tile 0 has no ground) and for a tile the map's table
    /// leaves undefined.
    pub fn colour(&self, tile: u8) -> Option<[u8; 3]> {
        self.table.get(usize::from(tile)).copied().flatten()
    }

    /// Whether no tile of the table resolved a colour.
    pub fn is_empty(&self) -> bool {
        self.table.iter().all(Option::is_none)
    }
}

/// The engine's per-cell relief term (UI-01-38, `0x00B0A0C0`):
/// `((h - h(x, y+1)) + (h - h(x-1, y))) / 4`, clamped to ±128. `None` when the map carries no
/// height field. Cells whose neighbour lies outside the map take that neighbour as themselves,
/// so the border has no invented slope.
pub fn relief_field(doc: &MapDocument) -> Option<Vec<f32>> {
    let side = usize::from(doc.map_size()?);
    let heights = doc.height_field()?;
    if side == 0 || heights.len() < side * side {
        return None;
    }
    Some(relief_from_heights(side, &heights))
}

/// The relief field over a `side × side` row-major height array (the pure part of
/// [`relief_field`]); a `heights` shorter than `side²` reads as zero.
pub fn relief_from_heights(side: usize, heights: &[u16]) -> Vec<f32> {
    let h = |x: isize, y: isize| -> f32 {
        if x < 0 || y < 0 || x >= side as isize || y >= side as isize {
            return 0.0;
        }
        let at = (y as usize) * side + x as usize;
        heights.get(at).map(|v| f32::from(*v)).unwrap_or(0.0)
    };
    let mut out = Vec::with_capacity(side * side);
    for y in 0..side {
        for x in 0..side {
            let c = h(x as isize, y as isize);
            // An out-of-map neighbour is the cell itself: no difference across the border.
            let down = if y + 1 >= side {
                c
            } else {
                h(x as isize, y as isize + 1)
            };
            let left = if x == 0 {
                c
            } else {
                h(x as isize - 1, y as isize)
            };
            let relief = ((c - down) + (c - left)) / 4.0;
            out.push(relief.clamp(-RELIEF_CLAMP, RELIEF_CLAMP));
        }
    }
    out
}

/// Attach the map's relief field and its flooded cells to a tile colour table: the
/// [`MinimapRule::Shaded`] rule. A cell a `0x28` body covers takes the HUD's water tint
/// ([`water_tint`]) instead of its ground colour.
fn with_relief(mut colours: TileColours, doc: &MapDocument) -> TileColours {
    colours.relief = relief_field(doc);
    colours.water = water_cells(doc);
    colours
}

/// The map's flooded cells, row-major over the tile layer's side: `true` where one of the
/// `0x28` sources' bodies stands (the engine's flood, [`super::water::flood`], the same mask the
/// water panel and the scene draw). `None` when the map names no water or has no height field.
pub fn water_cells(doc: &MapDocument) -> Option<Vec<bool>> {
    let side = doc.map_size()?;
    let heights = doc.height_field()?;
    let list = crate::terrain::water::WaterList::from_document(doc)?;
    let mut out = vec![false; usize::from(side) * usize::from(side)];
    for body in crate::terrain::water::flood(&list, side, &heights)
        .into_iter()
        .flatten()
    {
        for (x, y) in body.cells {
            let at = usize::from(y) * usize::from(side) + usize::from(x);
            if let Some(slot) = out.get_mut(at) {
                *slot = true;
            }
        }
    }
    Some(out)
}

/// A flooded cell's display colour before the texel average, the HUD's water tint (UI-01-38,
/// `0x00B0A0C0`): the ground base's red and green divided by [`WATER_TINT_DIVISOR`], its blue set
/// to [`WATER_BLUE`], then the relief added to every channel. `base` is the ground row's
/// `D3DCOLOR` (MAP-01-T2); the cubic metres of water above the cell only decide *that* it is
/// water, the tint is the same in the shallows and in the deep.
pub fn water_tint(base: [u8; 3], shade: f32) -> [f32; 3] {
    [
        f32::from(base[0]) / WATER_TINT_DIVISOR + shade,
        f32::from(base[1]) / WATER_TINT_DIVISOR + shade,
        WATER_BLUE + shade,
    ]
}

/// The base a flooded cell takes when the map's ground rows leave it without a colour: the
/// editor's water palette key ([`super::overlay::WATER_KEY`]), the same stand-in the tile view
/// draws for a flooded cell with no textured tile.
fn water_base() -> [u8; 3] {
    let c = super::overlay::tile_colour(super::overlay::WATER_KEY);
    [0, 1, 2].map(|i| (c.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

/// The map's tile table (chunk 3) as 14-byte entries and the slot → landscape numbers (chunk 4).
fn tiles_and_numbers(doc: &MapDocument) -> (BTreeMap<u8, [u8; 14]>, Vec<u8>) {
    let numbers: Vec<u8> = doc
        .chunks_with(4)
        .into_iter()
        .next()
        .map(|c| c.payload.iter().take(63).copied().collect())
        .unwrap_or_default();
    let mut table = BTreeMap::new();
    if let Some(chunk) = doc.chunks_with(3).into_iter().next() {
        for tile in 0..=255u8 {
            let at = usize::from(tile) * 14;
            if let Some(src) = chunk
                .payload
                .get(at..at + 14)
                .and_then(|s| <[u8; 14]>::try_from(s).ok())
            {
                table.insert(tile, src);
            }
        }
    }
    (table, numbers)
}

/// Per-tile colours from one rule: the weighted mean of each tile's own grounds' colours.
fn per_tile(
    doc: &MapDocument,
    colour_of: impl Fn(Ground) -> Option<[f32; 3]>,
    source: &'static str,
) -> TileColours {
    let (table, numbers) = tiles_and_numbers(doc);
    let mut out = Vec::with_capacity(256);
    for tile in 0..=255u8 {
        let Some(entry) = table.get(&tile) else {
            out.push(None);
            continue;
        };
        let (mut sum, mut weight) = ([0f32; 3], 0f32);
        for (ground, w) in tile_mix(tile, entry, &numbers) {
            let Some(colour) = colour_of(ground) else {
                continue;
            };
            for (s, c) in sum.iter_mut().zip(colour.iter()) {
                *s += c * w;
            }
            weight += w;
        }
        out.push(
            (weight > 0.0).then(|| sum.map(|s| ((s / weight).clamp(0.0, 1.0) * 255.0 + 0.5) as u8)),
        );
    }
    TileColours {
        table: out,
        relief: None,
        water: None,
        source,
        hud: false,
    }
}

/// The colours of the picture a map WITHOUT a `0x35` chunk gets in the left bar: what the game's
/// minimap does for such a map (`apps/openforce/src/ingame/minimap.rs`, UI-01-38 (d)): each
/// tile takes the average pixel colour of its landscape textures, water cells the HUD's tint and
/// the relief shades it. Without install art the tiling palette stands in (it is only a legend:
/// a different colour per tile id, so it looks like noise).
///
/// The relief is the HUD's own term at full strength (UI-01-38, `0x00B0A0C0` adds it with no
/// factor) and the base is not gained: the HUD applies neither, so the picture is what it would
/// read. [`RELIEF_SCALE`] is only the fit of the *stored* rasters, which carry most of it; a
/// picture that stands in for the HUD's own drawing therefore takes the field at
/// `1 / RELIEF_SCALE` so the texel's `RELIEF_SCALE` brings it back to 1.0, and sets
/// [`TileColours::hud`] so [`GROUND_GAIN`] is not applied either.
pub fn fallback_colours(doc: &MapDocument, art: Option<&Art>) -> TileColours {
    let colours = match art {
        Some(art) => with_relief(tile_colours_textures(doc, art), doc),
        None => with_relief(tile_colours_palette(doc), doc),
    };
    at_hud_strength(colours)
}

/// The colours turned into what the **HUD** would read: the relief field raised so a texel's
/// [`RELIEF_SCALE`] lands on the HUD's 1.0, and [`TileColours::hud`] set so the ground gain is not
/// applied (the HUD reads the stored byte as it is; only an overview *render* is darker).
fn at_hud_strength(mut colours: TileColours) -> TileColours {
    if let Some(relief) = colours.relief.as_mut() {
        for term in relief.iter_mut() {
            *term /= RELIEF_SCALE;
        }
    }
    colours.hud = true;
    colours
}

/// The tiling view's palette ([`super::overlay::tile_colour`]); used when no install art is open.
pub fn tile_colours_palette(doc: &MapDocument) -> TileColours {
    per_tile(
        doc,
        |ground| {
            let key = match ground {
                Ground::Landscape(n) | Ground::Flat(n) => usize::from(n),
                Ground::LandscapeD(n) => usize::from(n) + 0x100,
                Ground::Water => super::overlay::WATER_KEY,
            };
            let c = super::overlay::tile_colour(key);
            Some([c.first().copied()?, c.get(1).copied()?, c.get(2).copied()?])
        },
        "the editor's tile palette",
    )
}

/// The ground rows' flat `D3DCOLOR` per block (`mesh/landscape_island_textures.msb`, byte
/// `0xA2`, B, G, R; MAP-01-T2), normalised to `0..=1`.
fn block_colours(art: &Art) -> BTreeMap<u8, [f32; 3]> {
    let mut out = BTreeMap::new();
    let Some(doc) = art
        .read("mesh/landscape_island_textures.msb")
        .and_then(|b| sf_assets::MsbDocument::parse(&b).ok())
    else {
        return out;
    };
    for (i, block) in doc.submeshes.iter().enumerate() {
        let Ok(n) = u8::try_from(i) else {
            continue;
        };
        if let Some([b, g, r]) = block
            .material_raw
            .get(BLOCK_COLOUR_AT..BLOCK_COLOUR_AT + 3)
            .and_then(|c| <[u8; 3]>::try_from(c).ok())
        {
            out.insert(
                n,
                [
                    f32::from(r) / 255.0,
                    f32::from(g) / 255.0,
                    f32::from(b) / 255.0,
                ],
            );
        }
    }
    out
}

/// Per-tile colours from the ground rows' flat `D3DCOLOR` (the engine's texture factor).
pub fn tile_colours_blocks(doc: &MapDocument, art: &Art) -> TileColours {
    let blocks = block_colours(art);
    per_tile(
        doc,
        |ground| match ground {
            Ground::Landscape(n) => blocks.get(&n).copied(),
            // A `D`-variant ground's block sits 0x77 rows on (MAP-01-T2).
            Ground::LandscapeD(n) => n.checked_add(0x77).and_then(|r| blocks.get(&r).copied()),
            _ => None,
        },
        "the ground rows' D3DCOLOR",
    )
}

/// Per-tile colours from the landscape textures' average pixel colour: the game's own chunk-less
/// minimap fallback (`apps/openforce/src/ingame/minimap.rs`, `ground_colours`; UI-01-38 (d)).
pub fn tile_colours_textures(doc: &MapDocument, art: &Art) -> TileColours {
    let (_, numbers) = tiles_and_numbers(doc);
    let mut averages: BTreeMap<u8, [f32; 3]> = BTreeMap::new();
    for &n in &numbers {
        if n == 0 || averages.contains_key(&n) {
            continue;
        }
        if let Some(colour) = landscape_average(art, n) {
            averages.insert(n, colour);
        }
    }
    per_tile(
        doc,
        |ground| match ground {
            Ground::Landscape(n) | Ground::LandscapeD(n) => averages.get(&n).copied(),
            _ => None,
        },
        "the landscape textures' average colour",
    )
}

/// One landscape texture's mean pixel colour, sampled at about [`TEXTURE_SAMPLES`] texels (the
/// app's own `ground_colours` rule).
fn landscape_average(art: &Art, n: u8) -> Option<[f32; 3]> {
    let texture = art
        .landscape_texture(u16::from(n))
        .and_then(|p| art.decoded_texture_at(p))?;
    let texels = texture.texels().ok()?;
    let bytes: &[u8] = &texels;
    let px = bytes.as_chunks::<4>().0;
    if px.is_empty() {
        return None;
    }
    let step = (px.len() / TEXTURE_SAMPLES).max(1);
    let (mut sum, mut count) = ([0f32; 3], 0f32);
    for p in px.iter().step_by(step) {
        for (s, c) in sum.iter_mut().zip(p.iter()) {
            *s += f32::from(*c) / 255.0;
        }
        count += 1.0;
    }
    (count > 0.0).then(|| sum.map(|s| s / count))
}

/// The cells a raster texel covers, `[x0, x1) x [y0, y1)`.
///
/// The cell of a texel's **centre** on a map that is `k` times the raster's side is
/// `tx * cells / SIDE` — not the left edge of the texel's block. The stored overviews are
/// registered that way (round 55, e-mapview: on the three Coop maps the whole-picture residual
/// falls from 5.92 to 4.54 when the block is shifted left by half a texel, and every other
/// alignment is worse), so the window is the texel's width centred on that cell: half a texel to
/// the left of the block an edge-aligned grid would use. A map smaller than the raster gets no
/// shift (its texels are narrower than a cell).
pub(crate) fn texel_span(side: u16, tx: usize, ty: usize) -> (usize, usize, usize, usize) {
    let cells = usize::from(side);
    let span = |t: usize| -> (usize, usize) {
        let lo = t.saturating_mul(cells) / SIDE;
        let hi = ((t + 1) * cells / SIDE).max(lo + 1).min(cells);
        let half = i32::try_from((hi - lo) / 2).unwrap_or(0);
        if half == 0 {
            return (lo, hi);
        }
        let last = i32::try_from(cells.saturating_sub(1)).unwrap_or(0);
        let lo2 = (i32::try_from(lo).unwrap_or(0) - half).clamp(0, last) as usize;
        let hi2 = (i32::try_from(hi).unwrap_or(0) - half).clamp(
            i32::try_from(lo2 + 1).unwrap_or(1),
            i32::try_from(cells).unwrap_or(1),
        ) as usize;
        (lo2, hi2)
    };
    let (x0, x1) = span(tx);
    let (y0, y1) = span(ty);
    (x0, x1, y0, y1)
}

/// How the texel rule turns a cell's ground base into a texel byte (the fitted part of
/// MAP-01-11). The shipped rasters are a **render**, not a palette: the ground row's `D3DCOLOR` is
/// the engine's texture factor and the overview is the render of the map under it, so the rule fits
/// two numbers - the relief's share and a gain on the base - and the defaults are the fitted ones.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TexelRule {
    pub relief_scale: f32,
    pub gain: f32,
}

impl Default for TexelRule {
    fn default() -> Self {
        Self {
            relief_scale: RELIEF_SCALE,
            gain: GROUND_GAIN,
        }
    }
}

impl TexelRule {
    /// The gain a picture's base takes: none for the HUD stand-in, [`GROUND_GAIN`] otherwise.
    fn gain(self, colours: &TileColours) -> f32 {
        if colours.hud {
            1.0
        } else {
            self.gain
        }
    }
}

/// The mean tile colour of the cells a texel's block covers under `rule`: `None` for a block whose
/// cells are all void (tile 0) or outside the map. `relief` is the per-cell field
/// [`relief_field`] returns, scaled and added to every channel, as the stored rasters do; a cell
/// the table's water mask covers takes the HUD's water tint ([`water_tint`]) instead of its ground
/// colour, in the same sum.
fn texel_colour_with(
    rule: TexelRule,
    side: u16,
    tiles: &[u8],
    colours: &TileColours,
    tx: usize,
    ty: usize,
) -> Option<[u8; 3]> {
    let cells = usize::from(side);
    let (x0, x1, y0, y1) = texel_span(side, tx, ty);
    let mut sum = [0f32; 3];
    let mut n = 0u32;
    let relief = colours.relief.as_deref();
    let water = colours.water.as_deref();
    for y in y0..y1 {
        for x in x0..x1 {
            let at = y * cells + x;
            let Some(tile) = tiles.get(at).copied() else {
                continue;
            };
            let shade = relief
                .and_then(|r| r.get(at))
                .map_or(0.0, |r| r * rule.relief_scale);
            let gain = rule.gain(colours);
            let colour = colours.colour(tile).map(|c| c.map(|v| f32::from(v) * gain));
            if water.and_then(|w| w.get(at)).copied().unwrap_or(false) {
                // A water cell keeps its ground base for red and green only; the tint is the
                // HUD's, and a base the ground rows leave undefined is the palette's water key.
                let base = colour
                    .map_or_else(water_base, |c| c.map(|v| v.clamp(0.0, 255.0).round() as u8));
                for (s, c) in sum.iter_mut().zip(water_tint(base, shade).iter()) {
                    *s += c;
                }
                n += 1;
                continue;
            }
            let Some(colour) = colour else {
                continue;
            };
            for (s, c) in sum.iter_mut().zip(colour.iter()) {
                *s += *c + shade;
            }
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    let count = n as f32;
    let rgb = sum.map(|s| (s / count).clamp(0.0, 255.0).round() as u8);
    // The raster stores a 24-bit D3D surface: blue, green, red.
    Some([rgb[2], rgb[1], rgb[0]])
}

/// [`texel_colour_with`] under the fitted rule ([`TexelRule::default`]); the tests read a single
/// texel through it.
#[cfg(test)]
fn texel_colour(
    side: u16,
    tiles: &[u8],
    colours: &TileColours,
    tx: usize,
    ty: usize,
) -> Option<[u8; 3]> {
    texel_colour_with(TexelRule::default(), side, tiles, colours, tx, ty)
}

/// The raster converted from the file's byte order (`B, G, R`) to display order (`R, G, B`); the
/// operation is its own inverse, so the same call prepares a raster for writing.
pub fn to_rgb(raster: &[u8]) -> Vec<u8> {
    let mut out = raster.to_vec();
    for px in out.as_chunks_mut::<TEXEL>().0 {
        px.swap(0, 2);
    }
    out
}

/// One cell's finished overview colour: its ground colour plus the relief term, or the HUD's
/// water tint where a body covers it; `None` for the void and for cells outside the map.
#[cfg(test)]
fn cell_pixel(
    side: u16,
    tiles: &[u8],
    colours: &TileColours,
    x: usize,
    y: usize,
) -> Option<[f32; 3]> {
    let cells = usize::from(side);
    if x >= cells || y >= cells {
        return None;
    }
    let at = y * cells + x;
    let tile = tiles.get(at).copied()?;
    let rule = TexelRule::default();
    let shade = colours
        .relief
        .as_ref()
        .and_then(|r| r.get(at))
        .map_or(0.0, |r| r * rule.relief_scale);
    let gain = rule.gain(colours);
    let colour = colours.colour(tile).map(|c| c.map(|v| f32::from(v) * gain));
    if colours
        .water
        .as_ref()
        .and_then(|w| w.get(at))
        .copied()
        .unwrap_or(false)
    {
        let base = colour.map_or_else(water_base, |c| c.map(|v| v.clamp(0.0, 255.0).round() as u8));
        return Some(water_tint(base, shade));
    }
    colour.map(|c| [c[0] + shade, c[1] + shade, c[2] + shade])
}

#[cfg(test)]
fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// A texel built from a **bilinear field** of the cell colours instead of a block mean: the
/// ground as the terrain shader blends it (the four nearest cell centres with the smoothstep
/// falloff, `sf_render::terrain_blend::texel_weights`' shape), sampled on a 4x4 grid over the
/// cells the texel covers. A stored overview is a downscaled render, not a block quantiser, so
/// this is the candidate rule the fit measures against the block mean (MAP-01-11).
#[cfg(test)]
pub fn texel_colour_blended(
    side: u16,
    tiles: &[u8],
    colours: &TileColours,
    tx: usize,
    ty: usize,
) -> Option<[u8; 3]> {
    let (x0, x1, y0, y1) = texel_span(side, tx, ty);
    let (w, h) = ((x1 - x0).max(1) as f32, (y1 - y0).max(1) as f32);
    const SAMPLES: usize = 4;
    let mut sum = [0f32; 3];
    let mut n = 0u32;
    for j in 0..SAMPLES {
        for i in 0..SAMPLES {
            let fx = x0 as f32 + (i as f32 + 0.5) * w / SAMPLES as f32;
            let fy = y0 as f32 + (j as f32 + 0.5) * h / SAMPLES as f32;
            let (gx, gy) = (fx - 0.5, fy - 0.5);
            let (bx, by) = (gx.floor(), gy.floor());
            let (sx, sy) = (smoothstep(gx - bx), smoothstep(gy - by));
            let mut acc = [0f32; 3];
            let mut weight = 0f32;
            for (dx, wx) in [(0.0f32, 1.0 - sx), (1.0, sx)] {
                for (dy, wy) in [(0.0f32, 1.0 - sy), (1.0, sy)] {
                    let wc = wx * wy;
                    if wc <= 0.0 {
                        continue;
                    }
                    let (cx, cy) = ((bx + dx).max(0.0) as usize, (by + dy).max(0.0) as usize);
                    if let Some(c) = cell_pixel(side, tiles, colours, cx, cy) {
                        for (s, v) in acc.iter_mut().zip(c.iter()) {
                            *s += v * wc;
                        }
                        weight += wc;
                    }
                }
            }
            if weight > 0.0 {
                for (s, v) in sum.iter_mut().zip(acc.iter()) {
                    *s += v / weight;
                }
                n += 1;
            }
        }
    }
    if n == 0 {
        return None;
    }
    let count = n as f32;
    let rgb = sum.map(|s| (s / count).clamp(0.0, 255.0).round() as u8);
    Some([rgb[2], rgb[1], rgb[0]])
}

/// [`generate`] with [`texel_colour_blended`] (the fit's candidate rule).
#[cfg(test)]
pub fn generate_blended(side: u16, tiles: &[u8], colours: &TileColours) -> Vec<u8> {
    let mut out = vec![0u8; SIDE * SIDE * TEXEL];
    for ty in 0..SIDE {
        for tx in 0..SIDE {
            let colour = texel_colour_blended(side, tiles, colours, tx, ty).unwrap_or(EMPTY);
            let at = (ty * SIDE + tx) * TEXEL;
            if let Some(slot) = out.get_mut(at..at + TEXEL) {
                slot.copy_from_slice(&colour);
            }
        }
    }
    out
}

/// Regenerate the `128 × 128` overview from the tile layer and a per-tile colour table: a texel
/// takes the mean of the tile colours it covers, plus the table's relief field scaled by
/// [`RELIEF_SCALE`] when it carries one, the empty colour over the void. The cells a texel covers
/// are centred on the cell the texel stands for ([`texel_span`]), as the stored pictures are. The
/// bytes come out in the file's own order (`B, G, R`), so the raster can replace the stored
/// picture as it is.
///
/// The HUD adds its own relief term when it draws (UI-01-38), but the shipped overviews already
/// carry **most** of it ([`RELIEF_SCALE`], MAP-01-11), so the stored picture is a shaded
/// classification; the rule without a relief field is the flat colour of the older rules.
pub fn generate(side: u16, tiles: &[u8], colours: &TileColours) -> Vec<u8> {
    generate_with(TexelRule::default(), side, tiles, colours)
}

/// [`generate`] under an explicit rule (the fit of MAP-01-11 measures candidates through this, and
/// a test proves the fitted rule beats the flat one).
fn generate_with(rule: TexelRule, side: u16, tiles: &[u8], colours: &TileColours) -> Vec<u8> {
    let mut out = vec![0u8; SIDE * SIDE * TEXEL];
    for ty in 0..SIDE {
        for tx in 0..SIDE {
            let colour = texel_colour_with(rule, side, tiles, colours, tx, ty).unwrap_or(EMPTY);
            let at = (ty * SIDE + tx) * TEXEL;
            if let Some(slot) = out.get_mut(at..at + TEXEL) {
                slot.copy_from_slice(&colour);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_overview_payload_closes_under_the_games_reader() {
        let raster = vec![7u8; SIDE * SIDE * TEXEL];
        let payload = new_payload(&raster);
        assert_eq!(raster_at(&payload), Some((16, SIDE as u32, SIDE as u32)));
        assert_eq!(raster_of(&payload), raster);
        let lm = sf_map::Lightmap::parse_versioned(0x35, NEW_CHUNK_VERSION, &payload)
            .expect("the reader accepts it");
        assert_eq!((lm.width, lm.height), (SIDE as u16, SIDE as u16));
        assert!(lm.markers.is_some_and(|m| m.groups.len() == 4));
    }

    fn payload(prefix: &[u8], raster: &[u8]) -> Vec<u8> {
        let mut p = prefix.to_vec();
        p.extend_from_slice(&(SIDE as u32).to_le_bytes());
        p.extend_from_slice(&(SIDE as u32).to_le_bytes());
        p.extend_from_slice(raster);
        p
    }

    #[test]
    fn the_tuple_is_found_and_the_raster_round_trips() {
        // A prefix whose bytes contain the tuple's own words: the search starts from the end.
        let mut prefix = vec![0x80u8, 0x00, 0x00, 0x00];
        prefix.extend_from_slice(&(SIDE as u32).to_le_bytes());
        prefix.extend_from_slice(&(SIDE as u32).to_le_bytes());
        let raster = vec![7u8; SIDE * SIDE * TEXEL];
        let p = payload(&prefix, &raster);
        let (at, w, h) = raster_at(&p).expect("the tuple closes");
        assert_eq!((w, h), (SIDE as u32, SIDE as u32));
        assert_eq!(at, prefix.len());
        assert_eq!(raster_of(&p), raster);
        assert_eq!(replace_raster(&p, &raster), p);
        let other = vec![9u8; SIDE * SIDE * TEXEL];
        let replaced = replace_raster(&p, &other);
        assert_eq!(raster_of(&replaced), other);
        assert_eq!(replaced.len(), p.len());
        assert!(raster_at(b"not a raster").is_none());
        assert!(replace_raster(b"not a raster", &raster) == b"not a raster");
    }

    #[test]
    fn a_generated_raster_is_128_square_and_keys_the_void() {
        let side = 16u16;
        let mut tiles = vec![0u8; 16 * 16];
        for slot in tiles.iter_mut().skip(16 * 8 + 2).take(4) {
            *slot = 5;
        }
        let mut table = vec![None; 256];
        if let Some(slot) = table.get_mut(5) {
            *slot = Some([200, 60, 40]);
        }
        let colours = TileColours {
            table,
            relief: None,
            water: None,
            source: "the test",
            hud: false,
        };
        let raster = generate(side, &tiles, &colours);
        assert_eq!(raster.len(), SIDE * SIDE * TEXEL);
        assert_eq!(
            raster.get(0..3),
            Some(EMPTY.as_slice()),
            "the corner is void"
        );
        // Cell (2, 8) is land, so its texel (16, 64) is the tile's own colour through the fitted
        // gain (200, 60, 40 -> 192, 58, 38), in the file's B, G, R order.
        let at = ((64 * SIDE) + 16) * TEXEL;
        assert_eq!(raster.get(at..at + 3), Some([38, 58, 192].as_slice()));
    }

    #[test]
    fn the_relief_is_the_engines_term_and_shades_the_texel() {
        // A 3x3 field flat at 100 with the centre 100 higher: the centre's term is
        // ((200-100) + (200-100)) / 4 = 50.
        let mut heights = vec![100u16; 9];
        heights[4] = 200;
        let relief = relief_from_heights(3, &heights);
        assert_eq!(relief.len(), 9);
        assert_eq!(relief[4], 50.0);
        assert_eq!(relief[0], 0.0, "the border invents no slope");
        assert_eq!(relief[8], 0.0);
        // The clamp is the engine's +-128.
        let mut steep = vec![0u16; 4];
        steep[0] = 4000;
        assert!(relief_from_heights(2, &steep)
            .iter()
            .all(|r| *r <= RELIEF_CLAMP));

        // A texel whose cells rise to +x gets the relief at RELIEF_SCALE, per channel.
        let side = 16usize;
        let mut heights = vec![0u16; side * side];
        for y in 0..side {
            for x in 0..side {
                heights[y * side + x] = (x * 100) as u16;
            }
        }
        let mut table = vec![None; 256];
        if let Some(slot) = table.get_mut(5) {
            *slot = Some([100, 100, 100]);
        }
        let colours = TileColours {
            table,
            relief: Some(relief_from_heights(side, &heights)),
            water: None,
            source: "the test",
            hud: false,
        };
        let tiles = vec![5u8; side * side];
        let raster = generate(side as u16, &tiles, &colours);
        // Every cell but the last column has (h - h(x-1)) = 100, so relief 25 at the fitted 0.9
        // is 22.5; the base 100 through the gain is 96: 96 + 22.5 = 118.5 -> 119.
        let at = ((8 * SIDE) + 8) * TEXEL;
        assert_eq!(raster.get(at..at + 3), Some([119u8, 119, 119].as_slice()));
    }

    /// The three maps the rule was fitted on (`map/lanfreegame`), when the corpus has them.
    fn fitted_corpus_maps(
        root: &std::path::Path,
    ) -> Vec<(std::path::PathBuf, sf_map::MapDocument)> {
        let dir = root.join("map").join("lanfreegame");
        let mut out = Vec::new();
        for name in ["Coop_01_rpg.map", "Coop_02_dark.map", "Coop_02_light.map"] {
            let path = dir.join(name);
            let Ok(doc) = sf_map::MapDocument::load(&path) else {
                continue;
            };
            if doc.chunks_with(CHUNK_ID).into_iter().next().is_some() {
                out.push((path, doc));
            }
        }
        out
    }

    /// The corpus maps (searched breadth-first under `map/`) that carry a `0x35` chunk, up to
    /// `limit` of them.
    fn corpus_maps_with_overview(
        root: &std::path::Path,
        limit: usize,
    ) -> Vec<(std::path::PathBuf, sf_map::MapDocument)> {
        let mut out = Vec::new();
        let mut dirs = vec![root.join("map")];
        let mut seen = 0usize;
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "map") {
                    continue;
                }
                seen += 1;
                if seen > 400 {
                    return out;
                }
                let Ok(doc) = sf_map::MapDocument::load(&path) else {
                    continue;
                };
                if doc.chunks_with(CHUNK_ID).into_iter().next().is_some() {
                    out.push((path, doc));
                    if out.len() >= limit {
                        return out;
                    }
                }
            }
        }
        out
    }

    /// The install's art (the colour sources read the paks), or `None` without an install.
    fn install_art() -> Option<Art> {
        let install = std::path::PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL")?);
        let cff = install.join("data").join("GameData.cff");
        let db = sf_data::Database::load(&cff).ok()?;
        Art::open(&install, &db).ok()
    }

    fn mean_abs_diff(a: &[u8], b: &[u8]) -> f64 {
        if a.len() != b.len() || a.is_empty() {
            return f64::INFINITY;
        }
        a.iter()
            .zip(b.iter())
            .map(|(x, y)| (f64::from(*x) - f64::from(*y)).abs())
            .sum::<f64>()
            / a.len() as f64
    }

    fn void_share(raster: &[u8]) -> f64 {
        raster
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| **p == EMPTY)
            .count() as f64
            / (raster.len() / 3).max(1) as f64
    }

    /// The mean |Δ| of a stored raster against a generated one, split by what the texels cover:
    /// `(land, water, overall, land texels, water texels)`. A texel is land when none of its cells
    /// is flooded, water when all of them are; a shore texel counts in `overall` only.
    fn split_diff(
        side: u16,
        water: Option<&[bool]>,
        stored: &[u8],
        generated: &[u8],
    ) -> (f64, f64, f64, usize, usize) {
        if stored.len() != generated.len() || stored.is_empty() {
            return (f64::INFINITY, f64::INFINITY, f64::INFINITY, 0, 0);
        }
        let cells = usize::from(side);
        let (mut land, mut land_n) = (0.0, 0usize);
        let (mut wet, mut wet_n) = (0.0, 0usize);
        let (mut all, mut all_n) = (0.0, 0usize);
        for ty in 0..SIDE {
            for tx in 0..SIDE {
                let (x0, x1, y0, y1) = texel_span(side, tx, ty);
                let (mut w, mut d) = (0usize, 0usize);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let flooded = water
                            .and_then(|m| m.get(y * cells + x))
                            .copied()
                            .unwrap_or(false);
                        if flooded {
                            w += 1;
                        } else {
                            d += 1;
                        }
                    }
                }
                let at = (ty * SIDE + tx) * TEXEL;
                let diff: f64 = (0..TEXEL)
                    .map(|i| {
                        (f64::from(stored.get(at + i).copied().unwrap_or(0))
                            - f64::from(generated.get(at + i).copied().unwrap_or(0)))
                        .abs()
                    })
                    .sum::<f64>()
                    / TEXEL as f64;
                all += diff;
                all_n += 1;
                if w == 0 {
                    land += diff;
                    land_n += 1;
                } else if d == 0 {
                    wet += diff;
                    wet_n += 1;
                }
            }
        }
        (
            land / land_n.max(1) as f64,
            wet / wet_n.max(1) as f64,
            all / all_n.max(1) as f64,
            land_n,
            wet_n,
        )
    }

    /// The texel window is centred on the cell the texel stands for (round 55): half a texel to
    /// the left of the edge-aligned block, with no shift on a map smaller than the raster.
    ///
    /// The HUD stand-in is what the HUD would read: the base **as stored** (no [`GROUND_GAIN`],
    /// which only an overview's render carries) and the whole relief term (not the stored
    /// rasters' share): a base of 100 with relief 50 is 150, not 96 + 45.
    #[test]
    fn the_fallback_picture_is_what_the_hud_reads() {
        let mut table = vec![None; 256];
        table[1] = Some([100, 100, 100]);
        let stored = TileColours {
            table,
            relief: Some(vec![50.0; 4]),
            water: None,
            source: "test",
            hud: false,
        };
        let tiles = vec![1u8; 4];
        let stored_texel = texel_colour(2, &tiles, &stored, 0, 0).expect("a texel");
        let hud_texel =
            texel_colour(2, &tiles, &at_hud_strength(stored.clone()), 0, 0).expect("a texel");
        // Raster texels are BGR; a channel shows the base and the lift.
        assert_eq!(
            i32::from(stored_texel[0]),
            (100.0 * GROUND_GAIN).round() as i32 + (50.0 * RELIEF_SCALE).round() as i32,
            "a stored overview carries the gain and a share of the relief"
        );
        assert_eq!(
            i32::from(hud_texel[0]),
            150,
            "the HUD stand-in is the base as it is plus the whole relief term"
        );
    }

    #[test]
    fn a_texel_is_centred_on_its_cell() {
        // A 256-cell map: two cells a texel, so the window moves one cell left.
        assert_eq!(texel_span(256, 0, 0).0, 0, "clamped at the map edge");
        assert_eq!(texel_span(256, 1, 1), (1, 3, 1, 3));
        assert_eq!(texel_span(256, 64, 0), (127, 129, 0, 1));
        assert_eq!(texel_span(256, 127, 127), (253, 255, 253, 255));
        // A 512-cell map: four cells a texel, the window moves two.
        assert_eq!(texel_span(512, 1, 1), (2, 6, 2, 6));
        // A map narrower than the raster keeps the edge-aligned window.
        assert_eq!(texel_span(64, 5, 5), (2, 3, 2, 3));
        let (x0, x1, y0, y1) = texel_span(256, 10, 4);
        assert!(x0 < x1 && y0 < y1);
    }

    /// The three colour rules against three shipped rasters: the numbers MAP-01-11 records. The
    /// shaded rule is measured before and after the water tint, split into land and water.
    #[test]
    fn a_corpus_map_regenerates_and_the_differences_are_measured() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let maps = {
            let fitted = fitted_corpus_maps(std::path::Path::new(&root));
            if fitted.is_empty() {
                corpus_maps_with_overview(std::path::Path::new(&root), 3)
            } else {
                fitted
            }
        };
        if maps.is_empty() {
            eprintln!("skipped: no corpus map with a 0x35 chunk");
            return;
        }
        let art = install_art();
        let mut palette_sum = 0.0;
        let mut block_sum = 0.0;
        let mut texture_sum = 0.0;
        let mut shaded_sum = 0.0;
        let mut blended_sum = 0.0;
        let mut shaded_tex_sum = 0.0;
        let mut land_before_sum = 0.0;
        let mut land_after_sum = 0.0;
        let mut water_before_sum = 0.0;
        let mut water_after_sum = 0.0;
        let mut counted = 0.0;
        // The rule before r68 (relief 0.8, no gain): the fit's baseline, so a regression to it is
        // caught and the gain's improvement is a number in the test, not a claim.
        let mut before_r68_sum = 0.0;
        for (path, doc) in &maps {
            let Some(side) = doc.views.tile_layer.as_ref().map(|l| l.map_size) else {
                continue;
            };
            let tiles = doc
                .views
                .tile_layer
                .as_ref()
                .map(|l| l.tiles.clone())
                .unwrap_or_default();
            let chunk = doc
                .chunks_with(CHUNK_ID)
                .into_iter()
                .next()
                .expect("the chunk the map list found");
            let stored = raster_of(&chunk.payload);
            let palette = generate(side, &tiles, &tile_colours_palette(doc));
            let palette_diff = mean_abs_diff(&stored, &palette);
            let mut line = format!(
                "minimap {}: palette {palette_diff:.2}, void {:.3}",
                path.display(),
                void_share(&palette)
            );
            palette_sum += palette_diff;
            if let Some(art) = art.as_ref() {
                let blocks = generate(side, &tiles, &tile_colours_blocks(doc, art));
                let textures = generate(side, &tiles, &tile_colours_textures(doc, art));
                let mut before_colours = with_relief(tile_colours_blocks(doc, art), doc);
                before_colours.water = None;
                let before_raster = generate(side, &tiles, &before_colours);
                let after_colours = with_relief(tile_colours_blocks(doc, art), doc);
                let water = water_cells(doc);
                let shaded = generate(side, &tiles, &after_colours);
                let blended = generate_blended(
                    side,
                    &tiles,
                    &with_relief(tile_colours_blocks(doc, art), doc),
                );
                let blended_diff = mean_abs_diff(&stored, &blended);
                let shaded_tex = generate(
                    side,
                    &tiles,
                    &with_relief(tile_colours_textures(doc, art), doc),
                );
                let before_r68 = generate_with(
                    TexelRule {
                        relief_scale: 0.8,
                        gain: 1.0,
                    },
                    side,
                    &tiles,
                    &after_colours,
                );
                let block_diff = mean_abs_diff(&stored, &blocks);
                let texture_diff = mean_abs_diff(&stored, &textures);
                let shaded_diff = mean_abs_diff(&stored, &shaded);
                let shaded_tex_diff = mean_abs_diff(&stored, &shaded_tex);
                let (land_b, water_b, all_b, _, _) =
                    split_diff(side, water.as_deref(), &stored, &before_raster);
                let (land_a, water_a, all_a, _, _) =
                    split_diff(side, water.as_deref(), &stored, &shaded);
                block_sum += block_diff;
                texture_sum += texture_diff;
                shaded_sum += shaded_diff;
                blended_sum += blended_diff;
                shaded_tex_sum += shaded_tex_diff;
                land_before_sum += land_b;
                land_after_sum += land_a;
                water_before_sum += water_b;
                water_after_sum += water_a;
                before_r68_sum += mean_abs_diff(&stored, &before_r68);
                line.push_str(&format!(
                    ", D3DCOLOR {block_diff:.2}, texture average {texture_diff:.2}, blended {blended_diff:.2}, shaded {shaded_diff:.2} (texture base {shaded_tex_diff:.2}, void {:.3}); land {land_b:.2} -> {land_a:.2}, water {water_b:.2} -> {water_a:.2}, all {all_b:.2} -> {all_a:.2}",
                    void_share(&textures)
                ));
            }
            line.push_str(&format!(", stored void {:.3}", void_share(&stored)));
            eprintln!("{line}");
            counted += 1.0;
            assert!(palette_diff < 128.0, "the raster is a picture, not noise");
        }
        if art.is_some() && counted > 0.0 {
            let mean = |v: f64| v / counted;
            eprintln!("minimap means over {counted} map{}: palette {:.2}, D3DCOLOR {:.2}, texture average {:.2}, blended {:.2}, shaded {:.2} (texture base {:.2}); land {:.2} -> {:.2}, water {:.2} -> {:.2}", crate::ui::widgets::plural_suffix(counted as usize),
                mean(palette_sum),
                mean(block_sum),
                mean(texture_sum),
                mean(blended_sum),
                mean(shaded_sum),
                mean(shaded_tex_sum),
                mean(land_before_sum),
                mean(land_after_sum),
                mean(water_before_sum),
                mean(water_after_sum)
            );
            // The editor's rule (the ground rows' D3DCOLOR) must beat the palette the lead
            // rejected, and the texture average must not be worse than it by more than a point.
            assert!(
                block_sum <= palette_sum,
                "D3DCOLOR {:.2} beats palette {:.2}",
                mean(block_sum),
                mean(palette_sum)
            );
            assert!(
                texture_sum <= palette_sum + counted,
                "texture average {:.2} stays close to palette {:.2}",
                mean(texture_sum),
                mean(palette_sum)
            );
            // The shaded rule (MAP-01-11) is the fitted one: the shipped rasters carry the
            // relief, and the water tint turns the one huge residual (water drawn as land, ~46)
            // into a bounded one.
            assert!(
                shaded_sum <= block_sum - 4.0 * counted,
                "shaded {:.2} beats flat D3DCOLOR {:.2} by 4",
                mean(shaded_sum),
                mean(block_sum)
            );
            assert!(
                mean(water_before_sum) >= 30.0,
                "without the water tint water sits at {:.2}",
                mean(water_before_sum)
            );
            assert!(
                mean(water_after_sum) <= 4.5,
                "the water tint brings water to {:.2}",
                mean(water_after_sum)
            );
            assert!(
                mean(land_after_sum) <= 3.9,
                "the land is at {:.2} (r68: 3.61)",
                mean(land_after_sum)
            );
            assert!(
                mean(shaded_sum) <= 3.9,
                "the whole picture is at {:.2} (r68's 3.67, r55's 6.03)",
                mean(shaded_sum)
            );
            assert!(
                mean(shaded_sum) + 0.5 <= mean(before_r68_sum),
                "the fitted gain and relief ({:.2}) beat the r67 rule ({:.2}) by half a byte",
                mean(shaded_sum),
                mean(before_r68_sum)
            );
        }
    }

    /// Writes an RGB picture under `target\captures\e-minimap2` (never into the source tree).
    fn write_png(name: &str, width: u32, height: u32, rgb: &[u8]) {
        let dir =
            std::path::Path::new(r"D:\spellforce_reconstruction\Rust\target\captures\e-minimap2");
        let _ = std::fs::create_dir_all(dir);
        let Ok(file) = std::fs::File::create(dir.join(name)) else {
            return;
        };
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), width, height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        if let Ok(mut w) = enc.write_header() {
            let _ = w.write_image_data(rgb);
        }
    }

    /// The game reads the chunk's `[b, g, r]` texels (`apps/openforce/src/ingame/minimap.rs`);
    /// the editor shows the same colours: one swap, not two (MAP-01-11). Real texels of a shipped
    /// map, checked against the game's reading of the same bytes. Writes the side-by-side
    /// picture `greyfell-editor-vs-game.png` (left: the editor, right: the game's reading of
    /// the first shipped overview; below: the chunk-less Greyfell's left-bar picture).
    #[test]
    fn corpus_the_editor_shows_the_colours_the_game_reads() {
        let (Some(corpus), Some(install)) = (
            std::env::var_os("SPELLFORCE_CORPUS"),
            std::env::var_os("SPELLFORCE_INSTALL"),
        ) else {
            eprintln!("skipped: corpus or install absent");
            return;
        };
        let maps = corpus_maps_with_overview(std::path::Path::new(&corpus), 1);
        let Some((path, doc)) = maps.first() else {
            eprintln!("skipped: no map with a 0x35 chunk");
            return;
        };
        let Some(lm) = doc.views.lightmap.as_ref() else {
            return;
        };
        let raster = raster_of(&doc.chunks_with(CHUNK_ID)[0].payload);
        assert_eq!(raster.as_slice(), lm.pixels.as_slice(), "one set of bytes");
        let editor = to_rgb(&raster);
        // The game: bytes `[b, g, r]` become the colour `[r, g, b]`.
        let game: Vec<u8> = lm
            .pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|[b, g, r]| [*r, *g, *b])
            .collect();
        assert_eq!(
            editor,
            game,
            "{}: the editor swaps once, like the game",
            path.display()
        );
        // The void texel `(100, 0, 0)` in the file is the blue `(0, 0, 100)` on screen.
        let void_at = raster
            .as_chunks::<3>()
            .0
            .iter()
            .position(|p| *p == EMPTY)
            .expect("a shipped overview has void texels");
        assert_eq!(
            editor.get(void_at * 3..void_at * 3 + 3),
            Some([0u8, 0, 100].as_slice())
        );
        // A real land texel: its blue byte is the first, and a water-ish blue stays blue.
        let blue = raster
            .as_chunks::<3>()
            .0
            .iter()
            .position(|p| p[0] == 150)
            .map(|i| &editor[i * 3..i * 3 + 3]);
        if let Some(rgb) = blue {
            assert_eq!(
                rgb[2], 150,
                "the water plateau byte 150 is the blue channel"
            );
        }

        // Greyfell carries no overview: the left bar shows the game's own fallback.
        let g = std::path::Path::new(&install).join("map/campaign/000_Greyfell.map");
        let Ok(grey) = sf_map::MapDocument::load(&g) else {
            return;
        };
        let (Some(side), Some(tiles)) = (
            grey.views.tile_layer.as_ref().map(|l| l.map_size),
            grey.views.tile_layer.as_ref().map(|l| l.tiles.clone()),
        ) else {
            return;
        };
        let art = install_art();
        let picture = generate(side, &tiles, &fallback_colours(&grey, art.as_ref()));
        let shown = to_rgb(&picture);
        let blue_void = shown
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| **p == [0, 0, 100])
            .count();
        let share = blue_void as f64 / (SIDE * SIDE) as f64;
        eprintln!(
            "Greyfell fallback: void share {share:.3}, art {}",
            art.is_some()
        );
        assert!(share > 0.2, "the void shows as the HUD's blue");
        let mut both = Vec::new();
        for y in 0..SIDE {
            both.extend_from_slice(&editor[y * SIDE * 3..(y + 1) * SIDE * 3]);
            both.extend_from_slice(&game[y * SIDE * 3..(y + 1) * SIDE * 3]);
            both.extend_from_slice(&shown[y * SIDE * 3..(y + 1) * SIDE * 3]);
        }
        write_png(
            "greyfell-editor-vs-game.png",
            (SIDE * 3) as u32,
            SIDE as u32,
            &both,
        );
    }
}
