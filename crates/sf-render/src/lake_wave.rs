// SPDX-License-Identifier: GPL-3.0-or-later
//! The lakes' own surface effect (RENDER-01-67, render158): the `LakeWave` ripple a water lake
//! plays at its vertices, the swamp's `SwampBlubb` and the lava's `LavaFire`.
//!
//! src: `script/ConLakesInit.lua` 21, 30, 37 (`SetEffect(EffectGetId(name), window, chance)`
//! per lake kind; the ice lake sets none) [Lua]; the setter 0x0088E6D0 (lake +0x48 effect,
//! +0x4C window seconds, +0x50 chance in percent), the vertex walk 0x0088DC60 and the record
//! seed 0x0088DAA0, the vertex factory 0x0088DE60 fed by the flood walk 0x0088E8C0, the window
//! walk 0x0088E250 [decomp].
//!
//! - **The points are the lake mesh's vertices.** The flood walk builds the surface over every
//!   flooded cell and its four orthogonal neighbours, four corners per cell, a shared corner
//!   once; a corner `(i, j)` stands at `(i, j) * 1.4` at the lake's surface level.
//! - **A vertex takes a record** when one LCG step of the lake's 15-bit generator
//!   ([`crate::water::lake_lcg_step`]) draws `floor(state / 32767 * 100)` below the lake's
//!   chance and the surface stands more than 0.5 over the ground of the cell holding the vertex
//!   (`ground * 0.01 < surface - 0.5`, no interpolation).
//! - **Its window** starts `state / 32767 * window` seconds after now (a further LCG step) and
//!   lasts `window` seconds. The window walk draws the effect at the vertex, unturned, every
//!   frame while `start < now <= end` and the vertex's cell is visible (0x0089913F: the fog's
//!   lit level 0x40 or more); a record whose window has passed is seeded again from now.
//!
//! Ours: the vertex walk is read as running once when the lake's effect is set (its cadence
//! relative to the window walk is not read); the generator's first state is the lake's own
//! smallest cell, as [`crate::water::LakeAnim`] takes it (the engine's initial `+0x44` is not
//! traced); the vertices are visited in cell order, not the flood walk's queue order. The
//! effect's own clock inside the window (0x008AA610) is the window's start.

use std::collections::BTreeSet;

use sf_view::Cell;

use crate::water::{lake_lcg_step, Lake, LakeKind};

/// What a lake kind's `SetEffect` line gives: the saved effect's name, the window in seconds
/// and the chance in percent (`script/ConLakesInit.lua`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LakeEffect {
    pub name: &'static str,
    pub window: f32,
    pub chance: u32,
}

/// The effect a lake of `kind` sets (`script/ConLakesInit.lua` 21, 30, 37); the ice lake none.
pub fn lake_effect(kind: LakeKind) -> Option<LakeEffect> {
    match kind {
        LakeKind::Water => Some(LakeEffect {
            name: "LakeWave",
            window: 10.0,
            chance: 20,
        }),
        LakeKind::Swamp => Some(LakeEffect {
            name: "SwampBlubb",
            window: 10.0,
            chance: 25,
        }),
        LakeKind::Lava => Some(LakeEffect {
            name: "LavaFire",
            window: 20.0,
            chance: 25,
        }),
        LakeKind::Ice => None,
    }
}

/// How far the surface must stand over the ground for a vertex to take a record, world units.
pub const MIN_DEPTH: f32 = 0.5;
/// The engine's raw height unit (a height word of 100 is one world unit).
const HEIGHT_UNIT: f32 = 0.01;
/// The width of a cell, world units.
const CELL: f32 = 1.4;

/// One vertex record: where the effect stands and its current window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaveRecord {
    /// Game space (x east, y south, z up), world units: the vertex at the lake's surface.
    pub at: [f32; 3],
    /// The cell holding the vertex (the fog gate's cell).
    pub cell: Cell,
    /// Which lake (an index into [`LakeWaves::lakes`]).
    pub lake: usize,
    pub start: f32,
    pub end: f32,
    /// Counts the windows this record has had: a new window is a new effect instance.
    pub serial: u32,
}

/// One lake's generator and effect.
#[derive(Clone, Debug, PartialEq)]
pub struct WaveLake {
    pub effect: LakeEffect,
    state: u32,
}

impl WaveLake {
    fn draw(&mut self) -> f32 {
        self.state = lake_lcg_step(self.state);
        self.state as f32 / 32767.0
    }
}

/// Every lake's vertex records of a map, seeded once and re-seeded as their windows pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LakeWaves {
    pub lakes: Vec<WaveLake>,
    pub records: Vec<WaveRecord>,
    /// The latest time [`LakeWaves::advance`] saw: a clock that goes back (a load) seeds every
    /// window again.
    last: f32,
}

/// The surface vertices of a lake: the corners of its cells and their four orthogonal
/// neighbours (0x0088E8C0 -> 0x0088DE60), each once, in cell order.
pub fn lake_vertices(lake: &Lake) -> BTreeSet<(u16, u16)> {
    let mut built: BTreeSet<(u16, u16)> = BTreeSet::new();
    for c in &lake.cells {
        let around = [
            (i32::from(c.x), i32::from(c.y)),
            (i32::from(c.x) - 1, i32::from(c.y)),
            (i32::from(c.x) + 1, i32::from(c.y)),
            (i32::from(c.x), i32::from(c.y) - 1),
            (i32::from(c.x), i32::from(c.y) + 1),
        ];
        for (x, y) in around {
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (vx, vy) = (x + dx, y + dy);
                if let (Ok(vx), Ok(vy)) = (u16::try_from(vx), u16::try_from(vy)) {
                    built.insert((vx, vy));
                }
            }
        }
    }
    built
}

impl LakeWaves {
    /// Seed every lake's records at `now` seconds. `ground(x, y)` is a cell's raw height (the
    /// map's height word), `None` off the map.
    pub fn new(lakes: &[Lake], ground: impl Fn(u16, u16) -> Option<u16>, now: f32) -> LakeWaves {
        let mut out = LakeWaves {
            last: now,
            ..LakeWaves::default()
        };
        for lake in lakes {
            let Some(effect) = lake_effect(lake.kind) else {
                continue;
            };
            let (x, y) = lake.cells.iter().next().map_or((0, 0), |c| (c.x, c.y));
            let seed = ((u32::from(x) << 16) | u32::from(y))
                .wrapping_mul(0x9E37_79B1)
                .wrapping_add(lake.level)
                & 0x7fff;
            let mut wl = WaveLake {
                effect,
                state: seed,
            };
            let index = out.lakes.len();
            let surface = lake.level as f32 * HEIGHT_UNIT;
            for (vx, vy) in lake_vertices(lake) {
                // 0x0088DC60: one step, the 0..99 draw against the chance.
                let pick = (wl.draw() * 100.0).floor() as u32;
                if pick >= effect.chance {
                    continue;
                }
                // 0x0088DAA0: only where the surface stands over the ground of its cell.
                let Some(h) = ground(vx, vy) else {
                    continue;
                };
                if f32::from(h) * HEIGHT_UNIT >= surface - MIN_DEPTH {
                    continue;
                }
                let start = now + wl.draw() * effect.window;
                out.records.push(WaveRecord {
                    at: [f32::from(vx) * CELL, f32::from(vy) * CELL, surface],
                    cell: Cell::new(vx, vy),
                    lake: index,
                    start,
                    end: start + effect.window,
                    serial: 0,
                });
            }
            out.lakes.push(wl);
        }
        out
    }

    /// Step to `now` seconds: a record whose window has passed takes a new one from now
    /// (0x0088E250). A clock that went back seeds every window again from now.
    pub fn advance(&mut self, now: f32) {
        let back = now < self.last;
        self.last = now;
        for r in &mut self.records {
            if back || now > r.end {
                let Some(lake) = self.lakes.get_mut(r.lake) else {
                    continue;
                };
                let window = lake.effect.window;
                r.start = now + lake.draw() * window;
                r.end = r.start + window;
                r.serial = r.serial.wrapping_add(1);
            }
        }
    }

    /// The records drawn at `now` (inside their window), with their lake's effect name.
    pub fn drawn(&self, now: f32) -> impl Iterator<Item = (usize, &WaveRecord, &'static str)> + '_ {
        self.records.iter().enumerate().filter_map(move |(i, r)| {
            let lake = self.lakes.get(r.lake)?;
            (r.start < now && now <= r.end).then_some((i, r, lake.effect.name))
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn lake(kind: LakeKind, cells: &[(u16, u16)], level: u32) -> Lake {
        Lake {
            level,
            cells: cells.iter().map(|&(x, y)| Cell::new(x, y)).collect(),
            kind,
        }
    }

    #[test]
    fn each_lake_kind_sets_the_effect_its_script_line_names() {
        assert_eq!(lake_effect(LakeKind::Water).unwrap().name, "LakeWave");
        assert_eq!(lake_effect(LakeKind::Water).unwrap().window, 10.0);
        assert_eq!(lake_effect(LakeKind::Water).unwrap().chance, 20);
        assert_eq!(lake_effect(LakeKind::Swamp).unwrap().chance, 25);
        assert_eq!(lake_effect(LakeKind::Lava).unwrap().window, 20.0);
        assert!(lake_effect(LakeKind::Ice).is_none());
    }

    /// 0x0088E8C0: one flooded cell builds its own and its four neighbours' corners: a plus of
    /// five cells has 12 distinct corners.
    #[test]
    fn a_lake_vertex_is_a_corner_of_a_cell_or_its_four_neighbours_once() {
        let one = lake(LakeKind::Water, &[(10, 10)], 500);
        let v = lake_vertices(&one);
        assert_eq!(v.len(), 12);
        assert!(v.contains(&(9, 10)) && v.contains(&(12, 11)) && v.contains(&(10, 12)));
        assert!(
            !v.contains(&(9, 9)),
            "no diagonal neighbour's corner beyond the plus"
        );
    }

    /// The chance and the depth test: about a fifth of the deep vertices take a record, none
    /// where the ground stands within 0.5 of the surface; each window is `window` long and
    /// starts within one window of now.
    #[test]
    fn a_fifth_of_the_deep_vertices_take_a_window_and_shallow_ones_none() {
        let cells: Vec<(u16, u16)> = (10..40)
            .flat_map(|x| (10..40).map(move |y| (x, y)))
            .collect();
        let water = lake(LakeKind::Water, &cells, 500);
        let deep = LakeWaves::new(std::slice::from_ref(&water), |_, _| Some(100), 3.0);
        let share = deep.records.len() as f32 / lake_vertices(&water).len() as f32;
        assert!((0.12..0.28).contains(&share), "share {share}");
        for r in &deep.records {
            assert!(r.start >= 3.0 && r.start <= 13.0, "{r:?}");
            assert!((r.end - r.start - 10.0).abs() < 1e-4);
            assert!((r.at[2] - 5.0).abs() < 1e-4, "at the surface");
        }
        // Ground at 4.6: the surface (5.0) is less than 0.5 over it.
        let shallow = LakeWaves::new(&[water], |_, _| Some(460), 3.0);
        assert!(shallow.records.is_empty());
    }

    /// 0x0088E250: inside its window a record is drawn, after it it takes a new window from
    /// now (a new instance), and the same seed gives the same records.
    #[test]
    fn a_passed_window_is_seeded_again_from_now() {
        let water = lake(LakeKind::Water, &[(5, 5), (6, 5), (5, 6), (6, 6)], 800);
        let mut a = LakeWaves::new(std::slice::from_ref(&water), |_, _| Some(0), 0.0);
        let b = LakeWaves::new(std::slice::from_ref(&water), |_, _| Some(0), 0.0);
        assert_eq!(a, b, "deterministic");
        assert!(!a.records.is_empty());
        let r = a.records[0];
        let inside = (r.start + r.end) / 2.0;
        assert!(a
            .drawn(inside)
            .any(|(_, d, name)| d.cell == r.cell && name == "LakeWave"));
        assert!(
            !a.drawn(r.start).any(|(_, d, _)| d.cell == r.cell),
            "not at its start"
        );
        a.advance(r.end + 0.5);
        let again = a.records[0];
        assert_eq!(again.serial, 1);
        assert!(again.start >= r.end + 0.5 && again.start <= r.end + 10.5);
        // A clock that goes back seeds again.
        a.advance(1.0);
        assert_eq!(a.records[0].serial, 2);
        assert!(a.records[0].start >= 1.0);
    }
}
