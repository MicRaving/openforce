// SPDX-License-Identifier: GPL-3.0-or-later
//! The computer player's influence maps (`SF2-AI-INFLUENCE`): the passes that read the world and
//! rebuild the clan's friendly and hostile maps and the goods map.
//!
//! The maps themselves and their geometry are the world's clan state
//! ([`sf2_game::clan::Influence`], `SF2-AI-CLAN`), because a save must not lose them. What lives
//! here is the decision side: sizing the maps to the map, recounting who stands where, the two
//! spreads, the goods rebuild behind its 30 s gate and the ten-tick cycle. Everything reads the
//! world through [`ClanView`] and writes only into the clan state.

use sf2_game::clan::{friendly, hostile, read, GOODS_KINDS};

use crate::view::{ClanView, SeenEntity};

pub use sf2_game::clan::{
    blur, spread, Influence, InfluenceGrid, BLUR_FACTOR, CELL_SCALE, GOODS_GATE,
    INFLUENCE_WORK_PHASES, ITERATIONS, LAST_INFLUENCE_PHASE, SOURCE_WEIGHT, SPREAD_FACTOR,
};

/// One walk node per this many world units, inverted (`src: 0x00842180 [decomp]`).
const NODES_PER_UNIT: f32 = 1.428_571_5;

/// Samples per axis inside a cell for the blocked layer, and the count above which the cell is
/// blocked (`src: 0x00A4BFD0 [decomp]`: 4 x 4 samples, more than seven blocked).
const SAMPLES: u32 = 4;
const BLOCKED_ABOVE: u32 = 7;

/// The target walk takes a spot only while the spread of enemy army at it is below
/// this and no enemy army stands in its cell (`src: 0x00A5BFE0 [decomp]`).
pub const TARGET_MAX_THREAT: u16 = 300;

/// The weight one unit of spread army adds to a target's squared distance
/// (`src: 0x00A5BFE0 [decomp]`: factor `1 + threat x 0.001`).
pub const TARGET_THREAT_WEIGHT: f32 = 0.001;

/// A cell is quiet while both enemy spreads are at most this
/// (`src: 0x00A70F80 [decomp]`, `src: 0x00A72040 [decomp]`).
pub const QUIET_MAX: u16 = 200;

/// The area query's weights: a cell with a worker fight mark, and one unit of spread enemy army
/// (`src: 0x00A3A3A0 [decomp]`).
const AREA_FIGHT_WEIGHT: f64 = 10.0;
const AREA_THREAT_WEIGHT: f32 = 0.1;

/// The blocked layer: a cell is blocked when more than seven of its sixteen samples lie on a
/// blocked node (`src: 0x00A4BFD0 [decomp]`).
fn blocked_cells(grid: &InfluenceGrid, view: &dyn ClanView) -> Vec<u16> {
    let mut out = vec![0; grid.len()];
    let step = 1.0 / SAMPLES as f32;
    for x in 0..grid.width() {
        for z in 0..grid.height() {
            let mut blocked = 0;
            for a in 0..SAMPLES {
                for b in 0..SAMPLES {
                    let at = grid.world_of(
                        a as f32 * step + x as f32 + step / 2.0,
                        b as f32 * step + z as f32 + step / 2.0,
                    );
                    let node = |v: f32| (v * NODES_PER_UNIT + 0.5) as u32;
                    if view.node_blocked(node(at[0]), node(at[1])) {
                        blocked += 1;
                    }
                }
            }
            if blocked > BLOCKED_ABOVE {
                if let Some(slot) = grid.index(x, z).and_then(|i| out.get_mut(i)) {
                    *slot = 1;
                }
            }
        }
    }
    out
}

/// Whether a figure counts as economy (a worker: figure class 1 is exactly an RTS unit with one of
/// the six worker ids, `src: 0x00813140 [decomp]`, `src: 0x006EBDF0 [decomp]`).
fn is_worker(entity: &SeenEntity) -> bool {
    entity
        .unit
        .is_some_and(|unit| unit.category == 2 && sf2_game::goods::is_worker(unit.id))
}

/// Build the goods map: the blocked cells once, then all three kinds spread and stamped
/// (`src: 0x00A4C580 [decomp]`).
fn build_goods(grid: &InfluenceGrid, view: &dyn ClanView) -> sf2_game::clan::GoodsMap {
    let mut map = sf2_game::clan::GoodsMap::empty(grid.len(), blocked_cells(grid, view));
    for slot in 0..GOODS_KINDS.len() {
        rebuild_goods(&mut map, grid, view, slot);
    }
    map
}

/// Count the live deposits into the map: a cell's amount is the sum of what is left, its kind the
/// first deposit's (`src: 0x00A4B210 [decomp]`, `src: 0x00A4B2E0 [decomp]`).
fn count_goods(goods: &mut sf2_game::clan::GoodsMap, grid: &InfluenceGrid, view: &dyn ClanView) {
    goods.clear_deposits();
    for deposit in view.deposits() {
        if deposit.remaining == 0 {
            continue;
        }
        let Some(index) = grid.cell_of(deposit.at).and_then(|(x, z)| grid.index(x, z)) else {
            continue;
        };
        goods.add_deposit(index, deposit.goods, deposit.remaining);
    }
}

/// Seed one kind's layer from the cells of that kind and blur it
/// (`src: 0x00A4ADD0 [decomp]`).
fn rebuild_goods(
    goods: &mut sf2_game::clan::GoodsMap,
    grid: &InfluenceGrid,
    view: &dyn ClanView,
    slot: usize,
) {
    count_goods(goods, grid, view);
    let Some(&kind) = GOODS_KINDS.get(slot) else {
        return;
    };
    let mut layer: Vec<u16> = goods
        .amounts()
        .iter()
        .zip(goods.kinds())
        .map(|(&amount, &cell)| if cell == u16::from(kind) { amount } else { 0 })
        .collect();
    blur(grid, &mut layer);
    goods.set_layer(slot, layer, view.tick());
}

/// One tick of the cycle for `player` (`src: 0x00A3A5E0 [decomp]`): size the maps if the map's
/// size is new, recount who stands where, run this tick's phase and answer it.
///
/// Phase 0 spreads both maps, 2 the hostile one, 4 the friendly one; 6, 8 and 10 rebuild a
/// goods layer once its 30 s gate has passed.
pub fn step(influence: &mut Influence, player: &str, view: &dyn ClanView) -> u8 {
    let phase = influence.advance();
    size(influence, view);
    count(influence, player, view);
    match phase {
        0 => {
            spread_hostile(influence, view.tick());
            spread_friendly(influence, view.tick());
        }
        2 => spread_hostile(influence, view.tick()),
        4 => spread_friendly(influence, view.tick()),
        6 => refresh_goods(influence, view, 0),
        8 => refresh_goods(influence, view, 1),
        10 => refresh_goods(influence, view, 2),
        _ => {}
    }
    phase
}

/// Size the maps to the view's map; the goods map is built with them.
fn size(influence: &mut Influence, view: &dyn ClanView) {
    let grid = InfluenceGrid::from_extent(view.extent());
    if grid == influence.grid && influence.goods.is_some() {
        return;
    }
    influence.grid = grid;
    influence.fresh_maps();
    influence.goods = Some(build_goods(&grid, view));
}

/// Recount the raw layers from the living figures and buildings: the engine keeps them by
/// listening to every arrival, death and move (`src: 0x00A39CA0 [decomp]`,
/// `src: 0x00A39D20 [decomp]`). The player's own go to the friendly map; an enemy's, seen or
/// not, to the hostile one; anyone else's nowhere. Workers and buildings are economy, every
/// other figure army (`src: 0x00A74D80 [decomp]`, `src: 0x00A75BA0 [decomp]`).
fn count(influence: &mut Influence, player: &str, view: &dyn ClanView) {
    influence.friendly.clear_layer(friendly::ARMY);
    influence.friendly.clear_layer(friendly::ECONOMY);
    influence.hostile.clear_layer(hostile::ARMY);
    influence.hostile.clear_layer(hostile::ECONOMY);
    for entity in view.entities() {
        let economy = match entity.class {
            sf2_game::EntityClass::Figure => is_worker(&entity),
            sf2_game::EntityClass::Building => true,
            _ => continue,
        };
        if !entity.alive {
            continue;
        }
        let Some(index) = influence
            .grid
            .cell_of(entity.position)
            .and_then(|(x, z)| influence.grid.index(x, z))
        else {
            continue;
        };
        if entity.owner.as_deref() == Some(player) {
            let layer = if economy {
                friendly::ECONOMY
            } else {
                friendly::ARMY
            };
            influence.friendly.count(layer, index);
        } else if view.hostile(player, entity.id) {
            let layer = if economy {
                hostile::ECONOMY
            } else {
                hostile::ARMY
            };
            influence.hostile.count(layer, index);
        }
    }
}

/// `src: 0x00A75C90 [decomp]`: enemy economy into its spread, then enemy army into its.
fn spread_hostile(influence: &mut Influence, now: u64) {
    let Some(goods) = &influence.goods else {
        return;
    };
    let grid = influence.grid;
    influence.hostile.spread(
        &grid,
        goods.blocked(),
        hostile::ECONOMY,
        hostile::ECONOMY_SPREAD,
    );
    influence
        .hostile
        .spread(&grid, goods.blocked(), hostile::ARMY, hostile::ARMY_SPREAD);
    influence.hostile.set_stamp(now);
}

/// `src: 0x00A75800 [decomp]`: own economy into its spread.
fn spread_friendly(influence: &mut Influence, now: u64) {
    let Some(goods) = &influence.goods else {
        return;
    };
    let grid = influence.grid;
    influence.friendly.spread(
        &grid,
        goods.blocked(),
        friendly::ECONOMY,
        friendly::ECONOMY_SPREAD,
    );
    influence.friendly.set_stamp(now);
}

fn refresh_goods(influence: &mut Influence, view: &dyn ClanView, slot: usize) {
    let Some(goods) = influence.goods.as_mut() else {
        return;
    };
    let stamp = goods.stamp_slot(slot);
    if view.tick().saturating_sub(stamp) > GOODS_GATE {
        let grid = influence.grid;
        rebuild_goods(goods, &grid, view, slot);
    }
}

/// The strongest enemy cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnemyCell {
    /// The cell, `(x, z)`.
    pub cell: (u32, u32),
    /// Its centre in world units.
    pub centre: [f32; 2],
    /// The spread enemy economy there.
    pub strength: u16,
}

/// What the military and economy steps read off the maps. Every position is `[x, z]` in world
/// units; a map that has not run yet answers zero.
pub trait InfluenceView {
    /// The grid's size in cells, `(x, z)`.
    fn cells(&self) -> (u32, u32);

    /// Enemy army figures standing in the cell of `at`.
    fn enemy_army_at(&self, at: [f32; 2]) -> u16;

    /// Enemy workers and buildings standing in the cell of `at`.
    fn enemy_economy_at(&self, at: [f32; 2]) -> u16;

    /// The threat at a point: the spread of enemy army.
    fn threat_at(&self, at: [f32; 2]) -> u16;

    /// The spread of the enemies' economy at a point.
    fn enemy_base_at(&self, at: [f32; 2]) -> u16;

    /// The spread of the clan's own economy at a point (`src: 0x00A39FE0 [decomp]` reads it to
    /// tell a fight at home from one abroad).
    fn own_base_at(&self, at: [f32; 2]) -> u16;

    /// The spread of a goods kind's deposits at a point (kinds 1, 4 and 5).
    fn goods_at(&self, goods: u8, at: [f32; 2]) -> u16;

    /// The mean danger of the cells spanned by two corners: `(10 x cells with a worker fight
    /// + 0.1 x spread army) / cells` (`src: 0x00A3A3A0 [decomp]`).
    fn threat_in_area(&self, a: [f32; 2], b: [f32; 2]) -> f32;

    /// The cell with the most spread enemy economy, the first in layer order on a tie; `None`
    /// while the map holds none. The port's own query: the engine searches its cells per purpose.
    fn strongest_enemy_cell(&self) -> Option<EnemyCell>;

    /// The factor a target's squared distance is multiplied by (`src: 0x00A5BFE0 [decomp]`).
    fn target_weight(&self, at: [f32; 2]) -> f32 {
        1.0 + f32::from(self.threat_at(at)) * TARGET_THREAT_WEIGHT
    }

    /// Whether the target walk takes a spot at `at`: no enemy army in its cell and little
    /// around it (`src: 0x00A5BFE0 [decomp]`).
    fn target_open(&self, at: [f32; 2]) -> bool {
        self.enemy_army_at(at) == 0 && self.threat_at(at) < TARGET_MAX_THREAT
    }

    /// Whether both enemy spreads at `at` are low (`src: 0x00A70F80 [decomp]`).
    fn quiet(&self, at: [f32; 2]) -> bool {
        self.enemy_base_at(at) <= QUIET_MAX && self.threat_at(at) <= QUIET_MAX
    }
}

impl InfluenceView for Influence {
    fn cells(&self) -> (u32, u32) {
        (self.grid.width(), self.grid.height())
    }

    fn enemy_army_at(&self, at: [f32; 2]) -> u16 {
        self.value(&self.hostile, hostile::ARMY, at)
    }

    fn enemy_economy_at(&self, at: [f32; 2]) -> u16 {
        self.value(&self.hostile, hostile::ECONOMY, at)
    }

    fn threat_at(&self, at: [f32; 2]) -> u16 {
        self.value(&self.hostile, hostile::ARMY_SPREAD, at)
    }

    fn enemy_base_at(&self, at: [f32; 2]) -> u16 {
        self.value(&self.hostile, hostile::ECONOMY_SPREAD, at)
    }

    fn own_base_at(&self, at: [f32; 2]) -> u16 {
        self.value(&self.friendly, friendly::ECONOMY_SPREAD, at)
    }

    fn goods_at(&self, goods: u8, at: [f32; 2]) -> u16 {
        let index = self
            .grid
            .cell_of(at)
            .and_then(|(x, z)| self.grid.index(x, z));
        match (&self.goods, index) {
            (Some(map), Some(index)) => read(map.layer(goods), index),
            _ => 0,
        }
    }

    fn threat_in_area(&self, a: [f32; 2], b: [f32; 2]) -> f32 {
        let (Some(a), Some(b)) = (self.grid.cell_of(a), self.grid.cell_of(b)) else {
            return 0.0;
        };
        let (mut cells, mut fights, mut threat) = (0u32, 0u32, 0u32);
        for x in a.0.min(b.0)..=a.0.max(b.0) {
            for z in a.1.min(b.1)..=a.1.max(b.1) {
                let Some(index) = self.grid.index(x, z) else {
                    continue;
                };
                cells += 1;
                fights += u32::from(read(self.friendly.layer(friendly::FIGHTS), index) > 0);
                threat = threat.saturating_add(u32::from(read(
                    self.hostile.layer(hostile::ARMY_SPREAD),
                    index,
                )));
            }
        }
        if cells == 0 {
            return 0.0;
        }
        ((f64::from(fights) * AREA_FIGHT_WEIGHT
            + f64::from(threat) * f64::from(AREA_THREAT_WEIGHT))
            / f64::from(cells)) as f32
    }

    fn strongest_enemy_cell(&self) -> Option<EnemyCell> {
        let layer = self.hostile.layer(hostile::ECONOMY_SPREAD);
        let mut best: Option<(u32, u32, u16)> = None;
        for x in 0..self.grid.width() {
            for z in 0..self.grid.height() {
                let value = self.grid.index(x, z).map_or(0, |i| read(layer, i));
                if value > best.map_or(0, |(_, _, v)| v) {
                    best = Some((x, z, value));
                }
            }
        }
        best.map(|(x, z, strength)| EnemyCell {
            cell: (x, z),
            centre: self.grid.centre(x, z),
            strength,
        })
    }
}
