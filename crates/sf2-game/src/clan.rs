// SPDX-License-Identifier: GPL-3.0-or-later
//! The AI clan state the world keeps: activation, the ten parameters, the enemy list, the tech
//! allow list, the home point, the group registry and the influence-map slots
//! (`SF2-AI-CLAN`, `SF2-AI-PARAMS`, `SF2-AI-ACTIVATION`, `SF2-AI-INFLUENCE`).
//!
//! The engine keeps one `CAiClan` per AI player. It is created by the map load, its constructor
//! `0x00A3AE50` leaves `ActivationState` at 1, its activation `0x00A3D760` sets 2 and its
//! deactivation `0x00A3C940` sets 3. The scripts own every lever that reaches it - `PlayerActivate`,
//! `AIPlayerDeactivate`, the five parameter setters, the enemy list and the tech allow list - so
//! the state lives in the world: the script writes it, the seat of `sf2-ai` reads it through its
//! view, and the save and the state hash carry it (`SF2-AI-CLAN`, `SF2-SAVE-*`).
//!
//! What lives here is the state, not the decisions: the two influence maps' cells are here because
//! the military step reads them and a load must not lose them, but every algorithm that reads the
//! world to rebuild them is in `sf2-ai` (`SF2-AI-INFLUENCE`).

use std::collections::{BTreeMap, BTreeSet};

use sf2_data::ai::{ClanParameter, CLAN_PARAMETERS};

use crate::codec::{codec_enum, codec_struct, CodecError, Reader, Writer};
use crate::world::EntityId;

/// The engine's `ActivationState` (`0x00A3AE50` writes 1, `0x00A3D760` 2, `0x00A3C940` 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ActivationState {
    /// Built but not playing: the map's `PlayerActivate` has not run.
    Inactive,
    /// Running: the clan decides every second.
    Active,
    /// Switched off by `AIPlayerDeactivate`: the entities stay, the clan does nothing.
    Deactivated,
}

impl ActivationState {
    /// The number the engine stores at `clan+0x1E0`.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Self::Inactive => 1,
            Self::Active => 2,
            Self::Deactivated => 3,
        }
    }

    /// The state a stored code names; `None` for a code the engine never writes.
    #[must_use]
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Inactive),
            2 => Some(Self::Active),
            3 => Some(Self::Deactivated),
            _ => None,
        }
    }
}

/// The clan's parameter map (`clan+0x1A8 + 0x20`): ten code defaults at construction
/// (`0x00A49AD0`), written by the script's setters (`0x00A47F90`) and read by the steps
/// (`0x00A48050`).
///
/// The engine's read answers **-2** for a key that is not in the map and **-1** for the map's end
/// marker; [`Self::get`] keeps the -2, and the port never writes the marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClanParams {
    values: BTreeMap<u8, u32>,
}

impl Default for ClanParams {
    fn default() -> Self {
        Self::new()
    }
}

impl ClanParams {
    /// The ten defaults `0x00A49AD0` fills, keyed by their map ids 0..9.
    #[must_use]
    pub fn new() -> Self {
        Self {
            values: CLAN_PARAMETERS
                .iter()
                .map(|row| (row.id, row.default))
                .collect(),
        }
    }

    /// Write a key (`0x00A47F90`), answering the value it replaced.
    pub fn set(&mut self, id: u8, value: u32) -> Option<u32> {
        self.values.insert(id, value)
    }

    /// Read a key (`0x00A48050`): -2 when the map has no such key.
    #[must_use]
    pub fn get(&self, id: u8) -> i32 {
        self.values
            .get(&id)
            .map_or(-2, |value| i32::try_from(*value).unwrap_or(i32::MAX))
    }

    /// Write one of the ten named parameters (the script's setters name it by id).
    pub fn set_parameter(&mut self, parameter: ClanParameter, value: u32) -> Option<u32> {
        self.set(parameter.id(), value)
    }

    /// One of the ten named parameters; a key that is absent answers its constructor default.
    #[must_use]
    pub fn parameter(&self, parameter: ClanParameter) -> u32 {
        self.values
            .get(&parameter.id())
            .copied()
            .unwrap_or_else(|| parameter.default_value())
    }

    /// The keys the map holds, ascending (a save or a hash walks this).
    pub fn entries(&self) -> impl Iterator<Item = (u8, u32)> + '_ {
        self.values.iter().map(|(id, value)| (*id, *value))
    }

    /// How many keys the map holds (ten at construction until a script adds one).
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the map holds no key at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

/// One combat group of the clan's group registry (`CAiGroup`, SF2-AI-OBJECTS).
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The template the group was formed from (`Standard`, `Defend`, ...).
    pub name: String,
    /// The figures in it, in the order they joined.
    pub members: Vec<EntityId>,
}

impl Group {
    /// A group of a template with no members yet.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            members: Vec::new(),
        }
    }

    /// Whether a figure is in the group.
    #[must_use]
    pub fn contains(&self, figure: EntityId) -> bool {
        self.members.contains(&figure)
    }
}

/// The clan's group vector (`clan+0x1A8` group slots, `clan+0x1AC+0x5C`): the groups the military
/// step forms and sends.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Groups {
    next_id: u32,
    by_id: BTreeMap<u32, Group>,
}

impl Groups {
    /// No groups.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a group and answer its id.
    pub fn add(&mut self, name: impl Into<String>) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.by_id.insert(id, Group::new(name));
        id
    }

    /// A group by its id.
    #[must_use]
    pub fn get(&self, id: u32) -> Option<&Group> {
        self.by_id.get(&id)
    }

    /// A group by its id, for the step that fills it.
    pub fn get_mut(&mut self, id: u32) -> Option<&mut Group> {
        self.by_id.get_mut(&id)
    }

    /// Remove a group (the factory disbands it).
    pub fn remove(&mut self, id: u32) -> Option<Group> {
        self.by_id.remove(&id)
    }

    /// The groups in id order.
    pub fn groups(&self) -> impl Iterator<Item = (u32, &Group)> + '_ {
        self.by_id.iter().map(|(id, group)| (*id, group))
    }

    /// How many groups the clan holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    /// Whether the clan holds no group.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// Every group's members, one figure once (a figure the registry lists twice still counts
    /// once here).
    #[must_use]
    pub fn member_count(&self) -> usize {
        let mut seen: Vec<EntityId> = self
            .by_id
            .values()
            .flat_map(|group| group.members.iter().copied())
            .collect();
        seen.sort();
        seen.dedup();
        seen.len()
    }
}

/// The home point of a clan: floats at `+0x194`/`+0x198`, 128/128 until the map sets one
/// (`0x00A3CBD0`, SF2-AI-TICKORDER).
pub const HOME_DEFAULT: [f32; 2] = [128.0, 128.0];

/// What the tech tree may build (`AITechTreeGiveAll`, `AITechTreeAddBuilding`,
/// `AITechTreeAddBuildingUpgrade`): the allow map `0x00A40690`/`0x00A51FF0` the branching walk
/// `0x00A67C90` asks (`SF2-AI-TECHTREE`).
///
/// `AITechTreeAddBuilding` passes the constant 0 and `AITechTreeAddBuildingUpgrade` the constant 1;
/// the port keeps one set per kind, which is what the two actions feed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TechAllow {
    all: bool,
    buildings: BTreeSet<u16>,
    upgrades: BTreeSet<u16>,
}

impl TechAllow {
    /// Nothing allowed beyond what the tree already reaches.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `AITechTreeGiveAll`: everything the tech tree holds.
    pub fn give_all(&mut self) {
        self.all = true;
    }

    /// Whether everything is allowed (`AITechTreeGiveAll` ran).
    #[must_use]
    pub fn all(&self) -> bool {
        self.all
    }

    /// `AITechTreeAddBuilding`: one more building id.
    pub fn add_building(&mut self, id: u16) {
        self.buildings.insert(id);
    }

    /// `AITechTreeAddBuildingUpgrade`: one more upgrade id.
    pub fn add_upgrade(&mut self, id: u16) {
        self.upgrades.insert(id);
    }

    /// The building ids a script allowed.
    #[must_use]
    pub fn buildings(&self) -> &BTreeSet<u16> {
        &self.buildings
    }

    /// The upgrade ids a script allowed.
    #[must_use]
    pub fn upgrades(&self) -> &BTreeSet<u16> {
        &self.upgrades
    }

    /// Is a building id allowed (by `GiveAll` or by an add)?
    #[must_use]
    pub fn building_allowed(&self, id: u16) -> bool {
        self.all || self.buildings.contains(&id)
    }

    /// Is an upgrade id allowed (by `GiveAll` or by an add)?
    #[must_use]
    pub fn upgrade_allowed(&self, id: u16) -> bool {
        self.all || self.upgrades.contains(&id)
    }
}

/// The enemy list (`clan+0x1A8 + 0x08`): the entity id triples `AIEnemyAdd`/`AIEnemyRemove`/
/// `AIEnemyListClear` keep (`0x00A495E0`, `0x00A480A0`).
///
/// The engine stores 16-byte id triples; what a script *tag* resolves to is unread
/// (`SF2-AI-TRIBE`, "not found"), so the port keeps the script's tag itself, in tag order, and a
/// later reader resolves it against the world.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnemyList {
    tags: BTreeSet<String>,
}

impl EnemyList {
    /// No entry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `AIEnemyAdd`: note one enemy tag; an entry already listed stays one.
    pub fn add(&mut self, tag: &str) {
        self.tags.insert(tag.to_string());
    }

    /// `AIEnemyRemove`: drop one tag.
    pub fn remove(&mut self, tag: &str) {
        self.tags.remove(tag);
    }

    /// `AIEnemyListClear`: drop every entry.
    pub fn clear(&mut self) {
        self.tags.clear();
    }

    /// Whether a tag is listed.
    #[must_use]
    pub fn contains(&self, tag: &str) -> bool {
        self.tags.contains(tag)
    }

    /// Every listed tag, in tag order.
    pub fn tags(&self) -> impl Iterator<Item = &str> + '_ {
        self.tags.iter().map(String::as_str)
    }

    /// How many tags are listed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tags.len()
    }

    /// Whether the list is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }
}

// ---------------------------------------------------------------------------------------------
// The influence-map slots (state only; the rebuild reads the world and lives in `sf2-ai`).
// ---------------------------------------------------------------------------------------------

/// World units per influence cell edge are `1 / CELL_SCALE` (11.2, sixteen 0.7 nodes); the value
/// is the engine's own float (`src: 0x00A4AAE0 [decomp]`, the constant at `0x00B98634`).
pub const CELL_SCALE: f32 = f32::from_bits(0x3DB6_DB6E);

/// The strategic spread's factor, `clan+0x1DC` (`src: 0x00A3AE50 [decomp]`).
pub const SPREAD_FACTOR: f32 = 0.4;

/// How much a raw count weighs against the spread value it passes on
/// (`src: 0x00A74E70 [decomp]`).
pub const SOURCE_WEIGHT: u32 = 100;

/// The goods map's per-step factor (`src: 0x00A4ADD0 [decomp]`, the constant at `0x00B15F00`).
pub const BLUR_FACTOR: f32 = 0.2;

/// How many times both maps run their four sweeps (`src: 0x00A4ADD0 [decomp]`,
/// `0x00A3A5E0` passes 2 to the strategic spread).
pub const ITERATIONS: u32 = 2;

/// A goods layer is rebuilt only when **more than** this many clock units (30 s) have passed since
/// its last rebuild (`src: 0x00A3A5E0 [decomp]`).
pub const GOODS_GATE: u64 = 300;

/// The goods kinds the goods map spreads, in the order of the phases 6, 8 and 10
/// (`src: 0x00A3A5E0 [decomp]`).
pub const GOODS_KINDS: [u8; 3] = [1, 4, 5];

/// The last value of the phase counter; the tick after it runs phase 1
/// (`src: 0x00A3A5E0 [decomp]`: the counter is set to 0 and then incremented).
pub const LAST_INFLUENCE_PHASE: u8 = 10;

/// The phases that do work. Phase 0 runs once, on the first tick; the cycle afterwards is the ten
/// ticks 1..=10.
pub const INFLUENCE_WORK_PHASES: [u8; 6] = [0, 2, 4, 6, 8, 10];

/// Friendly layers (`src: 0x00A75940 [decomp]` makes four).
pub mod friendly {
    /// Own army figures.
    pub const ARMY: usize = 0;
    /// Own workers and buildings.
    pub const ECONOMY: usize = 1;
    /// The spread of the economy layer.
    pub const ECONOMY_SPREAD: usize = 2;
    /// Attacked workers, one mark per fight (`src: 0x00A39FE0 [decomp]`).
    pub const FIGHTS: usize = 3;
    /// How many layers the map has.
    pub const LAYERS: usize = 4;
}

/// Hostile layers (`src: 0x00A75D90 [decomp]` makes five; the fifth holds marks no rule here
/// writes).
pub mod hostile {
    /// Enemy army figures.
    pub const ARMY: usize = 0;
    /// The spread of the army layer.
    pub const ARMY_SPREAD: usize = 1;
    /// Enemy workers and buildings.
    pub const ECONOMY: usize = 2;
    /// The spread of the economy layer.
    pub const ECONOMY_SPREAD: usize = 3;
    /// An unused fifth layer the engine allocates.
    pub const LAYERS: usize = 5;
}

/// One cell of a layer, or 0 outside it.
#[must_use]
pub fn read(layer: &[u16], index: usize) -> u16 {
    layer.get(index).copied().unwrap_or(0)
}

/// The influence grid over a map (`src: 0x00A4AAE0 [decomp]`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct InfluenceGrid {
    width: u32,
    height: u32,
    scale: [f32; 2],
}

impl InfluenceGrid {
    /// The grid of a map of `extent` world units, `[x, z]`: each axis has
    /// `trunc(trunc(extent) x CELL_SCALE)` cells, and a position scales by `cells / extent`.
    #[must_use]
    pub fn from_extent(extent: [f32; 2]) -> Self {
        let axis = |size: f32| -> (u32, f32) {
            if !size.is_finite() || size <= 0.0 {
                return (0, 0.0);
            }
            let whole = f64::from(size.trunc());
            let cells = (whole * f64::from(CELL_SCALE)) as u32;
            (cells, (f64::from(cells) / f64::from(size)) as f32)
        };
        let (width, sx) = axis(extent[0]);
        let (height, sz) = axis(extent[1]);
        Self {
            width,
            height,
            scale: [sx, sz],
        }
    }

    /// Cells along `x`.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Cells along `z`.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// How many cells the grid has.
    #[must_use]
    pub fn len(&self) -> usize {
        (self.width as usize).saturating_mul(self.height as usize)
    }

    /// Whether the grid has no cell.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The layer index of a cell, `height x x + z` (`src: 0x00A4ACF0 [decomp]`); `None` outside.
    #[must_use]
    pub fn index(&self, x: u32, z: u32) -> Option<usize> {
        (x < self.width && z < self.height)
            .then(|| (self.height as usize) * (x as usize) + z as usize)
    }

    /// The cell of a world position: `trunc(|v x scale|)` per axis (`src: 0x00A4ABD0 [decomp]`).
    /// A position on or past the far edge answers the last cell (the engine reads past its layer
    /// there). `None` on an empty grid.
    #[must_use]
    pub fn cell_of(&self, at: [f32; 2]) -> Option<(u32, u32)> {
        if self.is_empty() {
            return None;
        }
        let axis = |v: f32, scale: f32, cells: u32| {
            let cell = (f64::from(v) * f64::from(scale)).abs() as u32;
            cell.min(cells - 1)
        };
        Some((
            axis(at[0], self.scale[0], self.width),
            axis(at[1], self.scale[1], self.height),
        ))
    }

    /// The world position of a point given in cell units (`src: 0x00A4ACD0 [decomp]`).
    #[must_use]
    pub fn world_of(&self, x: f32, z: f32) -> [f32; 2] {
        [x / self.scale[0], z / self.scale[1]]
    }

    /// The world position of a cell's centre.
    #[must_use]
    pub fn centre(&self, x: u32, z: u32) -> [f32; 2] {
        self.world_of(x as f32 + 0.5, z as f32 + 0.5)
    }

    /// The visiting order of one iteration of a spread: `(cell, neighbour)` over four sweeps,
    /// `+x`, `-x`, `+z`, `-z`; a rising sweep visits cells ascending, a falling one descending.
    /// On the edge a sweep starts from, the neighbour is the cell itself, or with `mirror` (the
    /// goods map) the cell next to it. On the far edge it is the cell itself.
    fn sweeps(&self, mirror: bool) -> Vec<(usize, usize)> {
        let (w, h) = (self.width, self.height);
        let mut out = Vec::with_capacity(self.len().saturating_mul(4));
        if self.is_empty() {
            return out;
        }
        let low = |v: u32, size: u32| match v.checked_sub(1) {
            Some(previous) => previous,
            None if mirror => 1.min(size - 1),
            None => 0,
        };
        let high = |v: u32, size: u32| (v + 1).min(size - 1);
        let mut push = |x: u32, z: u32, nx: u32, nz: u32| {
            if let (Some(cell), Some(neighbour)) = (self.index(x, z), self.index(nx, nz)) {
                out.push((cell, neighbour));
            }
        };
        for x in 0..w {
            for z in 0..h {
                push(x, z, low(x, w), z);
            }
        }
        for x in (0..w).rev() {
            for z in (0..h).rev() {
                push(x, z, high(x, w), z);
            }
        }
        for x in 0..w {
            for z in 0..h {
                push(x, z, x, low(z, h));
            }
        }
        for x in (0..w).rev() {
            for z in (0..h).rev() {
                push(x, z, x, high(z, h));
            }
        }
        out
    }
}

/// The strategic spread (`src: 0x00A74E70 [decomp]`): `target` is zeroed, then twice over the four
/// sweeps every cell adds `trunc((target[n] + 100 x source[n]) x 0.4)` of its neighbour `n`,
/// unless `n` is blocked. The added amount keeps its low sixteen bits; the sum saturates. The
/// sweeps work in place, so a value travels the whole length of a sweep.
pub fn spread(grid: &InfluenceGrid, source: &[u16], blocked: &[u16], target: &mut [u16]) {
    target.fill(0);
    let order = grid.sweeps(false);
    for _ in 0..ITERATIONS {
        for &(cell, neighbour) in &order {
            if read(blocked, neighbour) != 0 {
                continue;
            }
            let sum = u64::from(read(target, neighbour))
                + u64::from(SOURCE_WEIGHT) * u64::from(read(source, neighbour));
            let add = (sum as f64 * f64::from(SPREAD_FACTOR)) as u64 as u16;
            if let Some(slot) = target.get_mut(cell) {
                *slot = slot.saturating_add(add);
            }
        }
    }
}

/// The goods map's blur (`src: 0x00A4ADD0 [decomp]`): twice over the four sweeps, in place, every
/// cell becomes `trunc(cell + single(neighbour x 0.2))`, keeping the low sixteen bits. No cell is
/// blocked.
pub fn blur(grid: &InfluenceGrid, layer: &mut [u16]) {
    let order = grid.sweeps(true);
    for _ in 0..ITERATIONS {
        for &(cell, neighbour) in &order {
            let carried = (f64::from(read(layer, neighbour)) * f64::from(BLUR_FACTOR)) as f32;
            let value = (f64::from(read(layer, cell)) + f64::from(carried)) as u64 as u16;
            if let Some(slot) = layer.get_mut(cell) {
                *slot = value;
            }
        }
    }
}

/// One of the clan's two strategic maps: a few layers of cells (`+0x1B0` friendly, `+0x1B4`
/// hostile).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StrategicMap {
    layers: Vec<Vec<u16>>,
    stamp: Option<u64>,
}

impl StrategicMap {
    /// A map of `layers` layers over `cells` cells each, all zero, never spread.
    #[must_use]
    pub fn new(layers: usize, cells: usize) -> Self {
        Self {
            layers: vec![vec![0; cells]; layers],
            stamp: None,
        }
    }

    /// A layer's cells; empty for a layer the map does not have.
    #[must_use]
    pub fn layer(&self, layer: usize) -> &[u16] {
        self.layers.get(layer).map_or(&[], Vec::as_slice)
    }

    /// A layer's cells, for the count and the spread.
    pub fn layer_mut(&mut self, layer: usize) -> Option<&mut Vec<u16>> {
        self.layers.get_mut(layer)
    }

    /// How many layers the map has.
    #[must_use]
    pub fn layers(&self) -> usize {
        self.layers.len()
    }

    /// The clock of the last spread; `None` before the first.
    #[must_use]
    pub fn stamp(&self) -> Option<u64> {
        self.stamp
    }

    /// Stamp the last spread (the rebuild's own clock).
    pub fn set_stamp(&mut self, now: u64) {
        self.stamp = Some(now);
    }

    /// Zero one layer.
    pub fn clear_layer(&mut self, layer: usize) {
        if let Some(cells) = self.layers.get_mut(layer) {
            cells.fill(0);
        }
    }

    /// Add one to a cell of a layer.
    pub fn count(&mut self, layer: usize, index: usize) {
        if let Some(slot) = self.layers.get_mut(layer).and_then(|l| l.get_mut(index)) {
            *slot = slot.saturating_add(1);
        }
    }

    /// Spread one layer into another through the blocked cells.
    pub fn spread(&mut self, grid: &InfluenceGrid, blocked: &[u16], source: usize, target: usize) {
        let from = self.layer(source).to_vec();
        if let Some(to) = self.layers.get_mut(target) {
            spread(grid, &from, blocked, to);
        }
    }

    /// One cell of a layer.
    #[must_use]
    pub fn value(&self, layer: usize, index: usize) -> u16 {
        read(self.layer(layer), index)
    }
}

/// The goods map (`CAiInfluenceMapResource`): the deposits per cell, the blocked cells and one
/// spread layer per goods kind.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GoodsMap {
    amount: Vec<u16>,
    kind: Vec<u16>,
    blocked: Vec<u16>,
    spread: Vec<Vec<u16>>,
    stamps: [u64; 3],
}

impl GoodsMap {
    /// An empty map over `cells` cells with the blocked layer the rebuild computed.
    #[must_use]
    pub fn empty(cells: usize, blocked: Vec<u16>) -> Self {
        Self {
            amount: vec![0; cells],
            kind: vec![0; cells],
            blocked,
            spread: vec![Vec::new(); GOODS_KINDS.len()],
            stamps: [0; 3],
        }
    }

    /// Zero the deposit cells before a count.
    pub fn clear_deposits(&mut self) {
        self.amount.fill(0);
        self.kind.fill(0);
    }

    /// Count one live deposit into its cell: the amount sums, the kind is the first deposit's
    /// (`src: 0x00A4B210 [decomp]`, `src: 0x00A4B2E0 [decomp]`).
    pub fn add_deposit(&mut self, index: usize, goods: u8, remaining: u16) {
        if let Some(slot) = self.amount.get_mut(index) {
            *slot = slot.saturating_add(remaining);
        }
        if let Some(slot) = self.kind.get_mut(index) {
            if *slot == 0 {
                *slot = u16::from(goods);
            }
        }
    }

    /// The counted deposit amount per cell.
    #[must_use]
    pub fn amounts(&self) -> &[u16] {
        &self.amount
    }

    /// The first deposit's goods kind per cell.
    #[must_use]
    pub fn kinds(&self) -> &[u16] {
        &self.kind
    }

    /// The spread layer of a goods kind; empty for a kind the map does not spread.
    #[must_use]
    pub fn layer(&self, goods: u8) -> &[u16] {
        GOODS_KINDS
            .iter()
            .position(|&kind| kind == goods)
            .and_then(|slot| self.spread.get(slot))
            .map_or(&[], Vec::as_slice)
    }

    /// Store a rebuilt spread layer and stamp it.
    pub fn set_layer(&mut self, slot: usize, layer: Vec<u16>, tick: u64) {
        if let Some(target) = self.spread.get_mut(slot) {
            *target = layer;
        }
        if let Some(stamp) = self.stamps.get_mut(slot) {
            *stamp = tick;
        }
    }

    /// The raw stamp of a kind slot, 0 before the first rebuild.
    #[must_use]
    pub fn stamp_slot(&self, slot: usize) -> u64 {
        self.stamps.get(slot).copied().unwrap_or(0)
    }

    /// The clock of a goods kind's last rebuild.
    #[must_use]
    pub fn stamp(&self, goods: u8) -> Option<u64> {
        GOODS_KINDS
            .iter()
            .position(|&kind| kind == goods)
            .and_then(|slot| self.stamps.get(slot).copied())
    }

    /// The blocked layer: 1 where most of a cell cannot be walked.
    #[must_use]
    pub fn blocked(&self) -> &[u16] {
        &self.blocked
    }
}

/// The cycle's state: the clan's two strategic maps, its goods map and the phase counter
/// (`clan+0x1D8`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Influence {
    /// The map-sized grid; empty before the first tick.
    pub grid: InfluenceGrid,
    /// The clan's own figures and buildings (`+0x1B0`).
    pub friendly: StrategicMap,
    /// The enemies' (`+0x1B4`).
    pub hostile: StrategicMap,
    /// The goods deposits; `None` until the first tick sizes the maps.
    pub goods: Option<GoodsMap>,
    /// The phase the next tick runs (`+0x1D8`).
    pub phase: u8,
}

impl Influence {
    /// No maps yet; the first tick sizes them from the view.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The grid; empty before the first tick.
    #[must_use]
    pub fn grid(&self) -> InfluenceGrid {
        self.grid
    }

    /// The phase counter: the phase the next tick runs.
    #[must_use]
    pub fn phase(&self) -> u8 {
        self.phase
    }

    /// Advance the counter by one tick and answer the phase that runs: 0 once, then 1..=10 over
    /// and over (`src: 0x00A3A5E0 [decomp]`).
    pub fn advance(&mut self) -> u8 {
        let phase = self.phase;
        self.phase = if phase >= LAST_INFLUENCE_PHASE {
            1
        } else {
            phase + 1
        };
        phase
    }

    /// Whether a phase does work.
    #[must_use]
    pub fn phase_works(phase: u8) -> bool {
        INFLUENCE_WORK_PHASES.contains(&phase)
    }

    /// Throw the two strategic maps away, as a fresh activation does (`src: 0x00A3D760 [decomp]`
    /// creates them anew). The goods map and the counter stay.
    pub fn fresh_maps(&mut self) {
        let cells = self.grid.len();
        self.friendly = StrategicMap::new(friendly::LAYERS, cells);
        self.hostile = StrategicMap::new(hostile::LAYERS, cells);
    }

    /// Note an attacked worker of the clan at a position: the friendly map's fourth layer counts
    /// them (`src: 0x00A39FE0 [decomp]`).
    pub fn mark_worker_fight(&mut self, at: [f32; 2]) {
        if let Some(index) = self
            .grid
            .cell_of(at)
            .and_then(|(x, z)| self.grid.index(x, z))
        {
            self.friendly.count(friendly::FIGHTS, index);
        }
    }

    /// One cell of one of the maps at a world position.
    #[must_use]
    pub fn value(&self, map: &StrategicMap, layer: usize, at: [f32; 2]) -> u16 {
        self.grid
            .cell_of(at)
            .and_then(|(x, z)| self.grid.index(x, z))
            .map_or(0, |index| map.value(layer, index))
    }
}

/// The clan object of one AI player, as the world keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct ClanState {
    /// The player the clan plays (`pl_...`).
    pub player: String,
    state: ActivationState,
    /// The ten-parameter map (`+0x1A8 + 0x20`).
    pub params: ClanParams,
    /// The group registry.
    pub groups: Groups,
    /// The influence maps and their phase counter.
    pub influence: Influence,
    /// The enemy list (`AIEnemyAdd`/`AIEnemyRemove`).
    pub enemies: EnemyList,
    /// The tech allow list (`AITechTreeGiveAll`/`AITechTreeAddBuilding*`).
    pub tech: TechAllow,
    /// The home point, 128/128 until the home sub-step resolves it.
    home: [f32; 2],
    /// The clock stored at `(clan+0x1AC)+0x74` on activation; the military ramp reads it.
    pub activation_clock: Option<u64>,
}

impl ClanState {
    /// A clan for a player: inactive, the ten parameter defaults, no groups, no enemies, nothing
    /// allowed and unsized influence maps (the constructor `0x00A3AE50` plus `0x00A49AD0`).
    #[must_use]
    pub fn new(player: impl Into<String>) -> Self {
        Self {
            player: player.into(),
            state: ActivationState::Inactive,
            params: ClanParams::new(),
            groups: Groups::new(),
            influence: Influence::new(),
            enemies: EnemyList::new(),
            tech: TechAllow::new(),
            home: HOME_DEFAULT,
            activation_clock: None,
        }
    }

    /// The activation state.
    #[must_use]
    pub fn state(&self) -> ActivationState {
        self.state
    }

    /// Whether the clan decides.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.state == ActivationState::Active
    }

    /// Set the activation state (`0x00A3D760` 2, `0x00A3C940` 3), answering the previous one.
    pub fn set_state(&mut self, state: ActivationState) -> ActivationState {
        let previous = self.state;
        self.state = state;
        previous
    }

    /// Activate (`0x00A3D760`): state 2, the clock stored, both strategic maps fresh. Answers the
    /// previous state.
    pub fn activate(&mut self, clock: u64) -> ActivationState {
        let previous = self.set_state(ActivationState::Active);
        self.activation_clock = Some(clock);
        self.influence.fresh_maps();
        previous
    }

    /// Deactivate (`0x00A3C940`): state 3. The entities stay, the clan does nothing. Answers the
    /// previous state.
    pub fn deactivate(&mut self) -> ActivationState {
        self.set_state(ActivationState::Deactivated)
    }

    /// The home point (`+0x194`/`+0x198`).
    #[must_use]
    pub fn home(&self) -> [f32; 2] {
        self.home
    }

    /// Whether the home point is still the constructor's 128/128, which is the condition the tick
    /// resolves it under.
    #[must_use]
    pub fn home_is_default(&self) -> bool {
        self.home == HOME_DEFAULT
    }

    /// Set the home point (the map's placement or the home sub-step).
    pub fn set_home(&mut self, at: [f32; 2]) {
        self.home = at;
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`): every field of every saved clan type.
codec_enum!(ActivationState {
    1 => Inactive {},
    2 => Active {},
    3 => Deactivated {},
});
codec_struct!(ClanParams { values });
codec_struct!(Group { name, members });
codec_struct!(Groups { next_id, by_id });
codec_struct!(TechAllow {
    all,
    buildings,
    upgrades
});
codec_struct!(EnemyList { tags });
codec_struct!(InfluenceGrid {
    width,
    height,
    scale
});
codec_struct!(StrategicMap { layers, stamp });
codec_struct!(GoodsMap {
    amount,
    kind,
    blocked,
    spread,
    stamps
});
codec_struct!(Influence {
    grid,
    friendly,
    hostile,
    goods,
    phase
});
codec_struct!(ClanState {
    player,
    state,
    params,
    groups,
    influence,
    enemies,
    tech,
    home,
    activation_clock
});

/// Write a world's clan map (`player -> clan`) for the save and the hash.
pub fn write_clans(w: &mut Writer, clans: &BTreeMap<String, ClanState>) {
    w.put(clans);
}

/// Read a world's clan map back.
///
/// # Errors
///
/// [`CodecError`] when the bytes do not hold one.
pub fn read_clans(r: &mut Reader<'_>) -> Result<BTreeMap<String, ClanState>, CodecError> {
    r.get()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    /// A clan has the engine's three states (`SF2-AI-ACTIVATION`): inactive at construction, 2 on
    /// activation with the clock stored, 3 on deactivation, and 2 again on a later activation.
    #[test]
    fn a_clan_is_inactive_active_and_deactivated_with_the_engines_codes() {
        let mut clan = ClanState::new("pl_Orcs");
        assert_eq!(clan.state(), ActivationState::Inactive);
        assert_eq!(clan.state().code(), 1);
        assert_eq!(clan.home(), HOME_DEFAULT);
        assert!(clan.home_is_default());

        assert_eq!(clan.activate(42), ActivationState::Inactive);
        assert_eq!(clan.state().code(), 2);
        assert_eq!(clan.activation_clock, Some(42));

        assert_eq!(clan.deactivate(), ActivationState::Active);
        assert_eq!(clan.state().code(), 3);
        assert!(!clan.is_active());
        assert_eq!(clan.activation_clock, Some(42), "deactivation keeps it");

        assert_eq!(clan.activate(90), ActivationState::Deactivated);
        assert!(clan.is_active());
        assert_eq!(ActivationState::from_code(4), None);

        clan.set_home([64.0, 96.0]);
        assert!(!clan.home_is_default());
        assert_eq!(clan.home(), [64.0, 96.0]);
    }

    /// The ten code defaults (`0x00A49AD0`) and the map's own read rule: -2 for an absent key.
    #[test]
    fn the_parameter_map_holds_the_ten_defaults_and_reads_minus_two_when_absent() {
        let mut clan = ClanState::new("pl_Orcs");
        assert_eq!(clan.params.len(), 10);
        for row in CLAN_PARAMETERS {
            assert_eq!(clan.params.get(row.id), row.default as i32, "id {}", row.id);
        }
        assert_eq!(clan.params.get(10), -2);
        assert_eq!(clan.params.set(0, 3), Some(1));
        assert_eq!(clan.params.get(0), 3);
        assert_eq!(
            clan.params
                .set_parameter(ClanParameter::UnitTimerSeconds, 15),
            Some(30)
        );
        assert_eq!(clan.params.parameter(ClanParameter::UnitTimerSeconds), 15);
        assert_eq!(
            clan.params
                .parameter(ClanParameter::MilitaryOffensivePercent),
            100
        );
    }

    /// `AIEnemyAdd`/`AIEnemyRemove`/`AIEnemyListClear` keep a tag set in tag order.
    #[test]
    fn the_enemy_list_adds_removes_and_clears_tags() {
        let mut clan = ClanState::new("pl_Orcs");
        assert!(clan.enemies.is_empty());
        clan.enemies.add("Yria");
        clan.enemies.add("Boris");
        clan.enemies.add("Yria");
        let tags: Vec<&str> = clan.enemies.tags().collect();
        assert_eq!(tags, vec!["Boris", "Yria"]);
        assert!(clan.enemies.contains("Yria"));
        clan.enemies.remove("Yria");
        assert!(!clan.enemies.contains("Yria"));
        clan.enemies.clear();
        assert!(clan.enemies.is_empty());
    }

    /// The allow list the two tech actions feed (`SF2-AI-TECHTREE`).
    #[test]
    fn the_tech_allow_list_takes_buildings_upgrades_and_give_all() {
        let mut clan = ClanState::new("pl_Orcs");
        assert!(!clan.tech.building_allowed(128));
        clan.tech.add_building(128);
        clan.tech.add_upgrade(10);
        assert!(clan.tech.building_allowed(128));
        assert!(clan.tech.upgrade_allowed(10));
        assert!(!clan.tech.building_allowed(10));
        assert!(!clan.tech.all());
        clan.tech.give_all();
        assert!(clan.tech.all());
        assert!(clan.tech.building_allowed(7) && clan.tech.upgrade_allowed(7));
    }

    /// The phase counter runs 0 once and then 1..=10 (`0x00A3A5E0`).
    #[test]
    fn the_influence_phase_counter_runs_zero_once_and_then_ten_ticks() {
        let mut clan = ClanState::new("pl_Orcs");
        let phases: Vec<u8> = (0..=20).map(|_| clan.influence.advance()).collect();
        let expected: Vec<u8> = std::iter::once(0).chain(1..=10).chain(1..=10).collect();
        assert_eq!(phases, expected);
        assert!(Influence::phase_works(0) && Influence::phase_works(10));
        assert!(!Influence::phase_works(1));
    }

    /// The whole clan record survives the save encoding, influence cells included.
    #[test]
    fn the_clan_state_round_trips_through_its_encoding() {
        let mut clan = ClanState::new("pl_Orcs");
        clan.activate(100);
        clan.set_home([12.5, -3.0]);
        clan.params.set_parameter(ClanParameter::TroupSize, 20);
        clan.enemies.add("Yria");
        clan.tech.add_building(128);
        clan.tech.add_upgrade(10);
        clan.groups.add("Standard");
        let grid = InfluenceGrid::from_extent([56.0, 12.0]);
        clan.influence.grid = grid;
        clan.influence.fresh_maps();
        clan.influence.friendly.count(0, 2);
        clan.influence.hostile.count(1, 4);
        clan.influence.advance();
        clan.influence.advance();

        let mut w = Writer::new();
        w.put(&clan);
        let bytes = w.finish();
        let back: ClanState = Reader::new(&bytes).get().unwrap();
        assert_eq!(back, clan);
        let mut again = Writer::new();
        again.put(&back);
        assert_eq!(again.finish(), bytes, "bit exact");
        for cut in 0..bytes.len() {
            assert!(
                Reader::new(&bytes[..cut]).get::<ClanState>().is_err(),
                "cut {cut}"
            );
        }
    }
}
