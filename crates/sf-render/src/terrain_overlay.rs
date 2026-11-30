// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine's ground overlay mesh (MAP-01-T2, round 48 vis-border-r48): how the near ground
//! draws the borders between grounds.
//!
//! The terrain's patch builder (0x008A6490) walks a quadtree over the map's grid vertices; a
//! patch of size `s` centred on a grid vertex picks one of eight vertex layouts from which of
//! its four quadrants are subdivided (0x008A60A0). Only the finest patch, a 2x2-cell block
//! centred on an odd grid vertex and drawn as the full nine-vertex fan (layout 0 with all four
//! edge midpoints present), carries the **overlay**: the block's nine vertex tiles name the
//! texture slots present (each tile record's bytes 0..2, 0x008A4AA0), and every slot draws the
//! same fan once, lowest slot first:
//!
//! * the first slot is opaque (vertex writer 0x008A6180: colour word `0xFF00FFFF`, alpha 255,
//!   strip state 0);
//! * every later slot (writer 0x008A6240) carries per vertex the **blend value** of the slot at
//!   the vertex's tile (alpha) and a **strip state** (red) stepped by a state machine
//!   (0x00BDBC94) along the fan, restarting at state 14 for each slot.
//!
//! A base slot (`< 32`, two textures, pass 0x009415D0) blends by the interpolated vertex alpha;
//! an edge slot (`>= 32`, the `...D` block alone, pass 0x009414D0) by the alpha of its own
//! `...D` texture at the strip uv - the state's entry of the vertex-shader table c16..c29,
//! interpolated across the triangle - and its colour is `lerp(picture, block colour, 1 - mix)`.
//! Both passes blend `SRCALPHA / INVSRCALPHA` with an alpha test `> 0` (render block 0x00D00474).
//!
//! Ours keeps the fan analytic: [`TerrainOverlay`] holds every block's layers with their nine
//! vertices' (alpha, state), and the terrain shader finds the pixel's block and fan triangle,
//! interpolates the vertex values barycentrically and composites the layers in order - the same
//! values the rasteriser would interpolate over the engine's mesh.

// Every index here is typed to its array: a `u8` tile into `[u8; 256]` rows, `k < 3` and
// `3 + k` into a 14-byte record, vertex numbers `< 9` into nine-entry arrays (`docs/PLAN.md` B.4).
#![allow(clippy::indexing_slicing)]

/// The fan's ring around the block centre, in the order the engine emits it (0x008A52A0):
/// `(dx, dy)` in grid vertices from the centre, starting at the `-x, -y` corner and turning
/// through `+x` first. The centre is vertex 0, the ring vertices 1..=8.
pub const RING: [(i32, i32); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
];

/// The fan's eight triangles as vertex indices (centre 0, ring 1..=8): `(0, i + 1, i)` for
/// `i` in `1..=7`, closed by `(0, 1, 8)` (0x008A52A0's index writer).
pub fn fan_triangles() -> [[u8; 3]; 8] {
    let mut out = [[0u8; 3]; 8];
    for (i, t) in (1u8..=7).zip(out.iter_mut()) {
        *t = [0, i + 1, i];
    }
    out[7] = [0, 1, 8];
    out
}

/// The patch builder's eight vertex layouts (0x008A60A0): the quadrant bits of a patch (bit
/// `k` set when quadrant `k` is subdivided into its own patches; quadrant 0 `-x -y`, 1 `+x -y`,
/// 2 `+x +y`, 3 `-x +y`) select the layout that fills the quadrants left whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchLayout {
    /// No quadrant subdivided: the centre and a ring of the four corners plus the edge
    /// midpoints whose neighbour patch is as fine (0x008A50A0) - the overlay's octagon.
    Fan,
    /// Quadrant 0 (cases 1, 9, 13; 0x008A5820).
    A,
    /// Cases 2, 3, 11 (0x008A59C0).
    B,
    /// Cases 4, 6, 7 (0x008A5B60).
    C,
    /// Case 5 (0x008A5D00): two opposite quadrants.
    D,
    /// Cases 8, 12, 14 (0x008A5F00).
    E,
    /// Case 10 (0x008A5620): the other two opposite quadrants.
    F,
}

/// The layout for a patch's quadrant bits; `None` when all four are subdivided (case 15: the
/// patch draws nothing itself).
pub fn layout_of(quadrants: u8) -> Option<PatchLayout> {
    Some(match quadrants {
        0 => PatchLayout::Fan,
        1 | 9 | 13 => PatchLayout::A,
        2 | 3 | 11 => PatchLayout::B,
        4 | 6 | 7 => PatchLayout::C,
        5 => PatchLayout::D,
        8 | 12 | 14 => PatchLayout::E,
        10 => PatchLayout::F,
        _ => return None,
    })
}

/// The [`PatchLayout::Fan`] vertices of a patch of `size` cells (a power of two) centred on
/// `(x, y)`: the centre, then the ring - corners at `size / 2`, and each edge midpoint only
/// when `fine(neighbour centre)` says the neighbour patch across that edge is as fine (else it
/// would leave a T-junction; 0x008A49D0 also counts a point off the map as fine).
pub fn fan_vertices(x: i32, y: i32, size: i32, fine: impl Fn(i32, i32) -> bool) -> Vec<(i32, i32)> {
    let h = size / 2;
    let mut out = vec![(x, y), (x - h, y - h)];
    if fine(x, y - size) {
        out.push((x, y - h));
    }
    out.push((x + h, y - h));
    if fine(x + size, y) {
        out.push((x + h, y));
    }
    out.push((x + h, y + h));
    if fine(x, y + size) {
        out.push((x, y + h));
    }
    out.push((x - h, y + h));
    if fine(x - size, y) {
        out.push((x - h, y));
    }
    out
}

/// The strip-state machine (0x00BDBC94): `next = STRIP_STATES[state][input]`, input 0 when the
/// vertex's tile holds the slot, 1 when it does not, 2 for the slot's parent tile. `0xFF` marks
/// a transition the shipped tile sets never take.
pub const STRIP_STATES: [[u8; 3]; 16] = [
    [1, 4, 11],
    [3, 2, 10],
    [1, 4, 0xFF],
    [1, 4, 11],
    [3, 2, 0xFF],
    [9, 6, 13],
    [7, 8, 12],
    [9, 6, 0xFF],
    [9, 6, 13],
    [7, 8, 0xFF],
    [1, 0xFF, 11],
    [3, 0xFF, 10],
    [0xFF, 6, 13],
    [0xFF, 8, 12],
    [0, 5, 11],
    [0, 0, 0],
];

/// The state each slot's fan starts from (0x008A6490 stores 14 before every slot).
pub const STRIP_START_STATE: u8 = 14;

/// The strip uv of each state: the edge pass's vertex shader (0xBED180) indexes the constants
/// c16..c29 by the colour word's red byte (0x00942AB0 fills them). States 14..17 are `(1, 1)`.
pub const STRIP_UV: [[f32; 2]; 16] = [
    [0.25, 0.5],
    [0.25, 0.0],
    [0.375, 0.0],
    [0.25, 1.0],
    [0.375, 1.0],
    [0.75, 0.5],
    [0.75, 0.0],
    [0.875, 0.0],
    [0.75, 1.0],
    [0.875, 1.0],
    [0.0625, 0.0],
    [0.0625, 1.0],
    [0.5625, 0.0],
    [0.5625, 1.0],
    [1.0, 1.0],
    [1.0, 1.0],
];

/// The two pair tables of 0x008A73A0, from the 255 tile records (14 bytes each: bytes 0..2 the
/// tile's slots, 3..5 their blend values, 6 and 7 its parent pair).
#[derive(Clone, Debug)]
pub struct PairTables {
    /// `blend[slot][tile]`: the alpha the slot's overlay draws at a vertex of that tile (0
    /// unless the tile's record lists the slot).
    blend: Vec<[u8; 256]>,
    /// `input[slot][tile]`: the state machine's input (1 by default, 0 for a listed pair, 2 for
    /// the slot of a tile that is its own parent at the parent's named partner tile).
    input: Vec<[u8; 256]>,
}

/// Texture slots (chunk 0x4's 63 bytes).
pub const SLOTS: usize = 63;

impl PairTables {
    /// The tables for `record(tile)` (tile ids `0..255`).
    pub fn new(record: impl Fn(u8) -> [u8; 14]) -> Self {
        let mut blend = vec![[0u8; 256]; SLOTS];
        let mut input = vec![[1u8; 256]; SLOTS];
        for tile in 0..255u8 {
            let r = record(tile);
            for k in 0..3 {
                let slot = usize::from(r[k]);
                if let (Some(b), Some(i)) = (blend.get_mut(slot), input.get_mut(slot)) {
                    b[usize::from(tile)] = r[3 + k];
                    i[usize::from(tile)] = 0;
                }
            }
            // A tile that is its own parent (byte 6) with a different partner (byte 7): its
            // first slot reads input 2 at the partner's vertices.
            if r[6] == tile && r[7] != tile {
                if let Some(i) = input.get_mut(usize::from(r[0])) {
                    i[usize::from(r[7])] = 2;
                }
            }
        }
        Self { blend, input }
    }

    fn blend(&self, slot: u8, tile: u8) -> u8 {
        self.blend
            .get(usize::from(slot))
            .map_or(0, |row| row[usize::from(tile)])
    }

    fn input(&self, slot: u8, tile: u8) -> u8 {
        self.input
            .get(usize::from(slot))
            .map_or(1, |row| row[usize::from(tile)])
    }

    /// The slots a tile's record names (bytes 0..2, non-zero).
    fn slots(&self, record: &[u8; 14]) -> impl Iterator<Item = u8> + '_ {
        let r = *record;
        (0..3).filter_map(move |k| {
            let s = r[k];
            (s != 0 && usize::from(s) < SLOTS).then_some(s)
        })
    }
}

/// One slot's fan over a block: the slot and its nine vertices' `(alpha, strip state)`, centre
/// first, then [`RING`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayLayer {
    pub slot: u8,
    pub vertices: [(u8, u8); 9],
}

/// The overlay layers of the block centred on `(x, y)` (odd grid vertex), lowest slot first.
/// `tile(x, y)` is the tile id at a grid vertex (the caller clamps off-map points).
pub fn block_layers(
    x: i32,
    y: i32,
    tile: impl Fn(i32, i32) -> u8,
    record: impl Fn(u8) -> [u8; 14],
    pairs: &PairTables,
) -> Vec<OverlayLayer> {
    let mut tiles = [0u8; 9];
    tiles[0] = tile(x, y);
    for (t, (dx, dy)) in tiles.iter_mut().skip(1).zip(RING) {
        *t = tile(x + dx, y + dy);
    }
    let mut present = 0u64;
    for t in tiles {
        for s in pairs.slots(&record(t)) {
            present |= 1 << s;
        }
    }
    let mut out = Vec::new();
    for slot in 0..SLOTS as u8 {
        if present & (1 << slot) == 0 {
            continue;
        }
        let vertices = if out.is_empty() {
            [(255, 0); 9]
        } else {
            let mut state = STRIP_START_STATE;
            let mut v = [(0u8, 0u8); 9];
            for (out_v, t) in v.iter_mut().zip(tiles) {
                let input = pairs.input(slot, t);
                state = STRIP_STATES
                    .get(usize::from(state))
                    .and_then(|row| row.get(usize::from(input)))
                    .copied()
                    .unwrap_or(0xFF);
                *out_v = (pairs.blend(slot, t), state);
            }
            v
        };
        out.push(OverlayLayer { slot, vertices });
    }
    out
}

/// The overlay of a whole map, packed for the terrain shader.
///
/// `index` holds one `u32` per block (`blocks * blocks`, block `(bx, by)` centred on grid vertex
/// `(2 bx + 1, 2 by + 1)`): the first layer record in the low 24 bits and the layer count in
/// the high 8. Each layer record is two `rgba32uint` texels (8 words) of `records`:
/// word 0 = the ground layer index (low 16 bits) and the edge flag (bit 16), words 1..=3 the nine
/// vertex alphas (bytes, centre first), words 4..=5 the nine strip states (nibbles), word 6
/// the block colour `0x00RRGGBB` (edge slots), word 7 spare.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerrainOverlay {
    /// Blocks per side (`side / 2`, rounded up).
    pub blocks: usize,
    pub index: Vec<u32>,
    pub records: Vec<[u32; 8]>,
}

/// What a slot draws as: its ground layer, whether it is an edge (`...D`) slot, and the block
/// colour of an edge slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotLayer {
    pub layer: u16,
    pub edge: bool,
    pub colour: [u8; 3],
}

/// The most layers one block keeps (a block's nine tiles name few slots; the shader loops
/// over these).
pub const MAX_BLOCK_LAYERS: usize = 8;

impl TerrainOverlay {
    /// The overlay of a `side x side` grid of vertex tiles; `slot_layer(slot)` names the ground
    /// layer a slot draws (`None` drops the slot: the map has no picture for it).
    pub fn build(
        side: usize,
        tiles: &[u8],
        record: impl Fn(u8) -> [u8; 14],
        slot_layer: impl Fn(u8) -> Option<SlotLayer>,
    ) -> Self {
        let pairs = PairTables::new(&record);
        let blocks = side.div_ceil(2);
        let last = side.saturating_sub(1) as i32;
        let tile = |x: i32, y: i32| -> u8 {
            let (x, y) = (x.clamp(0, last) as usize, y.clamp(0, last) as usize);
            tiles.get(y * side + x).copied().unwrap_or(0)
        };
        let mut index = Vec::with_capacity(blocks * blocks);
        let mut records = Vec::new();
        for by in 0..blocks {
            for bx in 0..blocks {
                let (x, y) = (2 * bx as i32 + 1, 2 * by as i32 + 1);
                let first = records.len() as u32;
                let mut count = 0u32;
                for layer in block_layers(x, y, tile, &record, &pairs) {
                    let Some(slot) = slot_layer(layer.slot) else {
                        continue;
                    };
                    if count as usize >= MAX_BLOCK_LAYERS {
                        break;
                    }
                    // The first drawn layer is opaque (0x008A6180), whichever slot it is.
                    let vertices = if count == 0 {
                        [(255, 0); 9]
                    } else {
                        layer.vertices
                    };
                    records.push(pack(slot, &vertices));
                    count += 1;
                }
                index.push((count << 24) | (first & 0x00FF_FFFF));
            }
        }
        Self {
            blocks,
            index,
            records,
        }
    }
}

fn pack(slot: SlotLayer, vertices: &[(u8, u8); 9]) -> [u32; 8] {
    let mut w = [0u32; 8];
    w[0] = u32::from(slot.layer) | (u32::from(slot.edge) << 16);
    for (i, (a, s)) in vertices.iter().enumerate() {
        w[1 + i / 4] |= u32::from(*a) << (8 * (i % 4));
        // An unreachable state (0xFF) reads as state 15, the table's `(1, 1)` tail.
        w[4 + i / 8] |= u32::from((*s).min(15)) << (4 * (i % 8));
    }
    let [r, g, b] = slot.colour;
    w[6] = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The eight layouts of 0x008A60A0's switch, by quadrant bits.
    #[test]
    fn the_patch_builder_picks_the_engines_eight_layouts() {
        use PatchLayout::*;
        let want = [
            Some(Fan),
            Some(A),
            Some(B),
            Some(B),
            Some(C),
            Some(D),
            Some(C),
            Some(C),
            Some(E),
            Some(A),
            Some(F),
            Some(B),
            Some(E),
            Some(A),
            Some(E),
            None,
        ];
        for (bits, w) in want.iter().enumerate() {
            assert_eq!(layout_of(bits as u8), *w, "quadrant bits {bits}");
        }
        assert_eq!(layout_of(16), None);
    }

    /// The overlay fan: nine vertices in the engine's order and eight triangles closing the
    /// ring; a coarser neighbour drops its edge midpoint (no overlay is drawn then: the engine
    /// overlays only the nine-vertex fan).
    #[test]
    fn the_overlay_fan_is_the_engines_octagon() {
        let full = fan_vertices(5, 7, 2, |_, _| true);
        let mut want = vec![(5, 7)];
        want.extend(RING.iter().map(|(dx, dy)| (5 + dx, 7 + dy)));
        assert_eq!(full, want);
        assert_eq!(
            fan_triangles(),
            [
                [0, 2, 1],
                [0, 3, 2],
                [0, 4, 3],
                [0, 5, 4],
                [0, 6, 5],
                [0, 7, 6],
                [0, 8, 7],
                [0, 1, 8]
            ]
        );
        // The triangles tile the 2x2 block: their areas sum to 4 cells.
        let pts: Vec<(i32, i32)> = std::iter::once((0, 0)).chain(RING).collect();
        let area: i32 = fan_triangles()
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| pts[usize::from(i)]);
                ((b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1)).abs()
            })
            .sum();
        assert_eq!(area, 8, "twice the 2x2 block's area");
        let coarse = fan_vertices(5, 7, 4, |x, _| x != 9);
        assert_eq!(coarse.len(), 8, "the +x midpoint drops");
        assert!(!coarse.contains(&(7, 7)));
    }

    /// A meadow tile (slot 1) beside a path tile (slot 2) and an edge tile of the meadow (slot
    /// 33, parent pair: itself and the meadow tile): lowest slot first and opaque, then each
    /// slot's alphas and states stepped through the engine's table from state 14.
    #[test]
    fn a_block_layers_its_slots_with_the_engines_strip_states() {
        let record = |t: u8| -> [u8; 14] {
            let mut r = [0u8; 14];
            match t {
                1 => r[..4].copy_from_slice(&[1, 0, 0, 255]),
                2 => r[..4].copy_from_slice(&[2, 0, 0, 255]),
                224 => {
                    r[..4].copy_from_slice(&[33, 0, 0, 255]);
                    r[6] = 224;
                    r[7] = 1;
                }
                _ => {}
            }
            r
        };
        let pairs = PairTables::new(record);
        // Centre an edge tile; ring: meadow on the -y row, path on the +y row, edge tiles at
        // the +x/-x midpoints.
        let tile = |x: i32, y: i32| -> u8 {
            match (x - 1, y - 1) {
                (0, 0) | (1, 0) | (-1, 0) => 224,
                (_, -1) => 1,
                _ => 2,
            }
        };
        let layers = block_layers(1, 1, tile, record, &pairs);
        let slots: Vec<u8> = layers.iter().map(|l| l.slot).collect();
        assert_eq!(slots, [1, 2, 33]);
        assert_eq!(
            layers[0].vertices,
            [(255, 0); 9],
            "the first slot is opaque"
        );
        // Slot 2 (path): alpha 255 on the +y row (ring 5, 6, 7), 0 elsewhere; inputs
        // [1, 1,1,1, 1, 0,0,0, 1] from 14: 5, 6, 8, 6, 8, 9, 7, 9, 8.
        let alphas: Vec<u8> = layers[1].vertices.iter().map(|v| v.0).collect();
        assert_eq!(alphas, [0, 0, 0, 0, 0, 255, 255, 255, 0]);
        let states: Vec<u8> = layers[1].vertices.iter().map(|v| v.1).collect();
        assert_eq!(states, [5, 6, 8, 6, 8, 9, 7, 9, 8]);
        // Slot 33 (the meadow's edge): in at the centre and the two midpoints, the meadow
        // tiles are its parent partner (input 2), the path out (1):
        // [0, 2,2,2, 0, 1,1,1, 0] from 14: 0, 11, 10, 11, 3, 4, 2, 4, 3.
        let alphas: Vec<u8> = layers[2].vertices.iter().map(|v| v.0).collect();
        assert_eq!(alphas, [255, 0, 0, 0, 255, 0, 0, 0, 255]);
        let states: Vec<u8> = layers[2].vertices.iter().map(|v| v.1).collect();
        assert_eq!(states, [0, 11, 10, 11, 3, 4, 2, 4, 3]);
    }

    #[test]
    fn the_packing_round_trips_the_vertices() {
        let v = [
            (1, 0),
            (2, 1),
            (3, 2),
            (4, 3),
            (5, 4),
            (6, 5),
            (7, 6),
            (8, 13),
            (9, 0xFF),
        ];
        let w = pack(
            SlotLayer {
                layer: 7,
                edge: true,
                colour: [0x12, 0x34, 0x56],
            },
            &v,
        );
        assert_eq!(w[0], 7 | 1 << 16);
        for (i, (a, s)) in v.iter().enumerate() {
            assert_eq!((w[1 + i / 4] >> (8 * (i % 4))) & 0xFF, u32::from(*a));
            assert_eq!(
                (w[4 + i / 8] >> (4 * (i % 8))) & 0xF,
                u32::from((*s).min(15))
            );
        }
        assert_eq!(w[6], 0x123456);
    }
}
