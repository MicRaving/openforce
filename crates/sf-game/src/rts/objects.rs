// SPDX-License-Identifier: GPL-3.0-or-later
//! The map objects the RTS part works with: the resource deposits (trees, stones, ore, berry
//! bushes, Aria springs, Lenya herbs, fish shoals and the farm fields, RTS-01-03 and RTS-01-16)
//! and the monuments and bindstones (the special objects, RTS-01-04).
//!
//! Object ids follow the engine's object table: the map's `0x1D` world objects in file order
//! (the types the loader places, 0x006BC980), then the `0x23` portals, then the `0x1E` specials,
//! then the `0x14` resource objects, numbered from 1 (SAVE-01-T3: the fresh save's table equals
//! `Greyfell start.sav`). An object is only added when its anchor cell holds none yet (0x006C0260).
//!
//! A deposit starts with the `ResourceAmount` of its type (chunk 2050) as its current and its
//! maximum amount (resource data attributes `0x0D` / `0x0C`); a tree also gets its size
//! (attribute `7`) 100 (0x006C0560). Every deposit of the regrowing kinds is entered into the
//! regrowth map (0x0071D880: types `0x80..0x200` and `0x500..0x780`), which adds 1 % of the
//! maximum every 600 steps (0x006BE8C0, [`MapObjects::regrowth_step`]).

use std::collections::{BTreeMap, BTreeSet};

use crate::figure::Cell;
use crate::rts::goods::good;

/// What a gatherer of the RTS chains takes from an object, by object type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    /// Types `0x200..=0x2FF`: cut to logs (delivered as wood).
    Tree,
    /// Types `0x100..=0x1FF`: crushed to stone.
    Stone,
    /// Types `0x600..=0x6FF`, the miner's: `0x600..=0x67F` give iron, `0x680..=0x6FF`
    /// moonsilver (0x006EC4C0) [trace T-001: the miners' targets are 0x600..0x606].
    Iron,
}

impl Resource {
    pub fn of_type(kind: u16) -> Option<Resource> {
        match kind {
            0x200..=0x2FF => Some(Resource::Tree),
            0x100..=0x1FF => Some(Resource::Stone),
            0x600..=0x6FF => Some(Resource::Iron),
            _ => None,
        }
    }

    /// The good a gatherer carries home from an object of type `kind` (the cut 0x006EF1B0 log,
    /// the crush stone, the mine 0x006EC4C0 iron or moonsilver).
    pub fn carried_from(kind: u16) -> Option<u8> {
        match kind {
            0x680..=0x6FF => Some(good::MOONSILVER),
            _ => Resource::of_type(kind).map(Resource::carried),
        }
    }

    /// The good the gatherer carries home (for the miner: from iron ore).
    pub fn carried(self) -> u8 {
        match self {
            Resource::Tree => good::LOG,
            Resource::Stone => good::STONE,
            Resource::Iron => good::IRON,
        }
    }

    /// The resource as the player's own words (the placement hint's line). Ours: the engine has
    /// no such text; a mine with no deposit in reach is accepted and its miners simply idle
    /// (0x006F9512 never looks for a deposit; 0x006EF320 finds nothing), which read as a broken
    /// mine in two playtests (pt-free4 F4-10, pt-ood3 D2).
    pub fn label(self) -> &'static str {
        match self {
            Resource::Tree => "trees",
            Resource::Stone => "stone",
            Resource::Iron => "iron ore",
        }
    }
}

/// The kinds of resource deposit, by object type. The ranges are the engine's (the loader
/// 0x006BC980, the type tests of the drawing 0x007E0AA0 / 0x007E1020 and of the deposit
/// classifier 0x00A3E970) and the script's (`object/object_resource_init.lua`,
/// `kGdObjGrp*Min/Max`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Deposit {
    /// `0x80..=0xFF`: the elves' gatherer's (job 51, building 33).
    BerryBush,
    /// `0x100..=0x1FF`.
    Stone,
    /// `0x200..=0x2FF`.
    Tree,
    /// `0x300`: a farmer's sown field.
    Wheat,
    /// `0x302`.
    Mushroom,
    /// `0x500..=0x57F`: the shrine worker's (job 52).
    AriaSpring,
    /// `0x580..=0x5FF`: the shrine worker's.
    LenyaHerb,
    /// `0x600..=0x67F`.
    Iron,
    /// `0x680..=0x6FF`.
    Moonsilver,
    /// `0x700..=0x77F`: the fisher's (job 95).
    Fish,
}

impl Deposit {
    pub fn of_type(kind: u16) -> Option<Deposit> {
        Some(match kind {
            0x80..=0xFF => Deposit::BerryBush,
            0x100..=0x1FF => Deposit::Stone,
            0x200..=0x2FF => Deposit::Tree,
            0x300 => Deposit::Wheat,
            0x302 => Deposit::Mushroom,
            0x500..=0x57F => Deposit::AriaSpring,
            0x580..=0x5FF => Deposit::LenyaHerb,
            0x600..=0x67F => Deposit::Iron,
            0x680..=0x6FF => Deposit::Moonsilver,
            0x700..=0x77F => Deposit::Fish,
            _ => return None,
        })
    }

    /// The deposit class number the engine's classifier gives (0x00A3E970): 1 stone, 2 tree,
    /// 3 berry bush, 4 Lenya, 5 Aria, 6 moonsilver, 7 iron, 8 fish; 0 for the farm fields.
    pub fn class(self) -> u8 {
        match self {
            Deposit::Stone => 1,
            Deposit::Tree => 2,
            Deposit::BerryBush => 3,
            Deposit::LenyaHerb => 4,
            Deposit::AriaSpring => 5,
            Deposit::Moonsilver => 6,
            Deposit::Iron => 7,
            Deposit::Fish => 8,
            Deposit::Wheat | Deposit::Mushroom => 0,
        }
    }
}

/// Whether the regrowth map tracks an object of this type (the insert 0x0071D880, called by the
/// adders 0x006C0110, 0x006C0450, 0x006C04E0 and the `0x14` loader): `0x80..0x200` and
/// `0x500..0x780`. Trees grow back another way ([`TreeRegrowth`]).
pub fn regrows(kind: u16) -> bool {
    (0x80..0x200).contains(&kind) || (0x500..0x780).contains(&kind)
}

/// The regrowth period in steps: the counter in the object manager (`+0x4C00E`, chunk `0x12`'s
/// fourth header word) starts at 600 (ctor 0x0071CF30) and is reloaded with 600 (0x0071E100).
pub const REGROWTH_PERIOD: u16 = 600;
/// The tree list runs every 150 steps (0x006BEA50: step `% 0x96`).
pub const TREE_PERIOD: u64 = 150;
/// What each tree-list run takes off a cut tree's countdown (0x006BEA50: `- 0x3C`).
pub const TREE_COUNTDOWN_STEP: u32 = 60;
/// A grown tree's size (attribute 7): the map loads trees with 100 (0x006C0560 with 100) and a
/// growing tree leaves the list when it reaches it (0x006BEA50).
pub const TREE_GROWN: u8 = 100;
/// The least size a tree is cut at (0x006EF320 the wood search, 0x006F8AFF the order on a tree:
/// `0x1D < size`). A planted or regrown tree gets there after 29 runs of the tree list, about
/// seven minutes; the map's own trees stand at [`TREE_GROWN`].
pub const TREE_CUT_SIZE: u8 = 30;
/// The highest object id plus one: the allocator wraps at `0x4000` (0x0071C3A0).
pub const OBJECT_SLOTS: u16 = 0x4000;

/// One resource deposit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceObject {
    pub kind: u16,
    pub cell: Cell,
    /// Degrees (the map record's angle word).
    pub angle: u16,
    /// Resource data attribute `0x0D`.
    pub amount: u16,
    /// Resource data attribute `0x0C`.
    pub max: u16,
    /// Resource data attribute `7`, a tree's size in percent (100 grown; 0 for other kinds).
    pub size: u8,
    /// The regrowth map's 16-bit fraction (chunk `0x13`) when the object is in it.
    pub regrowth: Option<u16>,
    /// The object row's flag byte (`+10`): bit 0 marks a **growing tree** (set when a tree of
    /// size smaller than 100 is entered into the tree list, 0x0071D920 / 0x006C0560 and after the
    /// list's grow or the return regrow, 0x006BEA50 / 0x006BC680; cleared at the first work
    /// stroke on it, 0x006EF1B0); bit `0x40` keeps a cut tree from being listed for regrowth,
    /// 0x006BFF50, and is the forester's planted tree.
    pub flags: u8,
}

impl ResourceObject {
    /// A deposit as the map loader adds it: full amount, a tree full grown, a regrowing kind in
    /// the regrowth map with fraction 0.
    pub fn placed(kind: u16, cell: Cell, angle: u16, amount: u16) -> ResourceObject {
        ResourceObject {
            kind,
            cell,
            angle,
            amount,
            max: amount,
            size: if Deposit::of_type(kind) == Some(Deposit::Tree) {
                TREE_GROWN
            } else {
                0
            },
            regrowth: regrows(kind).then_some(0),
            flags: 0,
        }
    }

    pub fn deposit(&self) -> Option<Deposit> {
        Deposit::of_type(self.kind)
    }

    /// Whether a gatherer's search may choose it by its size (0x006EF320): a tree from
    /// [`TREE_CUT_SIZE`] on, any other deposit always.
    pub fn big_enough(&self) -> bool {
        self.deposit() != Some(Deposit::Tree) || self.size >= TREE_CUT_SIZE
    }

    /// Whether the cut-tree order and its cursor take it (0x006F8AFF): a tree with a take left
    /// (`9 < amount`) and of cutting size (`0x1D < size`); any other deposit always.
    pub fn takes_gather_order(&self) -> bool {
        self.deposit() != Some(Deposit::Tree) || (self.amount >= 10 && self.size >= TREE_CUT_SIZE)
    }
}

/// One entry of the tree list (object manager `+0x4C018`, chunk `0x1B`: `{u16 object, u16 type,
/// u16 x, u16 y, u32 countdown}`). A cut tree is entered with object 0 and a countdown of
/// `(d + 40) * 600` for a draw `d` of `Random(100)` (0x006BFF50 -> 0x0071D920); every
/// [`TREE_PERIOD`] steps the countdown loses [`TREE_COUNTDOWN_STEP`], and at 0 a tree of the same
/// type grows on the cell when it is free (0x006BEA50 -> 0x006C0560, size 1). While the object
/// is set the tree grows one percent a run and its amount follows its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeRegrowth {
    pub object: u16,
    pub kind: u16,
    pub cell: Cell,
    pub countdown: u32,
}

/// The monument kinds a mod race may take beyond the engine's seven (`0x303..=0x309`; ours,
/// RACE-NEW, FACTION-01-6): 256 object types above every range the `0x1D` loader
/// places and above every row of the shipped object library (`sql_object.lua` ends at 3292). The
/// range matters: `sql_object.lua`'s rows 1024.. are drawn scenery (1024 is the water reed), so a
/// monument registered there would replace the drawing of every such object on every map. They are
/// special objects like the engine's monuments, so the race table's rows (chunk 2037) decide how
/// many races exist, not the loader's fixed list.
pub const MOD_MONUMENT_KINDS: std::ops::RangeInclusive<u16> = 0x1000..=0x10FF;

/// The range mod monuments were first written in. A mod made then still places its monument; the
/// editor allocates from [`MOD_MONUMENT_KINDS`] only.
pub const LEGACY_MOD_MONUMENT_KINDS: std::ops::RangeInclusive<u16> = 0x400..=0x4FF;

/// Whether a `0x1E` special of this kind is placed: the bindstone, an engine monument or a mod
/// race's monument.
pub fn special_kind(kind: u16) -> bool {
    kind == 0x301
        || (0x303..=0x309).contains(&kind)
        || MOD_MONUMENT_KINDS.contains(&kind)
        || LEGACY_MOD_MONUMENT_KINDS.contains(&kind)
}
/// A special object: a bindstone (`0x301`) or a monument (`0x303..=0x309`, or a mod race's kind
/// in [`MOD_MONUMENT_KINDS`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpecialObject {
    pub id: u16,
    pub kind: u16,
    pub cell: Cell,
    pub angle: u16,
    /// The map record's last byte: how many productions the slot queues.
    pub capacity: u8,
}

/// The object types the `0x1D` loader places (as the fresh save numbers them).
pub fn placed_type(t: u16) -> bool {
    let in_range = |lo: u16, len: u16| t.wrapping_sub(lo) < len;
    let generic = (in_range(0x300, 0x100) || in_range(0x780, 0x100) || in_range(0x980, 0x680))
        && t != 0x30A
        && t != 0xB2B
        && t != 0x301
        && !(0x303..=0x309).contains(&t)
        && !in_range(0x580, 0x80)
        && !in_range(0x500, 0x80);
    t == 0x30A
        || in_range(0x200, 0x100)
        || in_range(0x100, 0x100)
        || generic
        || in_range(0x500, 0x100)
        || in_range(0x80, 0x80)
        || in_range(0x600, 0x180)
}

/// Whether the `0x1D` loader gives an object of this type a resource amount: trees (0x006C0560),
/// stones (0x006C04E0), Aria and Lenya (0x006C0110), berry bushes, fish, iron and moonsilver
/// (0x006C0450).
fn loaded_with_amount(t: u16) -> bool {
    (0x80..0x300).contains(&t) || (0x500..0x780).contains(&t)
}

/// The race a monument type stands for, in the engine's race numbering (0x0071D810: human
/// `0x303` 1, dwarf `0x304` 2, elf `0x305` 3, dark elf `0x306` 6, orc `0x307` 5, troll `0x308` 4;
/// the names are chunk 2050's 771..776, the numbers those of 2005 `Race` and 2029 `RaceID`).
pub fn monument_race(kind: u16) -> Option<u8> {
    match kind {
        0x303 => Some(1),
        0x304 => Some(2),
        0x305 => Some(3),
        0x306 => Some(6),
        0x307 => Some(5),
        0x308 => Some(4),
        _ => None,
    }
}

/// The records of the map's chunk `0x14` (the loader reads `len / 8` records of five words at a
/// 10-byte stride, 0x006BC980): `(x, y, type, angle)` of the `0x500..=0x5FF` ones.
pub fn chunk14_resources(doc: &sf_map::MapDocument) -> Vec<(Cell, u16, u16)> {
    let word = |p: &[u8], at: usize| -> Option<u16> {
        Some(u16::from_le_bytes([*p.get(at)?, *p.get(at + 1)?]))
    };
    let mut out = Vec::new();
    for chunk in doc.chunks_with(0x14) {
        let p = &chunk.payload;
        for i in 0..p.len() / 8 {
            let at = i * 10;
            let (Some(x), Some(y), Some(kind), Some(angle), Some(_)) = (
                word(p, at),
                word(p, at + 2),
                word(p, at + 4),
                word(p, at + 6),
                word(p, at + 8),
            ) else {
                break;
            };
            if (0x500..0x600).contains(&kind) {
                out.push((Cell::new(x, y), kind, angle));
            }
        }
    }
    out
}

/// The deposits and the specials of a map, and the object manager's resource state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapObjects {
    pub resources: BTreeMap<u16, ResourceObject>,
    pub specials: Vec<SpecialObject>,
    /// Every object id in use (deposits, specials and the other placed objects).
    pub used: BTreeSet<u16>,
    /// The allocator's cursor: the id it gave last (object manager `+0x4C008`, chunk `0x12`'s
    /// first header word); the next object takes the first free id after it (0x0071C3A0).
    pub last_id: u16,
    /// Steps until the next regrowth (object manager `+0x4C00E`, chunk `0x12`'s fourth word).
    pub regrowth_countdown: u16,
    /// The tree list (chunk `0x1B`).
    pub trees: Vec<TreeRegrowth>,
    /// The field list (object manager `+0x4C02C`, chunk `0x29`: `u16` object ids): the fields
    /// a farmer sowed, in sowing order, grown by 0x006BE810 (RTS-01-23).
    pub fields: Vec<u16>,
}

impl Default for MapObjects {
    fn default() -> Self {
        MapObjects {
            resources: BTreeMap::new(),
            specials: Vec::new(),
            used: BTreeSet::new(),
            last_id: 0,
            regrowth_countdown: REGROWTH_PERIOD,
            trees: Vec::new(),
            fields: Vec::new(),
        }
    }
}

/// Two deposits of a kind belong together when they are fewer cells than this apart on both axes
/// (0x00A3E910, UI-01-339).
const CLUSTER_STEP: u16 = 7;

impl MapObjects {
    /// What the deposit `id` holds together with every deposit of its class that a chain of
    /// steps under [`CLUSTER_STEP`] cells reaches from it: the number behind its name under the
    /// pointer (0x00A3C960, 0x00A3E910). `None` for a tree and a field, which the original does not count,
    /// and for what is no deposit.
    pub fn cluster_amount(&self, id: u16) -> Option<u32> {
        let first = self.resources.get(&id)?;
        let class = Deposit::of_type(first.kind)
            .filter(|d| !matches!(d, Deposit::Tree | Deposit::Wheat))?;
        let mut rest: Vec<&ResourceObject> = self
            .resources
            .values()
            .filter(|o| Deposit::of_type(o.kind) == Some(class))
            .collect();
        let mut open = vec![first.cell];
        let mut sum = 0u32;
        while let Some(at) = open.pop() {
            rest.retain(|o| {
                let near = o.cell.x.abs_diff(at.x) < CLUSTER_STEP
                    && o.cell.y.abs_diff(at.y) < CLUSTER_STEP;
                if near {
                    sum = sum.saturating_add(u32::from(o.amount));
                    open.push(o.cell);
                }
                !near
            });
        }
        Some(sum)
    }

    /// Number the map's objects as the engine does and keep the deposits and the specials.
    pub fn from_map(doc: &sf_map::MapDocument, amounts: &BTreeMap<u16, u16>) -> MapObjects {
        let mut out = MapObjects::default();
        let mut anchors: BTreeSet<Cell> = BTreeSet::new();
        let mut next: u16 = 1;
        let mut add = |out: &mut MapObjects, cell: Cell| -> Option<u16> {
            if !anchors.insert(cell) {
                return None;
            }
            let id = next;
            next = next.saturating_add(1);
            out.used.insert(id);
            out.last_id = id;
            Some(id)
        };
        for o in &doc.views.world_objects {
            if !placed_type(o.object_type) {
                continue;
            }
            let cell = Cell::new(o.id_low, o.id_high);
            let Some(id) = add(&mut out, cell) else {
                continue;
            };
            if loaded_with_amount(o.object_type) {
                let n = amounts.get(&o.object_type).copied().unwrap_or(0);
                out.resources
                    .insert(id, ResourceObject::placed(o.object_type, cell, o.pos, n));
            }
        }
        for p in &doc.views.portals {
            add(&mut out, Cell::new(p.cell.x(), p.cell.y()));
        }
        for s in &doc.views.specials {
            let kind = s.object_id();
            if !special_kind(kind) {
                continue;
            }
            let cell = Cell::new(s.id_low, s.id_high);
            let Some(id) = add(&mut out, cell) else {
                continue;
            };
            out.specials.push(SpecialObject {
                id,
                kind,
                cell,
                angle: s.x,
                capacity: s.y,
            });
        }
        for (cell, kind, angle) in chunk14_resources(doc) {
            let Some(id) = add(&mut out, cell) else {
                continue;
            };
            let n = amounts.get(&kind).copied().unwrap_or(0);
            out.resources
                .insert(id, ResourceObject::placed(kind, cell, angle, n));
        }
        out
    }

    pub fn special(&self, id: u16) -> Option<&SpecialObject> {
        self.specials.iter().find(|s| s.id == id)
    }

    /// The deposit standing on `cell`.
    pub fn deposit_at(&self, cell: Cell) -> Option<(u16, &ResourceObject)> {
        self.resources
            .iter()
            .find(|(_, o)| o.cell == cell)
            .map(|(id, o)| (*id, o))
    }

    /// How many deposits of each kind the table holds.
    pub fn census(&self) -> BTreeMap<Deposit, usize> {
        let mut out = BTreeMap::new();
        for o in self.resources.values() {
            if let Some(d) = o.deposit() {
                *out.entry(d).or_insert(0) += 1;
            }
        }
        out
    }

    /// The regrowth step of the object tool box (0x006BE8C0), once per step: the counter loses
    /// one, and when it reaches 0 every object in the regrowth map adds
    /// `(max << 16) / 100` to its fraction, the carry raising the current amount up to the
    /// maximum; then the counter is reloaded with [`REGROWTH_PERIOD`]. `true` when it ran.
    pub fn regrowth_step(&mut self) -> bool {
        self.regrowth_countdown = self.regrowth_countdown.wrapping_sub(1);
        if self.regrowth_countdown != 0 {
            return false;
        }
        for o in self.resources.values_mut() {
            let Some(fraction) = o.regrowth else {
                continue;
            };
            let sum = (u32::from(o.max) << 16) / 100 + u32::from(fraction);
            let amount = (sum >> 16) + u32::from(o.amount);
            o.amount = amount.min(u32::from(o.max)) as u16;
            o.regrowth = Some(sum as u16);
        }
        self.regrowth_countdown = REGROWTH_PERIOD;
        true
    }

    /// Take `n` from a deposit's amount, down to 0 (0x00753D70 through 0x006B9C50); the amount
    /// left.
    pub fn take(&mut self, id: u16, n: u16) -> Option<u16> {
        let o = self.resources.get_mut(&id)?;
        o.amount = o.amount.saturating_sub(n);
        Some(o.amount)
    }

    /// The id the allocator gives next (0x0071C3A0): the first free id after [`Self::last_id`],
    /// wrapping from `0x3FFF` to 1.
    pub fn next_free_id(&self) -> Option<u16> {
        // No `id + 1` first: the cursor comes from a save's chunk header and may be 0xFFFF.
        let after = |id: u16| if id >= OBJECT_SLOTS - 1 { 1 } else { id + 1 };
        let mut id = after(self.last_id);
        for _ in 1..OBJECT_SLOTS {
            if !self.used.contains(&id) {
                return Some(id);
            }
            id = after(id);
        }
        None
    }

    /// Add an object at the allocator's next id; its id.
    pub fn allocate(&mut self) -> Option<u16> {
        let id = self.next_free_id()?;
        self.used.insert(id);
        self.last_id = id;
        Some(id)
    }

    /// An object leaves the table (0x006BFC50): its id is free again; a regrowing deposit
    /// leaves the regrowth map with it.
    pub fn remove(&mut self, id: u16) -> Option<ResourceObject> {
        self.used.remove(&id);
        self.resources.remove(&id)
    }

    /// The tree list's entry for `cell` (0x0071DAA0 compares the cell).
    pub fn tree_entry(&self, cell: Cell) -> Option<usize> {
        self.trees.iter().position(|t| t.cell == cell)
    }

    /// Enter a tree into the tree list unless its cell already has an entry (0x0071D920): a cut
    /// tree with object 0 and a countdown of `(delay + 40) * 600` steps' worth, a growing tree
    /// (`delay` `None`, 0x006C0560) with its object, countdown 0 and its row's **flag bit 0**
    /// set (the flag argument of 0x0071D920; only when the entry was really added - a cell that
    /// already has an entry keeps it and the row gets no bit). `true` when the entry was added.
    pub fn list_tree(&mut self, object: u16, kind: u16, cell: Cell, delay: Option<u16>) -> bool {
        if self.tree_entry(cell).is_some() {
            return false;
        }
        let (entry_object, countdown, growing) = match delay {
            Some(d) => (0, (u32::from(d) + 40) * 600, false),
            None => (object, 0, true),
        };
        if growing {
            if let Some(o) = self.resources.get_mut(&object) {
                o.flags |= 1;
            }
        }
        self.trees.push(TreeRegrowth {
            object: entry_object,
            kind,
            cell,
            countdown,
        });
        true
    }

    /// Take a growing tree out of the tree list by its object id (0x0071D9C0 called from the
    /// work stroke 0x006EF1B0): the first entry whose object word equals `object` leaves and the
    /// entries after it shift down; a cut tree's entry holds object 0, so a live id never
    /// matches it. `false` when no entry matched.
    pub fn unlist_tree(&mut self, object: u16) -> bool {
        let Some(i) = self.trees.iter().position(|t| t.object == object) else {
            return false;
        };
        self.trees.remove(i);
        true
    }

    /// The amount of a growing tree of `size` percent (0x006BEA50): `max * size / 100` rounded to
    /// tens, at least 10.
    pub fn growing_amount(max: u16, size: u8) -> u16 {
        let n = ((u32::from(max) * u32::from(size)) / 100 + 5) / 10 * 10;
        if n == 0 {
            10
        } else {
            n.min(u32::from(u16::MAX)) as u16
        }
    }

    /// When the player comes back to a map whose dump was kept (0x006BC680, called by
    /// `CAppSession::LoadGame` for a map dump, not for a save game): every deposit holding less
    /// than 75 % of its maximum is raised to 75 %. (The tree list's part, which draws, is
    /// [`crate::World::return_to_map`].)
    pub fn restore_on_return(&mut self) {
        for o in self.resources.values_mut() {
            if o.max != 0 && u32::from(o.amount) * 100 / u32::from(o.max) < 75 {
                o.amount = (u32::from(o.max) * 75 / 100) as u16;
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_cursor_past_the_slots_wraps_to_one() {
        let objects = MapObjects {
            last_id: u16::MAX,
            ..MapObjects::default()
        };
        assert_eq!(objects.next_free_id(), Some(1));
    }

    /// 0x00A3E910: a deposit counts with its whole chain of the same class; one seven cells off,
    /// another class and a tree do not count.
    #[test]
    fn a_deposit_counts_with_its_cluster() {
        let mut objects = MapObjects::default();
        for (id, kind, x, amount) in [
            (1, 0x104, 10, 100),
            (2, 0x105, 16, 50),
            (3, 0x104, 22, 7),
            (4, 0x104, 29, 1000),
            (5, 0x602, 11, 30),
            (6, 0x205, 12, 9),
        ] {
            objects.resources.insert(
                id,
                ResourceObject::placed(kind, Cell::new(x, 10), 0, amount),
            );
        }
        assert_eq!(objects.cluster_amount(1), Some(157));
        assert_eq!(objects.cluster_amount(3), Some(157));
        assert_eq!(objects.cluster_amount(4), Some(1000));
        assert_eq!(objects.cluster_amount(5), Some(30));
        assert_eq!(objects.cluster_amount(6), None);
        assert_eq!(objects.cluster_amount(9), None);
    }

    #[test]
    fn resource_kinds_by_type_range() {
        assert_eq!(Resource::of_type(0x205), Some(Resource::Tree));
        assert_eq!(Resource::of_type(0x104), Some(Resource::Stone));
        assert_eq!(Resource::of_type(0x602), Some(Resource::Iron));
        assert_eq!(Resource::of_type(0x303), None);
        assert_eq!(Resource::of_type(0x83), None, "berries are no RTS chain");
        assert_eq!(Resource::Tree.carried(), good::LOG);
        assert_eq!(Deposit::of_type(0x83), Some(Deposit::BerryBush));
        assert_eq!(Deposit::of_type(0x606).map(Deposit::class), Some(7));
        assert_eq!(Deposit::of_type(0x301), None);
    }

    #[test]
    fn a_mod_monument_kind_is_above_every_loader_range_and_the_old_ones_still_place() {
        // FACTION-01-6: no 0x1D loader range reaches the mod's kinds.
        for kind in MOD_MONUMENT_KINDS {
            assert!(special_kind(kind) && !placed_type(kind), "{kind:#x}");
        }
        assert!(
            *MOD_MONUMENT_KINDS.start() > 3292,
            "above sql_object.lua's last row"
        );
        assert!(
            special_kind(0x400),
            "a mod made with the old range still places"
        );
    }

    #[test]
    fn the_human_monument_is_race_one() {
        assert_eq!(monument_race(0x303), Some(1));
        assert_eq!(monument_race(0x301), None);
    }

    #[test]
    fn regrowth_adds_one_percent_every_600_steps_with_the_fraction() {
        let mut m = MapObjects::default();
        let mut stone = ResourceObject::placed(0x106, Cell::new(1, 1), 0, 400);
        stone.amount = 368;
        m.resources.insert(1, stone);
        let mut berry = ResourceObject::placed(0x81, Cell::new(2, 2), 0, 40);
        berry.amount = 0;
        m.resources.insert(2, berry);
        m.resources
            .insert(3, ResourceObject::placed(0x205, Cell::new(3, 3), 0, 80));
        let ran: usize = (0..1200).filter(|_| m.regrowth_step()).count();
        assert_eq!(ran, 2);
        assert_eq!(m.resources[&1].amount, 376);
        assert_eq!(m.resources[&1].regrowth, Some(0));
        // 40 << 16 / 100 = 26214 a period: 0 + 0 then 0 + 0 (52428 < 65536).
        assert_eq!(m.resources[&2].amount, 0);
        assert_eq!(m.resources[&2].regrowth, Some(52428));
        assert_eq!(m.resources[&3].regrowth, None, "trees are not in the map");
        // The fraction carries over: the third period gives 1.
        (0..600).for_each(|_| {
            m.regrowth_step();
        });
        assert_eq!(m.resources[&2].amount, 1);
    }

    #[test]
    fn the_allocator_takes_the_first_free_id_after_the_last() {
        let mut m = MapObjects::default();
        m.used.extend([1, 2, 3, 5]);
        m.last_id = 3;
        assert_eq!(m.allocate(), Some(4));
        assert_eq!(m.allocate(), Some(6));
        m.last_id = OBJECT_SLOTS - 1;
        m.used.remove(&2);
        assert_eq!(m.next_free_id(), Some(2));
    }

    #[test]
    fn a_growing_tree_s_amount_follows_its_size() {
        assert_eq!(MapObjects::growing_amount(80, 1), 10);
        assert_eq!(MapObjects::growing_amount(80, 50), 40);
        assert_eq!(MapObjects::growing_amount(60, 99), 60);
        assert_eq!(MapObjects::growing_amount(200, 33), 70);
    }

    /// A tree below cutting size (30) or with no take left (amount < 10) is neither chosen by the
    /// wood search (0x006EF320) nor takes a cut-tree order (0x006F8AFF); other deposits always do.
    #[test]
    fn a_tree_is_wood_only_from_cutting_size_and_with_a_take() {
        let mut tree = ResourceObject::placed(0x200, Cell::new(5, 5), 0, 100);
        tree.size = 29;
        assert!(!tree.big_enough());
        assert!(!tree.takes_gather_order());
        tree.size = 30;
        assert!(tree.big_enough());
        assert!(tree.takes_gather_order());
        tree.amount = 9;
        assert!(tree.big_enough(), "the search still sees it");
        assert!(
            !tree.takes_gather_order(),
            "no take left: the order is refused"
        );
        let stone = ResourceObject::placed(0x100, Cell::new(5, 5), 0, 1);
        assert!(
            stone.big_enough() && stone.takes_gather_order(),
            "not a tree"
        );
    }
}
