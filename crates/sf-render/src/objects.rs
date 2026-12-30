// SPDX-License-Identifier: GPL-3.0-or-later
//! Map objects and buildings: what the map places, which meshes draw it, and where (RENDER-01-01,
//! RENDER-01-02).
//!
//! # From a placement to meshes
//!
//! The map places world objects (chunk `0x1D`), portals (`0x23`, object `0x30A`), special objects
//! (`0x1E`: bindstone and monuments), resource objects (`0x14`) and buildings (`0x0B`), in that
//! order (MAP-01-06 step 5). An object's type is a chunk-2050 `ObjectID`; the engine's nature
//! library (`object/object_nature_init.lua`) registers one drawable per `ObjectID` from
//! `script/sql_object.lua`: `mesh = { <mesh>, ... }` (one element per name, `""` and `<...>`
//! skipped, a name containing `decal` drawn as a ground decal; the row's `scale` is not read). A
//! building's type is a chunk-2029 `BuildingID`, and `object_building_init.lua` registers its
//! meshes from `script/sql_building.lua`, leaving out every name containing `frame` (the
//! construction scaffold). Each mesh name is a `mesh/<name>.msb` (skinned building parts ship
//! under `skinning/b20/`).
//!
//! # Resource deposits (RENDER-01-15)
//!
//! The deposits' library rows have no mesh (`mesh = { "" }`): `object/object_resource_init.lua`
//! registers them instead, one drawable per type range and amount step: `ObjectLibrary:
//! AddObject(object, category, id, step)` for `step = 0..meshcount-1`, mesh `format(meshbase,
//! step + 1)` ([`RESOURCE_LOOKS`]). The engine picks the step from the deposit's amount when it
//! draws it (0x007E0AA0): `step = (int)(top * amount / full)`, with `top` and `full` by kind
//! (0x007E0AA0 and 0x007E1020, [`resource_step`]), and falls back to step 0 when no drawable is
//! registered for the step. A stone shrinks as it is crushed, a berry bush loses its berries.
//! Trees keep their nature drawable; a young tree (size below 100) is scaled by
//! `size * 0.009 + 0.1` (0x008B7A80, [`tree_scale`]). [`sync_resources`] keeps a live scene's
//! deposits in step with the world.
//!
//! # Construction (RTS-01-22)
//!
//! A building under construction (work left, `build_up > 0`) is drawn by the building draw
//! (0x0089D5D0) sunk into the ground by `(1 - f)` of its drawable's height, `f = (build_max + 1 -
//! build_up) / (build_max + 1)` (0x0089D4B0 lowers the node by `height * (1 - f)`), so it rises as
//! the builders work; and its scaffold, the library's second building object (`AddNewObject(
//! kGtCategoryBuilding, id, 1, 0)` holding the `*_frame` meshes of `sql_building.lua`, looked up
//! by 0x007E0FE0 with `(2, type, 1)`), stands at full height beside it until the work is done.
//! [`add_building`] puts a placed building in as three nodes (body, ground decal, scaffold) and
//! [`construction_transform`] places the body for its progress.
//!
//! # Where
//!
//! An object stands on its anchor cell `(x, y)` at the ground height there (after the load-time
//! flattening of footprints, MAP-01-07), turned by its angle in degrees about the vertical, in
//! the same sense the footprint outline turns (`sf_game::footprint`, 0x006B8250). Mesh space is
//! game space (z up), like the figures'.

use crate::art::Art;
use crate::figure_model::FigureModel;
use crate::math::{Mat4, Vec3};
use crate::scene::{Blend, Material, Mesh, Node, NodeKind, Scene, SubMeshRange};
use crate::std_camera::{to_render, CELL_SIZE, HEIGHT_UNIT};
use crate::terrain::{ContactPatch, ContactShape};
use sf_assets::MsbDocument;
use sf_game::footprint::{special_placed, world_object_placed};
use sf_view::{Cell, DepositSnap, FootprintMask, PlacedView, TerrainView};
use std::collections::{BTreeMap, BTreeSet};

/// What a placement names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlacedKind {
    /// A chunk-2050 `ObjectID`.
    Object(u16),
    /// A chunk-2029 `BuildingID`.
    Building(u8),
}

/// One thing the map places at load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub kind: PlacedKind,
    pub cell: Cell,
    /// Degrees about the vertical.
    pub angle: u16,
    /// A scattered ground-foliage instance's own spot and size (RENDER-05-B3); `None` for what
    /// the map places on a cell's anchor.
    pub adorn: Option<Adorn>,
}

/// The three rolls of one ground-foliage instance (the adorn renderer's, 0x008754f0): each a
/// 15-bit value `0..=32767`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Adorn {
    /// Where in the cell, along x: the instance stands `u / 32767 - 0.5` cells off the cell's anchor.
    pub u: u16,
    /// The same along y.
    pub v: u16,
    /// The size: `0.9 + 0.2 * size / 32767`.
    pub size: u16,
}

fn le_u16(p: &[u8], at: usize) -> Option<u16> {
    let b = p.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
}

/// Everything the map places at load, in the loader's order (MAP-01-06 step 5): the `0x1D`
/// world objects the campaign loader accepts, the `0x23` portals, the `0x1E` special objects,
/// the `0x14` resource objects (`0x500..=0x5FF`), then the `0x0B` buildings. An object whose
/// anchor already holds one is not added (0x006C0260), as in `sf_game::footprint`.
pub fn map_placements(doc: &sf_map::MapDocument) -> Vec<Placement> {
    let mut out = Vec::new();
    let mut taken: BTreeSet<Cell> = BTreeSet::new();
    let mut object = |out: &mut Vec<Placement>, x: u16, y: u16, kind: u16, angle: u16| {
        let cell = Cell::new(x, y);
        if kind != 0 && taken.insert(cell) {
            out.push(Placement {
                kind: PlacedKind::Object(kind),
                cell,
                angle,
                adorn: None,
            });
        }
    };
    for o in &doc.views.world_objects {
        if world_object_placed(o.object_type) {
            object(&mut out, o.id_low, o.id_high, o.object_type, o.pos);
        }
    }
    for p in &doc.views.portals {
        object(&mut out, p.cell.x(), p.cell.y(), 0x30A, p.x);
    }
    for s in &doc.views.specials {
        if special_placed(s.object_id()) {
            object(&mut out, s.id_low, s.id_high, s.object_id(), s.x);
        }
    }
    // Chunk 0x14: `len / 8` records of five words each (10-byte stride).
    for chunk in doc.chunks_with(0x14) {
        let p = &chunk.payload;
        for i in 0..p.len() / 8 {
            let at = i * 10;
            let (Some(x), Some(y), Some(kind), Some(angle), Some(_)) = (
                le_u16(p, at),
                le_u16(p, at + 2),
                le_u16(p, at + 4),
                le_u16(p, at + 6),
                le_u16(p, at + 8),
            ) else {
                break;
            };
            if kind.wrapping_sub(0x500) < 0x100 {
                object(&mut out, x, y, kind, angle);
            }
        }
    }
    // Chunk 0x0B: v3 11 B, v2 10 B, v1 9 B; `{x, y, angle, u16, type u8, ...}`.
    if let Some(chunk) = doc.chunks_with(0x0B).into_iter().next() {
        let stride = match chunk.version {
            3 => 11,
            2 => 10,
            1 => 9,
            _ => 0,
        };
        if stride != 0 {
            for rec in chunk.payload.chunks_exact(stride) {
                let (Some(x), Some(y), Some(angle), Some(&kind)) =
                    (le_u16(rec, 0), le_u16(rec, 2), le_u16(rec, 4), rec.get(8))
                else {
                    continue;
                };
                out.push(Placement {
                    kind: PlacedKind::Building(kind),
                    cell: Cell::new(x, y),
                    angle,
                    adorn: None,
                });
            }
        }
    }
    out
}

/// How `object/object_resource_init.lua` registers one range of deposit types: the mesh name
/// pattern (`meshbase` with the step `1..=meshes` in `digits` digits), the point shadow's size
/// (which is also the select size, `SetSelectSize(shadow)`), the selection scaling and the effect
/// attached.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResourceLook {
    pub first: u16,
    pub last: u16,
    /// `None`: the range has no mesh (Aria springs and fish draw only their effect).
    pub mesh_base: Option<&'static str>,
    pub digits: usize,
    pub meshes: u8,
    pub shadow: f32,
    pub selection_scaling: Option<f32>,
    pub effect: Option<&'static str>,
}

/// The script's table (`resource_objects` in `object/object_resource_init.lua`, in its order;
/// the trees are "handled internally" and not in it).
pub const RESOURCE_LOOKS: [ResourceLook; 9] = [
    look(0x80, 0xFF, Some("nature_berry_"), 2, 6, 0.5, None, None),
    look(
        0x300,
        0x300,
        Some("nature_wheat_step"),
        2,
        12,
        0.0,
        None,
        None,
    ),
    look(
        0x302,
        0x302,
        Some("nature_mushroom_"),
        2,
        12,
        0.0,
        None,
        None,
    ),
    look(
        0x100,
        0x1FF,
        Some("nature_crushable_rock"),
        1,
        9,
        2.5,
        None,
        None,
    ),
    look(0x500, 0x57F, None, 0, 1, 2.5, None, Some("AriaFountain")),
    look(
        0x580,
        0x5FF,
        Some("nature_lenya_"),
        2,
        9,
        0.0,
        Some(2.0),
        Some("LeniaEffect"),
    ),
    look(0x600, 0x67F, Some("nature_iron_"), 2, 9, 2.0, None, None),
    look(
        0x680,
        0x6FF,
        Some("nature_mitthril_"),
        2,
        9,
        2.5,
        None,
        None,
    ),
    look(0x700, 0x77F, None, 0, 1, 0.0, None, Some("Fish")),
];

#[allow(clippy::too_many_arguments)]
const fn look(
    first: u16,
    last: u16,
    mesh_base: Option<&'static str>,
    digits: usize,
    meshes: u8,
    shadow: f32,
    selection_scaling: Option<f32>,
    effect: Option<&'static str>,
) -> ResourceLook {
    ResourceLook {
        first,
        last,
        mesh_base,
        digits,
        meshes,
        shadow,
        selection_scaling,
        effect,
    }
}

/// The script's registration of a deposit type, if any.
pub fn resource_look(kind: u16) -> Option<&'static ResourceLook> {
    RESOURCE_LOOKS
        .iter()
        .find(|l| (l.first..=l.last).contains(&kind))
}

/// A deposit's `(top, fraction)` of the amount rule (0x007E1020 for the fraction: the amount, or a
/// field's size, over the kind's fixed full amount): `None` for a kind the rule does not name.
fn resource_fraction(kind: u16, amount: u16, size: u8) -> Option<(f32, f32)> {
    Some(match kind {
        0x100..=0x1FF | 0x600..=0x6FF => (8.0, f32::from(amount) / 500.0),
        0x580..=0x5FF => (8.0, f32::from(amount) / 270.0),
        0x500..=0x57F => (4.0, f32::from(amount) / 3000.0),
        0x80..=0xFF => (4.0, f32::from(amount) / 100.0),
        0x700..=0x77F => (3.0, f32::from(amount) / 200.0),
        0x300 | 0x302 => (11.0, (f64::from(size) * 1.1 / 120.0) as f32),
        _ => return None,
    })
}

/// The power of a deposit's effect (`GetPower`, 0x007D1C60: the fraction 0x007E1020 itself, 1 for a
/// kind the rule does not name). The Aria spring's water level, the fish count and the Lenya glow
/// follow it (`kDrwDimPower` in `object_effect_tests.lua`'s `AriaFountain`, `Fish`, `LeniaEffect`):
/// a full spring (3000) stands at 1, a nearly empty one near 0.
pub fn resource_power(kind: u16, amount: u16, size: u8) -> f32 {
    resource_fraction(kind, amount, size).map_or(1.0, |(_, fraction)| fraction)
}

/// The amount step the engine draws a deposit with (0x007E0AA0 with the fraction 0x007E1020):
/// `(int)(top * fraction)` when the fraction is above 0, else 0. The fraction is the amount over
/// a fixed full amount by kind - 500 for stones, iron and moonsilver (top 8), 270 for Lenya (8),
/// 3000 for Aria (4), 100 for berry bushes (4), 200 for fish (3) - and for the farm fields the
/// size, `size * 1.1 / 120` (top 11). Other types have step 0.
pub fn resource_step(kind: u16, amount: u16, size: u8) -> u8 {
    let Some((top, fraction)) = resource_fraction(kind, amount, size) else {
        return 0;
    };
    if fraction > 0.0 {
        // The product is formed in the FPU's precision and truncated.
        ((f64::from(top) * f64::from(fraction)) as i64 & 0xFF) as u8
    } else {
        0
    }
}

/// The scale a tree is drawn at (0x008B7A80): `size * 0.009 + 0.1` while it grows (size below
/// 100), else 1.
pub fn tree_scale(kind: u16, size: u8) -> f32 {
    if (0x200..=0x2FF).contains(&kind) && size < 100 {
        f32::from(size) * 0.009 + 0.1
    } else {
        1.0
    }
}

/// The tree object ids of `script/sql_object.lua` whose row sets `selectionscaling`, from
/// `0x200` up: `(id, size)`. The rows after the last one set none (`sql_object.lua` stops at
/// 0x25A for the trees), so their select size stays 0 (the engine's default).
const TREE_SELECT_SIZES: [(u16, f32); 87] = [
    (0x200, 2.0),
    (0x201, 2.0),
    (0x202, 2.0),
    (0x203, 2.0),
    (0x204, 2.5),
    (0x205, 2.3),
    (0x206, 2.5),
    (0x207, 2.5),
    (0x208, 2.5),
    (0x209, 2.2),
    (0x20A, 2.0),
    (0x20B, 2.0),
    (0x20C, 2.0),
    (0x20D, 2.0),
    (0x20E, 2.0),
    (0x20F, 1.5),
    (0x210, 1.5),
    (0x211, 1.5),
    (0x212, 1.5),
    (0x213, 2.0),
    (0x214, 2.0),
    (0x215, 2.0),
    (0x216, 2.0),
    (0x217, 1.5),
    (0x218, 2.5),
    (0x219, 3.2),
    (0x21A, 4.0),
    (0x21B, 1.5),
    (0x21C, 1.5),
    (0x21D, 1.5),
    (0x21E, 1.5),
    (0x223, 1.5),
    (0x224, 1.5),
    (0x225, 1.5),
    (0x226, 1.5),
    (0x227, 1.5),
    (0x228, 2.0),
    (0x229, 2.0),
    (0x22A, 2.0),
    (0x22B, 2.0),
    (0x22C, 2.0),
    (0x22D, 1.5),
    (0x22E, 2.5),
    (0x22F, 3.2),
    (0x230, 4.0),
    (0x231, 2.0),
    (0x232, 2.0),
    (0x233, 1.0),
    (0x234, 2.0),
    (0x235, 2.5),
    (0x236, 2.5),
    (0x237, 3.0),
    (0x238, 4.0),
    (0x239, 2.0),
    (0x23A, 2.0),
    (0x23B, 2.0),
    (0x23C, 2.0),
    (0x23D, 2.0),
    (0x23E, 2.0),
    (0x23F, 2.0),
    (0x240, 2.0),
    (0x241, 2.0),
    (0x242, 2.0),
    (0x243, 2.0),
    (0x244, 2.0),
    (0x245, 2.0),
    (0x246, 2.0),
    (0x247, 2.0),
    (0x248, 2.0),
    (0x249, 2.0),
    (0x24A, 2.0),
    (0x24B, 2.0),
    (0x24C, 2.0),
    (0x24D, 2.0),
    (0x24E, 2.0),
    (0x24F, 2.0),
    (0x250, 2.0),
    (0x251, 2.0),
    (0x252, 2.0),
    (0x253, 2.0),
    (0x254, 2.0),
    (0x255, 2.0),
    (0x256, 2.0),
    (0x257, 2.0),
    (0x258, 2.0),
    (0x259, 2.0),
    (0x25A, 2.0),
];

/// The select size of an object, which is also the radius of its mouse-over/selection ring:
/// `max(1, size) * 0.5` times the effect's own scale (0x00887F30 reads it through the object's
/// virtual `+0x2C`). The sizes come from `script/sql_object.lua`'s `selectionscaling` and, for
/// the resource deposits, `object/object_resource_init.lua`'s `SetSelectSize(shadow)`.
pub fn select_size(kind: u16) -> f32 {
    match kind {
        0x301 => 4.5,         // bindstone
        0x303 => 15.0,        // human monument
        0x304 => 13.0,        // dwarf monument
        0x305 => 14.0,        // elf monument
        0x306 => 10.0,        // dark elf monument
        0x307 => 11.0,        // orc monument
        0x308 => 10.0,        // troll monument
        0x309 => 15.0,        // hero monument
        0x30A => 8.0,         // world portal
        0x80..=0xFF => 0.5,   // berry bushes
        0x300 | 0x302 => 0.0, // wheat, mushrooms
        0x100..=0x1FF => 2.5, // crushable stone
        0x500..=0x57F => 2.5, // Aria springs
        0x580..=0x5FF => 2.0, // Lenya herbs
        0x600..=0x67F => 2.0, // iron
        0x680..=0x6FF => 2.5, // moonsilver
        0x700..=0x77F => 0.0, // fish
        0x200..=0x2FF => TREE_SELECT_SIZES
            .iter()
            .find(|(id, _)| *id == kind)
            .map_or(0.0, |(_, size)| *size),
        // Every other row: chests, gates, props (`sql_object.lua`'s `selectionscaling`).
        _ => ROW_SELECT_SIZES
            .iter()
            .find(|(first, last, _)| (*first..=*last).contains(&kind))
            .map_or(0.0, |(_, _, size)| *size),
    }
}

/// The radius of the ring the original draws around a selected/hovered object: the mouse-over
/// effect is scaled by `max(1, select size) * 0.5` (0x00887F30), and its mesh is a one-unit
/// ring. For a figure the same rule uses the figure's own select size (UI-01-43).
pub fn select_ring_radius(kind: u16) -> f32 {
    select_size(kind).max(1.0) * 0.5
}

/// The figure library's `ShadowSize` table (`object/object_figure_init.lua`), in the script's
/// order: the select size of a body mesh, found by the **longest key that occurs in its name**
/// (`GetShadowSize`, which replaces an answer only for a strictly longer key). `_titan_` 2.0
/// beats `human` 1.0 for `figure_titan_human`; `hero` 1.0 is the fixed size every
/// `figure_hero_*` body (the avatar's and the rune heroes') takes; `default` 1.2 is where the
/// search starts.
pub const FIGURE_SHADOW_SIZES: [(&str, f32); 74] = [
    ("aryn_small", 1.5),
    ("basilisk", 1.6),
    ("bear", 1.4),
    ("beastman", 0.8),
    ("beetle", 1.0),
    ("blade", 1.5),
    ("boar", 1.0),
    ("boss", 2.0),
    ("boss_aryn", 3.0),
    ("boss_belial", 2.0),
    ("boss_rohan_on_saurian_undead", 2.0),
    ("boss_soulforger", 2.0),
    ("buffalo", 1.5),
    ("cattle", 1.8),
    ("darkelf", 1.2),
    ("darkelf_slave", 0.7),
    ("darkelf_swarm_bat", 0.6),
    ("deer", 1.0),
    ("default", 1.2),
    ("demon", 1.5),
    ("dragon", 2.0),
    ("dryade", 1.2),
    ("dwarf", 0.8),
    ("dwarf_swarm_ram", 0.7),
    ("elemental", 1.0),
    ("elf", 0.8),
    ("elf_swarm_pixie", 0.6),
    ("fial_darg", 1.4),
    ("gargoyle", 1.4),
    ("giant", 1.5),
    ("giantape", 1.7),
    ("ghoul", 1.4),
    ("gladiator", 1.1),
    ("goblin", 0.6),
    ("golem", 2.5),
    ("headtoucher", 1.5),
    ("hero", 1.0),
    ("human", 1.0),
    ("human_swarm_dog", 0.7),
    ("human_siege", 0.8),
    ("kithar", 1.4),
    ("manticore", 1.5),
    ("mantis", 1.9),
    ("medusa", 1.1),
    ("minotaur", 1.5),
    ("moose", 1.4),
    ("mumie", 1.0),
    ("muscleman", 1.0),
    ("ogre", 1.6),
    ("orc", 1.1),
    ("orc_swarm_wildboar", 0.7),
    ("plate_dragon", 1.0),
    ("rabbit", 0.4),
    ("reptileman", 1.7),
    ("rohen", 1.0),
    ("sabretooth", 1.4),
    ("saurian_undead", 2.0),
    ("screamer", 1.4),
    ("scorpionblade", 1.4),
    ("skeleton", 1.1),
    ("skerg", 0.7),
    ("spectre", 1.0),
    ("spider", 2.5),
    ("succubus", 1.2),
    ("tar_skerg", 0.7),
    ("toad", 1.8),
    ("treewraith", 1.8),
    ("troll", 1.8),
    ("werewolf", 1.2),
    ("wolf", 1.0),
    ("wraith", 1.0),
    ("zhuul", 1.8),
    ("zombie", 1.0),
    ("_titan_", 2.0),
];

/// The table's `default`, where `GetShadowSize` starts (`object_figure_init.lua`): the select
/// size of a body mesh no key of the table occurs in.
pub const FIGURE_SHADOW_DEFAULT: f32 = 1.2;

/// A figure body mesh's select size: `GetShadowSize(mesh)` (`object_figure_init.lua`), the
/// longest [`FIGURE_SHADOW_SIZES`] key that occurs in the mesh name, else
/// [`FIGURE_SHADOW_DEFAULT`]. The library computes it once per registered body item from its
/// **male** mesh and hands it to `SetSelectSize` (0x00872170); it is a mark size, never a body
/// scale (FIG-STAT-T9, 0x008AC3D0).
pub fn figure_shadow_size(mesh: &str) -> f32 {
    let mut found = FIGURE_SHADOW_DEFAULT;
    let mut longest = 0;
    for (key, size) in FIGURE_SHADOW_SIZES {
        // `len < strlen(i)` in the script: only a strictly longer key answers.
        if key.len() > longest && mesh.contains(key) {
            found = size;
            longest = key.len();
        }
    }
    found
}

/// A figure's drawn extent for its marks (0x008AC3D0): its select size (`+0x20`, the body
/// mesh's [`figure_shadow_size`]) times its record scale (0x007DA4B0, [`crate::live::record_scale`]).
/// Not a body scale: only the ring (`figure_select_ring_radius`) and the work/fight offset
/// (`0x007D9930`) read it (FIG-STAT-T9 rule 3).
pub fn figure_select_extent(select_size: f32, scale: f32) -> f32 {
    select_size * scale
}

/// The radius of a figure's selection ring (0x00887F30): `max(1, extent) * 0.5` world units,
/// `extent` the figure's [`figure_select_extent`]. A base titan's is 0.9 (select 2.0 x scale
/// 0.90), an upgraded one's 1.15, a human's 0.5, a hero's 0.5 (`hero` 1.0) - and a `select` of
/// 0 still gets the effect's smallest ring.
pub fn figure_select_ring_radius(extent: f32) -> f32 {
    extent.max(1.0) * 0.5
}

include!("building_select_sizes.rs");
include!("object_select_sizes.rs");

/// The select size of a building kind (`script/sql_building.lua`'s row id): what
/// `object_building_init.lua` hands to `SetSelectSize`. A kind without a row keeps the engine's
/// default 0, and the ring formula clamps it up to 1.
pub fn building_select_size(kind: u16) -> f32 {
    BUILDING_SELECT_SIZES
        .iter()
        .find(|(id, _)| *id == kind)
        .map_or(0.0, |(_, size)| *size)
}

/// The radius of the ring the original draws around a selected or hovered building: the same
/// mouse-over effect as the objects' (`0x00887F30` reads the size through the object's virtual
/// `+0x2C`), so `max(1, select size) * 0.5` (UI-01-43, round-61 item 49a).
pub fn building_select_ring_radius(kind: u16) -> f32 {
    building_select_size(kind).max(1.0) * 0.5
}

/// One registered drawable: its mesh names, in the library's order.
///
/// The `sql_object` rows also carry `scale` (100 on 1,394 rows, but 1 on 264 and 0 on 21);
/// the library's `Register` never reads it, so it is not applied.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectArt {
    pub meshes: Vec<String>,
}

/// The object and building libraries of the install (`script/sql_object.lua`,
/// `script/sql_building.lua`).
#[derive(Clone, Debug, Default)]
pub struct ObjectLibrary {
    objects: BTreeMap<u16, ObjectArt>,
    buildings: BTreeMap<u16, ObjectArt>,
    /// Every `ObjectID` of `sql_object.lua` (the resource script registers only these).
    rows: BTreeSet<u16>,
    /// The `shadow` field of every object row: the size `object_nature_init.lua` gives its point
    /// shadow element (none when 0).
    shadows: BTreeMap<u16, f32>,
    /// The object kinds whose mesh ships **state clips** (SCRIPT-02-13): the chests.
    states: BTreeMap<u16, StateClips>,
    /// The building kinds with a moving part (RENDER-01-31): their **body** stems (the row's
    /// meshes without the decal and the scaffold), one or more of which ship a same-stem
    /// `.bob` + `.bor` movie that loops.
    building_anims: BTreeMap<u16, Vec<String>>,
}

/// The state clips of one object kind: a mesh stem whose **skeleton** (the stem or a base of it)
/// ships both a `_close` and an `_open` clip (`animation/<rig>.bor`, `<rig>_close.bob`,
/// `<rig>_open.bob`). The static mesh is the close clip's **end** pose (measured: delta 0.000), so
/// a closed chest needs no work; `open` is played once, from 0 to its end, when the chest is
/// emptied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateClips {
    /// The mesh stem the kind is drawn with (a chest look: `nature_prop_treasurechest_03`).
    pub mesh: String,
    /// The stem whose skeleton and clips these are (`nature_prop_treasurechest`): the mesh's own
    /// stem or its longest prefix at `_` boundaries that ships the three files.
    pub rig: String,
    /// `animation/<rig>_open` — the lid opening, one-shot.
    pub open: String,
}

/// The state clips of a mesh stem: the skeleton/clip stem whose `.bor` and both clips ship, looked
/// up from the files (the stem first, then its prefixes at `_` boundaries), never a suffix list.
pub fn state_clips_of(art: &Art, mesh: &str) -> Option<StateClips> {
    let mut candidate = mesh;
    loop {
        // Whether the three files ship: no byte of them is read here (PERF-01-92; a map's
        // chests asked this by reading all three, once each).
        if art.exists(&format!("animation/{candidate}.bor"))
            && art.exists(&format!("animation/{candidate}_close.bob"))
            && art.exists(&format!("animation/{candidate}_open.bob"))
        {
            return Some(StateClips {
                mesh: mesh.to_string(),
                rig: candidate.to_string(),
                open: format!("{candidate}_open"),
            });
        }
        candidate = candidate.rsplit_once('_')?.0;
    }
}

/// The `mesh = { ... }` list of a library row, in order, empty names kept out.
fn mesh_list(row: &sf_lua::Value) -> Vec<String> {
    let Some(table) = row
        .as_table()
        .map(|t| t.borrow().raw_get(&sf_lua::Value::str("mesh")))
    else {
        return Vec::new();
    };
    let Some(list) = table.as_table() else {
        return Vec::new();
    };
    let mut pairs: Vec<(f64, String)> = list
        .borrow()
        .pairs()
        .into_iter()
        .filter_map(|(k, v)| {
            let i = k.as_number()?;
            let s = v.to_bytes()?;
            Some((i, String::from_utf8_lossy(&s).into_owned()))
        })
        .collect();
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    pairs.into_iter().map(|(_, s)| s).collect()
}

/// How often [`ObjectLibrary::load`] ran the two library scripts (the placement work counter
/// of the profile, placestutter20).
pub static LIBRARY_LOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl ObjectLibrary {
    /// Both libraries of the art's install, read by its first caller and copied to every later
    /// one: a map load asked four times, each running both scripts again (250-400 ms a time;
    /// PERF-01-100). A script that does not run leaves its library empty.
    pub fn load(art: &Art) -> ObjectLibrary {
        art.object_library
            .get_or_init(|| ObjectLibrary::read(art))
            .clone()
    }

    /// [`ObjectLibrary::load`]'s reading of the two scripts.
    fn read(art: &Art) -> ObjectLibrary {
        LIBRARY_LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut objects = BTreeMap::new();
        let mut rows = BTreeSet::new();
        let mut shadows = BTreeMap::new();
        for (k, v) in art
            .script_table("script/sql_object.lua")
            .unwrap_or_default()
        {
            let Some(id) = k.as_number().filter(|n| *n >= 0.0 && *n <= 65535.0) else {
                continue;
            };
            rows.insert(id as u16);
            if let Some(shadow) = v
                .as_table()
                .and_then(|t| {
                    t.borrow()
                        .raw_get(&sf_lua::Value::str("shadow"))
                        .as_number()
                })
                .filter(|s| *s > 0.0)
            {
                shadows.insert(id as u16, shadow as f32);
            }
            let meshes = mesh_list(&v);
            // The library skips a row whose first mesh is not defined (`<...>`).
            if meshes.first().is_none_or(|m| m.starts_with('<')) {
                continue;
            }
            objects.insert(id as u16, ObjectArt { meshes });
        }
        let mut buildings = BTreeMap::new();
        for (k, v) in art
            .script_table("script/sql_building.lua")
            .unwrap_or_default()
        {
            let Some(id) = k.as_number().filter(|n| *n >= 0.0 && *n <= 65535.0) else {
                continue;
            };
            let meshes = mesh_list(&v);
            if meshes.is_empty() {
                continue;
            }
            buildings.insert(id as u16, ObjectArt { meshes });
        }
        // The state objects (SCRIPT-02-13): a mesh stem whose own skeleton and both state clips
        // ship. The engine's marker is table 2050 `Flags` bit 0x80 (0x0066CBB0); the files are what
        // makes a clip playable, and exactly the 73 chest types carry both.
        let mut states = BTreeMap::new();
        for (&id, art_row) in &objects {
            for mesh in &art_row.meshes {
                if let Some(clips) = state_clips_of(art, mesh) {
                    states.insert(id, clips);
                    break;
                }
            }
        }
        // The buildings with a moving part (RENDER-01-31): `object_building_init.lua` adds a
        // movie for every body mesh that ships bones and an animation (`FindBones`/`FindAnim`),
        // looped (`kDrwPlayLooped`). The moving parts are the row's `_crane`, `_saw`, `_ramp`,
        // `_box` meshes; the decal and the `_frame` scaffold never move.
        let mut building_anims = BTreeMap::new();
        for (&id, row) in &buildings {
            let body: Vec<String> = row
                .meshes
                .iter()
                .filter(|m| !is_frame(m) && !is_decal(m))
                .cloned()
                .collect();
            let moves = body.iter().any(|m| {
                art.read(&format!("animation/{m}.bob")).is_some()
                    && art.read(&format!("animation/{m}.bor")).is_some()
            });
            if moves {
                building_anims.insert(id, body);
            }
        }
        ObjectLibrary {
            objects,
            buildings,
            rows,
            shadows,
            states,
            building_anims,
        }
    }

    /// The body stems of a building kind that has a moving part (RENDER-01-31), or `None` for a
    /// still building.
    pub fn building_anim(&self, kind: u8) -> Option<&[String]> {
        self.building_anims.get(&u16::from(kind)).map(Vec::as_slice)
    }

    /// A mod's own object rows over the shipped library's: the project folder is the mod, and
    /// the game mounts it over the base, so its row wins (`docs/MODS.md` 3a) — the drawing
    /// shows what the game draws, an overwritten row included (FACTION-01-6). A row whose first
    /// mesh is not defined is registered but draws nothing, the same rule [`ObjectLibrary::read`]
    /// applies.
    pub fn mount_object_rows(&mut self, rows: impl IntoIterator<Item = (u16, Vec<String>)>) {
        for (id, meshes) in rows {
            self.rows.insert(id);
            // The mod's row replaces the shipped one, also when it names no mesh.
            self.objects.remove(&id);
            if meshes.first().is_none_or(|m| m.starts_with('<')) {
                continue;
            }
            self.objects.insert(id, ObjectArt { meshes });
        }
    }

    /// The state clips of an object kind, if its mesh ships them (a chest's lid).
    pub fn state_clips(&self, kind: u16) -> Option<&StateClips> {
        self.states.get(&kind)
    }

    /// The size of the point shadow the engine lays under an object type, if it has one: the
    /// row's `shadow` (`object_nature_init.lua`: `ElementPointShadow` + `SetSize`), or for a
    /// deposit range the resource script's own value (`object_resource_init.lua`). RENDER-01-32.
    pub fn point_shadow(&self, kind: u16) -> Option<f32> {
        if let Some(look) = resource_look(kind) {
            return (look.shadow > 0.0).then_some(look.shadow);
        }
        self.shadows.get(&kind).copied()
    }

    /// The drawable of a deposit type at an amount step, as the resource script registers it:
    /// `None` when the type has no row in `sql_object.lua` or its range is not in
    /// [`RESOURCE_LOOKS`]; a step without a drawable falls back to step 0 (0x007E0AA0); a range
    /// without a mesh gives an empty list (its effect is not drawn here).
    pub fn resource_art(&self, kind: u16, step: u8) -> Option<ObjectArt> {
        let look = resource_look(kind)?;
        if !self.rows.contains(&kind) {
            return None;
        }
        let step = if step < look.meshes { step } else { 0 };
        let meshes = look
            .mesh_base
            .map(|base| {
                vec![format!(
                    "{base}{:0width$}",
                    u32::from(step) + 1,
                    width = look.digits
                )]
            })
            .unwrap_or_default();
        Some(ObjectArt { meshes })
    }

    /// Whether the resource script registers this type (its library row is replaced).
    pub fn is_resource(&self, kind: u16) -> bool {
        resource_look(kind).is_some() && self.rows.contains(&kind)
    }

    pub fn object(&self, id: u16) -> Option<&ObjectArt> {
        self.objects.get(&id)
    }

    /// The mesh stems a building's portrait shows (r48, ours): the moving part's body stems
    /// when the kind has one, else the row's own meshes without the decal and the scaffold -
    /// the building as it stands, not the ground plate it sits on.
    pub fn building_portrait_stems(&self, id: u8) -> Vec<String> {
        let Some(object) = self.building(id) else {
            return Vec::new();
        };
        if let Some(body) = self.building_anim(id) {
            return body.to_vec();
        }
        object
            .meshes
            .iter()
            .filter(|n| !n.contains("frame") && !n.contains("decal"))
            .cloned()
            .collect()
    }

    /// The mesh stems a selected monument's or bindstone's picture shows (UI-01-R28-monsel-3):
    /// the object row's meshes without the ground decal (0x301 `worlditem_player_monument_main`
    /// plus `..._decal`, 0x303.. `building_<race>_monument_main` plus `..._decal`; `sql_object.lua`
    /// 769 and 771..776).
    pub fn monument_portrait_stems(&self, id: u16) -> Vec<String> {
        let Some(object) = self.object(id) else {
            return Vec::new();
        };
        object
            .meshes
            .iter()
            .filter(|n| !is_decal(&n.to_ascii_lowercase()))
            .cloned()
            .collect()
    }

    pub fn building(&self, id: u8) -> Option<&ObjectArt> {
        self.buildings.get(&u16::from(id))
    }

    /// The drawable of a placement.
    pub fn art_of(&self, kind: PlacedKind) -> Option<&ObjectArt> {
        match kind {
            PlacedKind::Object(id) => self.object(id),
            PlacedKind::Building(id) => self.building(id),
        }
    }

    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    /// Every object row's id and mesh list, in id order (a tool reads them; the game asks by id).
    pub fn object_rows(&self) -> impl Iterator<Item = (u16, &ObjectArt)> {
        self.objects.iter().map(|(id, art)| (*id, art))
    }

    pub fn building_count(&self) -> usize {
        self.buildings.len()
    }
}

/// Whether a library mesh name is drawn as a ground decal.
pub(crate) fn is_decal(name: &str) -> bool {
    name.contains("decal")
}

/// Whether a placement's drawable carries a ground decal element — a mesh name containing
/// `decal`, which the engine registers as an `ElementDecal` (`object_building_init.lua`,
/// `object_nature_init.lua`). Where it exists it is the placement's ground darkening
/// (RENDER-01-29 4h): the decal lies on the terrain's own vertices and nothing else darkens
/// the ground under a building.
fn draws_ground_decal(library: &ObjectLibrary, kind: PlacedKind) -> bool {
    library
        .art_of(kind)
        .is_some_and(|art| art.meshes.iter().any(|m| is_decal(&m.to_ascii_lowercase())))
}

/// Whether a building's mesh name is part of its construction scaffold (`object_building_init.lua`
/// puts every name containing `frame` into the scaffold object).
fn is_frame(name: &str) -> bool {
    name.contains("frame")
}

/// Which elements of a building's library row a node draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BuildingPart {
    /// Everything but the scaffold (a building the map places, complete).
    Whole,
    /// The building without its ground decal and scaffold: what rises during construction.
    Body,
    /// The ground decal alone (drawn on the terrain, it does not sink).
    Decal,
    /// The scaffold (`*_frame`).
    Frame,
}

impl BuildingPart {
    fn from_step(step: u8) -> BuildingPart {
        match step {
            1 => BuildingPart::Body,
            2 => BuildingPart::Decal,
            3 => BuildingPart::Frame,
            _ => BuildingPart::Whole,
        }
    }

    fn step(self) -> u8 {
        match self {
            BuildingPart::Whole => 0,
            BuildingPart::Body => 1,
            BuildingPart::Decal => 2,
            BuildingPart::Frame => 3,
        }
    }

    /// Whether a mesh of the row belongs to this part.
    fn takes(self, name: &str) -> bool {
        match self {
            BuildingPart::Whole => !is_frame(name),
            BuildingPart::Body => !is_frame(name) && !is_decal(name),
            BuildingPart::Decal => is_decal(name) && !is_frame(name),
            BuildingPart::Frame => is_frame(name),
        }
    }
}

/// How far a decal is lifted above the ground it lies on, in world units (ours: the engine
/// projects decals onto the terrain; the lift only keeps the flat decal off the ground's own
/// depth). The depth buffer's resolution grows with the distance (a 32-bit float depth at 0.3
/// near and 3000 far resolves `d^2 / (near * 2^24)`: 2 mm at 100 units, 5 cm at 500), so a lift
/// large enough for the far view floats visibly in the near one (the owner's "the monument decal
/// hovers", B1; it was 12 cm). The ground pipeline is therefore pushed back by a depth bias
/// counted in the buffer's own resolution (`gpu::TERRAIN_DEPTH_BIAS`, RENDER-05-B1), which
/// scales with the distance by itself, and the lift stays at a centimetre.
pub(crate) const DECAL_LIFT: f32 = 0.01;

/// How far a placed object sinks into the ground, in world units (ours, M-A L8). An object's
/// base plate is authored at height 0 and the object is planted exactly on the terrain, so the
/// two surfaces are coplanar and fight wherever the depth buffer cannot resolve them: the
/// owner's flickering fences. The sink is invisible (2 cm) and takes the base under the ground.
pub(crate) const OBJECT_SINK: f32 = 0.02;

/// The most ground triangles one decal triangle is laid over (a guard against a malformed,
/// huge decal; a building's decal covers a few hundred).
const DECAL_MAX_CELLS: usize = 16_384;

/// The terrain's height in world units at a renderer-space position: the mesh's own triangles,
/// the cell's diagonal alternating with its parity (`terrain_mesh_from_height_field`). This is
/// the **drawn** ground: a map void cell (raw height 0) stands at `-VOID_DRAWN_DEPTH` here, as
/// the terrain mesh draws it, so a decal draped on it lies on the visible surface (round 45: a
/// decal over the void stood four units above the ground and drew as a floating black patch).
pub fn terrain_height_at<T: TerrainView + ?Sized>(world: &T, x: f32, z: f32) -> f32 {
    plane_height_at(
        world.size(),
        &|cx, cy| {
            // The drawn ground, not the raw height: the map's void is the sea's floor
            // (`terrain::vertex_drawn_height`, the terrain mesh's own rule).
            crate::terrain::vertex_drawn_height(world.height(Cell::new(cx, cy)))
        },
        x,
        z,
    )
}

/// The drawn ground of a height grid at a renderer-space `(x, z)`: [`terrain_height_at`] for the
/// callers that hold the grid the camera and figures read, not the terrain.
pub fn grid_height_at(heights: &crate::std_camera::HeightGrid, x: f32, z: f32) -> f32 {
    plane_height_at(
        heights.size(),
        &|cx, cy| {
            let raw = heights.raw(i32::from(cx), i32::from(cy)).unwrap_or(0);
            crate::terrain::vertex_drawn_height(raw)
        },
        x,
        z,
    )
}

/// The drawn ground at a renderer-space `(x, z)` over a `side` x `side` grid whose corner heights
/// `corner` gives: the cell's two triangles, the diagonal alternating with the cell's parity (the
/// terrain mesh's own rule). The editor lays its live-placed decals with this.
pub fn plane_height_at(side: u16, corner: &dyn Fn(u16, u16) -> f32, x: f32, z: f32) -> f32 {
    if side == 0 {
        return 0.0;
    }
    let max = f32::from(side - 1);
    let (gx, gy) = (
        (x / CELL_SIZE).clamp(0.0, max),
        (z / CELL_SIZE).clamp(0.0, max),
    );
    let (x0, y0) = (
        gx.floor().min(max - 1.0).max(0.0),
        gy.floor().min(max - 1.0).max(0.0),
    );
    let (fx, fy) = (gx - x0, gy - y0);
    let h = |dx: f32, dy: f32| {
        let cell = Cell::new(
            (x0 + dx).min(max).max(0.0) as u16,
            (y0 + dy).min(max).max(0.0) as u16,
        );
        corner(cell.x, cell.y)
    };

    let corners = (h(0.0, 0.0), h(0.0, 1.0), h(1.0, 1.0), h(1.0, 0.0));
    cell_plane_height((x0 as u32 + y0 as u32).is_multiple_of(2), fx, fy, corners)
}

/// The height inside one cell at `(fx, fy)` of its corners `(a, b, c, d)` = (0,0), (0,1), (1,1),
/// (1,0), on the triangle the cell's diagonal puts the point in.
fn cell_plane_height(even: bool, fx: f32, fy: f32, (ha, hb, hc, hd): (f32, f32, f32, f32)) -> f32 {
    if even {
        // Diagonal a-c: the lower-right half has `fx >= fy`.
        if fx >= fy {
            ha + (hd - ha) * fx + (hc - hd) * fy
        } else {
            ha + (hc - hb) * fx + (hb - ha) * fy
        }
    } else if fx + fy <= 1.0 {
        // Diagonal b-d.
        ha + (hd - ha) * fx + (hb - ha) * fy
    } else {
        hc + (hb - hc) * (1.0 - fx) + (hd - hc) * (1.0 - fy)
    }
}

/// A decal corner in world space: position, normal, uv.
type DecalCorner = (Vec3, Vec3, [f32; 2]);

/// The drawn ground height at a renderer-space `(x, z)` a decal is laid on: the map's terrain
/// ([`terrain_height_at`]) or, for a model shown on its own, a flat ground at zero.
type GroundHeight<'a> = &'a dyn Fn(f32, f32) -> f32;

/// The ground's triangles under a renderer-space `(x, z)` rectangle, as `(x, z)` corner triples:
/// two per cell of the [`CELL_SIZE`] grid, the diagonal alternating with the cell's parity (the
/// terrain mesh's own rule, `terrain::grid_quad_indices`).
fn ground_triangles(min: (f32, f32), max: (f32, f32)) -> Vec<[(f32, f32); 3]> {
    let cells = |lo: f32, hi: f32| {
        let (a, b) = ((lo / CELL_SIZE).floor(), (hi / CELL_SIZE).floor());
        (a as i64, b as i64)
    };
    let ((x0, x1), (z0, z1)) = (cells(min.0, max.0), cells(min.1, max.1));
    let count = (x1 - x0 + 1).max(0).saturating_mul((z1 - z0 + 1).max(0));
    if count <= 0 || count as usize > DECAL_MAX_CELLS {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(count as usize * 2);
    for cz in z0..=z1 {
        for cx in x0..=x1 {
            let at =
                |dx: i64, dz: i64| ((cx + dx) as f32 * CELL_SIZE, (cz + dz) as f32 * CELL_SIZE);
            let (a, b, c, d) = (at(0, 0), at(0, 1), at(1, 1), at(1, 0));
            if (cx + cz).rem_euclid(2) == 0 {
                out.push([a, b, c]);
                out.push([a, c, d]);
            } else {
                out.push([a, b, d]);
                out.push([b, c, d]);
            }
        }
    }
    out
}

/// `polygon` (in the `(x, z)` plane) cut down to the inside of the triangle `tri` (either
/// winding): the part of the polygon over that one ground triangle.
fn clip_to_triangle(polygon: Vec<(f32, f32)>, tri: &[(f32, f32); 3]) -> Vec<(f32, f32)> {
    let cross = |o: (f32, f32), a: (f32, f32), p: (f32, f32)| {
        (a.0 - o.0) * (p.1 - o.1) - (a.1 - o.1) * (p.0 - o.0)
    };
    let [t0, t1, t2] = *tri;
    let sense = cross(t0, t1, t2).signum();
    let mut poly = polygon;
    for (o, a) in [(t0, t1), (t1, t2), (t2, t0)] {
        let side = |p: (f32, f32)| cross(o, a, p) * sense;
        let mut next = Vec::with_capacity(poly.len() + 2);
        let edges = poly.iter().zip(poly.iter().cycle().skip(1));
        for (&p, &q) in edges {
            let (sp, sq) = (side(p), side(q));
            if sp >= 0.0 {
                next.push(p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                let t = sp / (sp - sq);
                next.push((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t));
            }
        }
        poly = next;
        if poly.len() < 3 {
            return Vec::new();
        }
    }
    poly
}

/// A convex renderer-space `(x, z)` polygon cut along the ground's cell edges and diagonals: the
/// convex pieces, each inside one ground triangle ([`ground_pieces`] for a whole polygon).
pub(crate) fn ground_cut(polygon: &[(f32, f32)]) -> Vec<Vec<(f32, f32)>> {
    let min = polygon
        .iter()
        .fold((f32::MAX, f32::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
    let max = polygon
        .iter()
        .fold((f32::MIN, f32::MIN), |m, p| (m.0.max(p.0), m.1.max(p.1)));
    ground_triangles(min, max)
        .iter()
        .map(|ground| clip_to_triangle(polygon.to_vec(), ground))
        .filter(|piece| piece.len() >= 3)
        .collect()
}

/// Add a decal triangle (world space) to `mesh` (node-local through `back`), laid on the
/// ground's own triangles. The engine draws a building decal on the terrain's vertices over the
/// decal's cell rectangle (0x007B7E80 takes the ground patch from 0x008A9440 at `x / 1.4`,
/// `y / 1.4` and gives each vertex its decal uv), so it lies exactly on the drawn ground. Ours
/// cuts the triangle along every cell edge and diagonal under it: each piece lies inside one
/// ground triangle, so the ground `height` gives at its corners is that triangle's plane and the
/// decal stays [`DECAL_LIFT`] above the ground everywhere, not only at its corners (a decal
/// triangle that bridged a crease dipped under the ground and the ground showed through in
/// strips as the view moved: the owner's building-versus-surroundings flicker, r66). The uv and
/// normal are the decal triangle's own, interpolated.
fn drape_triangle(height: GroundHeight<'_>, tri: [DecalCorner; 3], back: &Mat4, mesh: &mut Mesh) {
    let flat = tri.map(|c| (c.0.x, c.0.z));
    ground_pieces(flat, |piece| {
        // The ground is continuous over the shared edges, so a corner's height is that ground
        // triangle's plane wherever on the piece's rim it lies.
        let first = mesh.vertices.len() as u32;
        for &((x, z), w) in piece {
            let normal = tri[0].1.scale(w[0]) + tri[1].1.scale(w[1]) + tri[2].1.scale(w[2]);
            let uv = [
                tri[0].2[0] * w[0] + tri[1].2[0] * w[1] + tri[2].2[0] * w[2],
                tri[0].2[1] * w[0] + tri[1].2[1] * w[1] + tri[2].2[1] * w[2],
            ];
            let y = height(x, z) + DECAL_LIFT;
            mesh.vertices.push(crate::scene::Vertex {
                position: back.transform_point(Vec3::new(x, y, z)).to_array(),
                normal: back.transform_vector(normal).to_array(),
                uv,
            });
        }
        for k in 1..piece.len() as u32 - 1 {
            mesh.indices
                .extend_from_slice(&[first, first + k, first + k + 1]);
        }
    });
}

/// Cut the flat triangle `flat` (renderer-space `(x, z)` corners) along the ground's cell edges
/// and diagonals and hand each convex piece to `piece`: its corners, each with its barycentric
/// weights in `flat`. A piece lies inside one ground triangle, so laying its corners on the drawn
/// ground lays all of it there.
pub(crate) fn ground_pieces(
    flat: [(f32, f32); 3],
    mut piece: impl FnMut(&[((f32, f32), [f32; 3])]),
) {
    let area = (flat[1].0 - flat[0].0) * (flat[2].1 - flat[0].1)
        - (flat[1].1 - flat[0].1) * (flat[2].0 - flat[0].0);
    if area.abs() < 1e-9 {
        return;
    }
    // Barycentric weights of a point in the decal triangle.
    let weights = |p: (f32, f32)| {
        let w1 = ((p.0 - flat[0].0) * (flat[2].1 - flat[0].1)
            - (p.1 - flat[0].1) * (flat[2].0 - flat[0].0))
            / area;
        let w2 = ((flat[1].0 - flat[0].0) * (p.1 - flat[0].1)
            - (flat[1].1 - flat[0].1) * (p.0 - flat[0].0))
            / area;
        [1.0 - w1 - w2, w1, w2]
    };
    let min = flat
        .iter()
        .fold((f32::MAX, f32::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
    let max = flat
        .iter()
        .fold((f32::MIN, f32::MIN), |m, p| (m.0.max(p.0), m.1.max(p.1)));
    for ground in ground_triangles(min, max) {
        let cut = clip_to_triangle(flat.to_vec(), &ground);
        if cut.len() < 3 {
            continue;
        }
        let corners: Vec<_> = cut.into_iter().map(|p| (p, weights(p))).collect();
        piece(&corners);
    }
}

/// Mesh space (game axes, z up) to renderer space (y up), as the figures do.
fn to_render_array(a: [f32; 3]) -> [f32; 3] {
    [a[0], a[2], a[1]]
}

/// A copy of `base` with the decal `parts` (local to `transform`) draped onto the ground `height`
/// gives and appended as their own submesh ranges (RENDER-01-02). `base` is the drawable's body
/// when its decal is drawn with it, an empty mesh when the decal is a node of its own.
fn drape_parts(base: &Mesh, parts: &[Mesh], height: GroundHeight<'_>, transform: &Mat4) -> Mesh {
    let mut mesh = Mesh {
        name: format!("{} draped", base.name),
        vertices: base.vertices.clone(),
        indices: base.indices.clone(),
        submeshes: base.submeshes.clone(),
        skin: None,
    };
    let back = transform.inverse_rigid();
    for part in parts {
        for sm in &part.submeshes {
            let first_index = mesh.indices.len();
            let range = sm.first_index..sm.first_index + sm.index_count;
            for &[i0, i1, i2] in part.indices.get(range).unwrap_or(&[]).as_chunks::<3>().0 {
                let corner = |i: u32| {
                    part.vertices.get(i as usize).map(|v| {
                        let p = transform.transform_point(Vec3::from_array(v.position));
                        let n = transform.transform_vector(Vec3::from_array(v.normal));
                        (p, n, v.uv)
                    })
                };
                if let (Some(a), Some(b), Some(c)) = (corner(i0), corner(i1), corner(i2)) {
                    drape_triangle(height, [a, b, c], &back, &mut mesh);
                }
            }
            let index_count = mesh.indices.len() - first_index;
            if index_count > 0 {
                mesh.submeshes.push(SubMeshRange {
                    first_index,
                    index_count,
                    material: sm.material,
                });
            }
        }
    }
    mesh
}

/// Lay the draped vertices of `mesh` on the ground again, over the world rectangle `area`
/// (`min_x, min_z, max_x, max_z`, renderer units) where the ground moved. Which pieces a decal
/// was cut into depends only on x and z (the cells it crosses), so only the heights change.
/// Returns the first changed vertex and the vertices from it to the last changed one.
pub(crate) fn redrape(
    mesh: &mut Mesh,
    decal: &crate::scene::DrapedDecal,
    area: [f32; 4],
    height: &dyn Fn(f32, f32) -> f32,
) -> Option<(usize, Vec<crate::scene::Vertex>)> {
    let back = decal.transform.inverse_rigid();
    let mut span: Option<(usize, usize)> = None;
    for (i, v) in mesh
        .vertices
        .iter_mut()
        .enumerate()
        .skip(decal.first_vertex)
    {
        let mut p = decal
            .transform
            .transform_point(Vec3::from_array(v.position));
        if p.x < area[0] || p.z < area[1] || p.x > area[2] || p.z > area[3] {
            continue;
        }
        let y = height(p.x, p.z) + DECAL_LIFT;
        if (p.y - y).abs() < 1e-4 {
            continue;
        }
        p.y = y;
        v.position = back.transform_point(p).to_array();
        span = Some(span.map_or((i, i), |(lo, _)| (lo, i)));
    }
    let (lo, hi) = span?;
    Some((lo, mesh.vertices.get(lo..=hi)?.to_vec()))
}

/// A flat decal mesh (local to `transform`, as [`drawable_of`] builds it) draped onto the ground
/// `height` gives: the mesh of one placement, as a map's own scene lays it (RENDER-01-02). The
/// editor uses it for objects placed live, so they lie on a slope like a rebuilt scene's.
pub fn drape_decal(decal: &Mesh, transform: &Mat4, height: &dyn Fn(f32, f32) -> f32) -> Mesh {
    let empty = Mesh {
        name: String::new(),
        vertices: Vec::new(),
        indices: Vec::new(),
        submeshes: Vec::new(),
        skin: None,
    };
    drape_decal_onto(&empty, decal, height, transform)
}

/// [`drape_decal`] appended to a copy of `body`: one mesh holding the body and its draped decal,
/// as a map's own scene draws a placement (`DrawableCache::with_draped_decals`: the decal is a
/// submesh range of the body's mesh, in the same node).
pub fn drape_decal_onto(
    body: &Mesh,
    decal: &Mesh,
    height: &dyn Fn(f32, f32) -> f32,
    transform: &Mat4,
) -> Mesh {
    drape_parts(body, std::slice::from_ref(decal), height, transform)
}

/// Textures loaded once per scene, by name.
#[derive(Default)]
pub(crate) struct TextureCache {
    by_name: BTreeMap<String, Option<usize>>,
    /// The black-sheet verdicts of the textures (RENDER-01-07, `crate::black_sheet`).
    pub(crate) sheets: crate::black_sheet::BlackSheets,
}

impl TextureCache {
    /// The scene texture of `name`, loading it on first use.
    pub(crate) fn get(&mut self, art: &Art, scene: &mut Scene, name: &str) -> Option<usize> {
        if let Some(found) = self.by_name.get(name) {
            return *found;
        }
        let loaded = art.texture(name).map(|mut t| {
            // The texel verdicts are taken while the texels are in hand (PERF-01-RAM): the
            // walk, sheet and black-sheet rules read them after the pixels are gone. A streamed
            // texture already carries the verdicts its file gave it.
            if t.verdicts.is_none() {
                t.verdicts = t.verdicts();
            }
            scene.textures.push(t);
            scene.textures.len() - 1
        });
        self.by_name.insert(name.to_string(), loaded);
        loaded
    }

    /// The generated normal map of the texture `name` (ours, RENDER-01-90), when the
    /// normal-map setting is on and the HD tier holds `<stem>_n.ktx2`. Keyed `<name>_n`, so a
    /// kind's map is uploaded once like its colour. A streamed texture joins the scene without
    /// pixels and is filled from its file by the renderer, as every scene texture is.
    pub(crate) fn normal(&mut self, art: &Art, scene: &mut Scene, name: &str) -> Option<usize> {
        if !crate::devtweak::normal_maps_on() {
            return None;
        }
        let key = format!("{name}_n");
        if let Some(found) = self.by_name.get(&key) {
            return *found;
        }
        let loaded = art.normal_texture(name).map(|t| {
            scene.textures.push(t);
            scene.textures.len() - 1
        });
        self.by_name.insert(key, loaded);
        loaded
    }
}

/// Read one library mesh (`mesh/<name>.msb`, else `skinning/b20/<name>.msb`).
fn read_msb(art: &Art, name: &str) -> Option<std::sync::Arc<MsbDocument>> {
    let path = format!("mesh/{name}.msb");
    if art.exists(&path) {
        art.msb(&path)
    } else {
        art.msb(&format!("skinning/b20/{name}.msb"))
    }
}

/// Build the scene mesh of one drawable: every element mesh concatenated in renderer space;
/// its materials and textures go straight into the scene. `None` when no element loads.
/// `allow_hd` is off for a drawable whose mesh a clip poses (a chest with state clips): the pose
/// is a value per shipped vertex, so the shut object must be that same vertex list, or opening it
/// would swap a refined mesh for the shipped one (round 48, objectr2-r48).
#[allow(clippy::too_many_arguments)] // the cache's own inputs plus the two switches
fn build_object_mesh(
    art: &Art,
    scene: &mut Scene,
    textures: &mut TextureCache,
    label: &str,
    object: &ObjectArt,
    building: Option<BuildingPart>,
    mut decals: Option<&mut Vec<Mesh>>,
    allow_hd: bool,
    used: Option<&mut Vec<String>>,
) -> Option<usize> {
    let (mesh, refined) = build_object_parts(
        art,
        scene,
        textures,
        label,
        object,
        building,
        decals.as_deref_mut(),
        allow_hd,
        used,
    )?;
    scene.meshes.push(mesh.into());
    let index = scene.meshes.len() - 1;
    // A refined mesh also gets its shipped twin, which the frame draws beyond the HD radius
    // (ASSETS-03-11); the twin's decals are not kept (the near mesh's are). With the radius
    // unbounded (the default, ASSETS-03-12) the twin can never be drawn, so it is not built: its
    // vertex data would only sit in VRAM for nothing. A measurement run sets
    // `OPENFORCE_HD_RADIUS` and gets the twin.
    if refined && crate::hd_models::lod_radius().is_finite() {
        let mut scratch: Vec<Mesh> = Vec::new();
        let far_decals = decals.is_some().then_some(&mut scratch);
        if let Some((far, _)) = build_object_parts(
            art,
            scene,
            textures,
            &format!("{label}#shipped"),
            object,
            building,
            far_decals,
            false,
            None,
        ) {
            scene.meshes.push(far.into());
            let far_index = scene.meshes.len() - 1;
            scene.far_meshes.insert(index, far_index);
        }
    }
    Some(index)
}

/// The parts of [`build_object_mesh`], drawn from the refined meshes when `allow_hd` is set; also
/// says whether any part actually was refined.
#[allow(clippy::too_many_arguments)]
fn build_object_parts(
    art: &Art,
    scene: &mut Scene,
    textures: &mut TextureCache,
    label: &str,
    object: &ObjectArt,
    building: Option<BuildingPart>,
    mut decals: Option<&mut Vec<Mesh>>,
    allow_hd: bool,
    mut used: Option<&mut Vec<String>>,
) -> Option<(Mesh, bool)> {
    let mut refined = false;
    let empty = |name: &str| Mesh {
        name: name.to_string(),
        vertices: Vec::new(),
        indices: Vec::new(),
        submeshes: Vec::new(),
        skin: None,
    };
    let mut mesh = empty(label);
    for name in &object.meshes {
        if name.is_empty() || name.starts_with('<') || building.is_some_and(|p| !p.takes(name)) {
            continue;
        }
        let Some(doc) = read_msb(art, name) else {
            continue;
        };
        let decal = is_decal(name);
        match decals.as_deref_mut() {
            // A building's decals are kept apart: each placement drapes its own on the terrain.
            Some(list) if decal => {
                let mut part = empty(name);
                refined |= append_part(art, scene, textures, &mut part, &doc, name, 0.0, allow_hd);
                if !part.indices.is_empty() {
                    if let Some(used) = used.as_deref_mut() {
                        used.push(name.clone());
                    }
                    list.push(part);
                }
            }
            _ => {
                let lift = if decal { DECAL_LIFT } else { 0.0 };
                let before = mesh.vertices.len();
                refined |= append_part(art, scene, textures, &mut mesh, &doc, name, lift, allow_hd);
                if mesh.vertices.len() > before {
                    if let Some(used) = used.as_deref_mut() {
                        used.push(name.clone());
                    }
                }
            }
        }
    }
    if mesh.indices.is_empty() {
        return None;
    }
    Some((mesh, refined))
}

/// Append one `.msb` element to `mesh` in renderer space, lifted by `lift`; its materials and
/// textures go into the scene.
// Eight inputs, each passed once per element by the one caller pair; a struct would only relabel them.
#[allow(clippy::too_many_arguments)]
fn append_part(
    art: &Art,
    scene: &mut Scene,
    textures: &mut TextureCache,
    mesh: &mut Mesh,
    doc: &MsbDocument,
    name: &str,
    lift: f32,
    allow_hd: bool,
) -> bool {
    // `hd_models` (ASSETS-03-9): the refined mesh when it fits, else the shipped one.
    let refined = allow_hd
        .then(|| crate::hd_models::static_mesh(name, doc))
        .flatten();
    let is_refined = refined.is_some();
    let part = refined.unwrap_or_else(|| Mesh::from_msb(doc, name.to_string(), None).0);
    let base_vertex = mesh.vertices.len() as u32;
    let base_index = mesh.indices.len();
    mesh.vertices.extend(part.vertices.iter().map(|v| {
        let mut p = to_render_array(v.position);
        p[1] += lift;
        crate::scene::Vertex {
            position: p,
            normal: to_render_array(v.normal),
            uv: v.uv,
        }
    }));
    mesh.indices
        .extend(part.indices.iter().map(|i| i + base_vertex));
    let mesh_casts = crate::scene::msb_in_shadow_mask(doc);
    for (s, sm) in part.submeshes.iter().enumerate() {
        let block = doc.submeshes.get(s);
        let texture_name = block.and_then(|b| b.material_texture_name());
        let texture = texture_name
            .as_deref()
            .and_then(|t| textures.get(art, scene, t));
        // The verdict is made from the file, so a streaming build (whose scene copy has no
        // texels) can still make it (PERF-01-RAM).
        if let (Some(t), Some(name)) = (texture, texture_name.as_deref()) {
            textures.sheets.queue(t, name);
        }
        let raw = block.map_or(&[][..], |b| &b.material_raw[..]);
        let mut material =
            Material::from_block(block.and_then(|b| b.material_name()), texture, raw);
        // The engine's decal element draws alpha-blended (RENDER-01-02: the ground decal is
        // "alpha-blended, depth-writing") whatever the texture block's mode byte says — most
        // decal textures are mode 0, and read as a cut-out their soft skirt draws opaque: a
        // hard rim around every patch, and the tree decals' 2..17-alpha border texels paint a
        // square. Blended, the same texels sit at 1..7 % opacity.
        if is_decal(name) {
            material.blend = Blend::Alpha;
            // The draw order and the depth rule find a ground decal by name (`gpu::
            // ground_decal_materials`); a decal part whose texture is not named one (the swarms,
            // the dark elf food store) carries its part's name (polish12 render12).
            if !material
                .name
                .as_deref()
                .is_some_and(|n| is_decal(&n.to_ascii_lowercase()))
            {
                material.name = Some(name.to_string());
            }
        } else {
            material.cast_with_mesh(mesh_casts);
        }
        // The rule reads the texture's stored verdict (PERF-01-RAM): a streamed texture's
        // verdict comes from its file's alpha class, so no texel is read here.
        material.promote_translucent_sheet(texture.and_then(|t| scene.textures.get(t)));
        // A cut-out whose faint edge keeps a black colour (the dead trees' branch cards,
        // RENDER-01-07) would paint a black rim under the alpha test; drawn alpha-blended the rim
        // sits at its own 1..19 % opacity. The block's own depth-write flag stands.
        // A texture with no transparent texel has no faint edge: no decode to prove it. The
        // verdict is made once per texture, and for a whole map in parallel (`black_sheet`).
        let ask = (material.blend == Blend::Opaque)
            .then_some(texture)
            .flatten();
        // A placed object has no item column: its mesh name is the label, the texture the last
        // resort (RENDER-01-24).
        material.classify(0, Some(name), texture_name.as_deref());
        // The generated tangent-space normal map beside the colour (ours,
        // RENDER-01-90): only when the setting asks for it and the HD tier holds
        // `<stem>_n.ktx2`.
        if let Some(map) = texture_name
            .as_deref()
            .and_then(|t| textures.normal(art, scene, t))
        {
            material.normal_map = Some(map);
            material.normal_strength = crate::devtweak::normal_strength();
        }
        scene.materials.push(material);
        if let Some(t) = ask {
            textures.sheets.ask(scene, scene.materials.len() - 1, t);
        }
        mesh.submeshes.push(SubMeshRange {
            first_index: sm.first_index + base_index,
            index_count: sm.index_count,
            material: scene.materials.len() - 1,
        });
    }
    is_refined
}

/// The node transform of a placed object: on its anchor at the ground, turned by `angle`
/// degrees the way the footprint outline turns (counter-clockwise in game x/y).
pub fn object_transform(cell: Cell, ground: f32, angle: u16) -> Mat4 {
    let at = to_render(Vec3::new(
        f32::from(cell.x) * CELL_SIZE,
        f32::from(cell.y) * CELL_SIZE,
        ground - OBJECT_SINK,
    ));
    let (s, c) = f32::from(angle).to_radians().sin_cos();
    // Game (x, y) turns by +angle; renderer x is game x, renderer z is game y.
    Mat4([
        [c, 0.0, s, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [-s, 0.0, c, 0.0],
        [at.x, at.y, at.z, 1.0],
    ])
}

/// The node transform of a building of type `kind` on `cell`: its mesh origin is off the anchor
/// by the turned rotation centre ([`sf_game::footprint::BuildingShape::mesh_offset`],
/// RTS-01-18), so the drawn building covers its footprint.
pub fn building_transform<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    kind: u8,
    cell: Cell,
    angle: u16,
) -> Mat4 {
    let ground = f32::from(world.height(cell)) * HEIGHT_UNIT;
    let mut t = object_transform(cell, ground, angle);
    let (dx, dy) = world.building_mesh_offset(u32::from(kind), angle);
    // Renderer x is game x, renderer z is game y. (A kind without a valid footprint answers
    // (0, 0): the translation stays as it was.)
    if dx != 0.0 || dy != 0.0 {
        t.0[3][0] += dx * CELL_SIZE;
        t.0[3][2] += dy * CELL_SIZE;
    }
    t
}

/// The centre of a building's selection/hover ring and health bar, game x/y: the anchor cell plus
/// the footprint's rotation centre turned by the building's angle, in world units
/// (0x0086E740, the object-entry case: the cell's x/y, then the type's 16.16 offset record
/// turned by the object's angle; 0x0086ED90 scales the sum by 1.4). That is the point the
/// building's mesh origin stands at, so it is exactly [`building_transform`]'s translation - not
/// the middle of whatever the mesh's lowest vertices span (a ground decal in the mesh, a
/// pole at one side, a hidden or sunk body moved that around).
pub fn building_ring_centre<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    kind: u8,
    cell: Cell,
    angle: u16,
) -> [f32; 2] {
    let t = building_transform(world, kind, cell, angle);
    [t.0[3][0], t.0[3][2]]
}

/// The fraction of a building's construction done, as the building draw takes it (0x0089D5D0):
/// `(build_max + 1 - build_up) / (build_max + 1)`; 1 when no work is left.
pub fn construction_fraction(build_up: u16, build_max: u16) -> f32 {
    if build_up == 0 {
        return 1.0;
    }
    let total = f32::from(build_max) + 1.0;
    ((total - f32::from(build_up)) / total).clamp(0.0, 1.0)
}

/// A building's body node for its construction: its placed transform lowered by `(1 - fraction)`
/// of the drawable's height (0x0089D4B0).
pub fn construction_transform(base: Mat4, height: f32, fraction: f32) -> Mat4 {
    let mut t = base;
    t.0[3][1] -= height * (1.0 - fraction.clamp(0.0, 1.0));
    t
}

/// The nodes of a building placed in play (RTS-01-22).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuildingNodes {
    /// The building without decal and scaffold.
    pub body: Option<usize>,
    /// Its ground decal.
    pub decal: Option<usize>,
    /// Its scaffold, shown while it is under construction.
    pub frame: Option<usize>,
    /// The body's placed transform.
    pub base: Mat4,
    /// The body drawable's height (renderer units): how far it sinks at the start.
    pub height: f32,
}

/// The vertical extent of a scene mesh (renderer y).
fn mesh_height(scene: &Scene, mesh: usize) -> f32 {
    let Some(m) = scene.meshes.get(mesh) else {
        return 0.0;
    };
    let (lo, hi) = m.vertices.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| {
        (lo.min(v.position[1]), hi.max(v.position[1]))
    });
    if hi >= lo {
        hi - lo
    } else {
        0.0
    }
}

/// Put a building placed in play into the scene as its body, decal and scaffold nodes (each
/// only when its meshes load), all at the building's transform. The caller places the body for
/// the construction with [`construction_transform`] and hides the scaffold once it is complete.
#[allow(clippy::too_many_arguments)]
pub fn add_building<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    art: &Art,
    library: &ObjectLibrary,
    cache: &mut DrawableCache,
    kind: u8,
    cell: Cell,
    angle: u16,
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
) -> BuildingNodes {
    let base = building_transform(world, kind, cell, angle);
    let mut built = 0usize;
    // A building kind with a moving part (RENDER-01-31) draws its body from a looped model: the
    // crane/saw/ramp mesh is skinned and posed, the still parts keep their bind pose. Each
    // placement owns its mesh and pose (it plays only while that building works, 0x0089D5D0);
    // the materials and textures are uploaded once per kind and shared by every placement.
    let anim_body = library.building_anim(kind).and_then(|_| {
        let model = cache.anim_model(art, library, kind)?;
        let mut mesh = model.mesh.clone();
        mesh.vertices = model.pose(Some(crate::figure_anim::ClipKind::Idle), 0.0, 0.0);
        let shared = cache
            .anim_materials
            .get(&kind)
            .and_then(|&first| scene.mesh(first))
            .filter(|first| first.submeshes.len() == mesh.submeshes.len())
            .map(|first| {
                first
                    .submeshes
                    .iter()
                    .map(|sm| sm.material)
                    .collect::<Vec<_>>()
            });
        let mesh_index = match shared {
            Some(materials) => {
                for (sm, material) in mesh.submeshes.iter_mut().zip(materials) {
                    sm.material = material;
                }
                scene.meshes.push(mesh.into());
                scene.meshes.len() - 1
            }
            None => {
                // The kind's first placement hands the model's own materials and textures to the
                // scene; the model keeps its copy for every later placement's pose.
                let index = scene.add_model(mesh, model.materials.clone(), model.textures.clone());
                cache.anim_materials.insert(kind, index);
                index
            }
        };
        Some((mesh_index, std::sync::Arc::clone(&model)))
    });
    let mut node = |scene: &mut Scene,
                    cache: &mut DrawableCache,
                    base_transforms: &mut Vec<Mat4>,
                    part: BuildingPart,
                    label: String| {
        let key = (PlacedKind::Building(kind), part.step());
        let mesh = cache.mesh(art, library, scene, key, &mut built)?;
        scene.push_node(Node {
            mesh,
            transform: base,
            kind: NodeKind::Object,
            label,
            skinned: false,
        });
        base_transforms.push(base);
        Some(scene.nodes.len() - 1)
    };
    let at = format!("{kind} at {},{}", cell.x, cell.y);
    let body = match anim_body {
        Some((mesh, model)) => {
            scene.push_node(Node {
                mesh,
                transform: base,
                kind: NodeKind::Object,
                label: format!("building {at}"),
                skinned: true,
            });
            base_transforms.push(base);
            let body = scene.nodes.len() - 1;
            cache.building_anims.push(AnimatedObject {
                node: body,
                model,
                looped: true,
                building: Some((kind, cell)),
            });
            Some(body)
        }
        None => node(
            scene,
            cache,
            base_transforms,
            BuildingPart::Body,
            format!("building {at}"),
        ),
    };
    let decal = node(
        scene,
        cache,
        base_transforms,
        BuildingPart::Decal,
        format!("building decal {at}"),
    );
    let frame = node(
        scene,
        cache,
        base_transforms,
        BuildingPart::Frame,
        format!("building frame {at}"),
    );
    // The decal lies draped on the terrain under the building (RENDER-01-02): its own decal
    // mesh, laid on the ground at this placement. It used to be draped from the `Whole`
    // drawable's copy of the same triangles, which built the whole body a second time for them
    // (placestutter20: the placement's build, and the warm-up before it, halved). The drape
    // reads only the triangles' x/z, normals and uvs, and the `Decal` part holds exactly the
    // Whole's decal elements in the same order, so the draped mesh is the same one.
    if cache.drape {
        if let Some(n) = decal {
            if let Some(source) = scene
                .nodes
                .get(n)
                .and_then(|node| scene.meshes.get(node.mesh))
            {
                let source = source.clone();
                let empty = Mesh {
                    name: format!("building decal {at}"),
                    vertices: Vec::new(),
                    indices: Vec::new(),
                    submeshes: Vec::new(),
                    skin: None,
                };
                let draped = drape_decal_onto(
                    &empty,
                    &source,
                    &|x, z| terrain_height_at(world, x, z),
                    &base,
                );
                if !draped.indices.is_empty() {
                    scene.meshes.push(draped.into());
                    let index = scene.meshes.len() - 1;
                    scene.draped.insert(
                        index,
                        crate::scene::DrapedDecal {
                            first_vertex: 0,
                            transform: base,
                        },
                    );
                    if let Some(node) = scene.nodes.get_mut(n) {
                        node.mesh = index;
                    }
                }
            }
        }
    }
    let height = body
        .and_then(|n| scene.nodes.get(n))
        .map_or(0.0, |n| mesh_height(scene, n.mesh));
    BuildingNodes {
        body,
        decal,
        frame,
        base,
        height,
    }
}

/// What [`add_objects`] drew.
#[derive(Default)]
pub struct ObjectReport {
    /// Placements the map holds.
    pub placed: usize,
    /// Placements drawn, by kind: objects and buildings.
    pub objects_drawn: usize,
    pub buildings_drawn: usize,
    /// Placements whose library row or meshes are missing.
    pub without_art: usize,
    /// Distinct drawables (scene meshes) built.
    pub drawables: usize,
    /// Of the objects drawn, the deposits drawn with a resource drawable (RENDER-01-15).
    pub deposits_drawn: usize,
    /// Deposits the world no longer holds (used up), not drawn.
    pub deposits_gone: usize,
    /// The map objects whose mesh ships its own clip (RENDER-01-31): the scene node and the
    /// model that poses it. The caller keeps them and poses them per frame.
    pub animated: Vec<AnimatedObject>,
    /// The map objects with **state clips** (SCRIPT-02-13): the chests whose lid opens once when
    /// they are emptied. The scene keeps them and plays the open clip on the change.
    pub states: Vec<ObjectState>,
}

/// One map object whose kind ships state clips: its scene node and the clips that pose it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectState {
    pub node: usize,
    pub kind: u16,
    pub cell: Cell,
    /// The mesh stem the kind is drawn with (`StateClips::mesh`).
    pub mesh: String,
    /// The stem whose skeleton the clip poses (`StateClips::rig`).
    pub rig: String,
    /// The open clip's name (`StateClips::open`).
    pub open: String,
}

/// Whether a building's moving part plays in this state (RENDER-01-31, lane logic-r65).
///
/// The building draw (`CDrwBuildingObject` 0x0089D5D0) plays the kind's local animation
/// (`0x0089D330`) while the drawn record's flags byte (`+0xC`) has bit 2 - `WORKING`, the value
/// the worker's work start sets (0x006C85A0 with 4) and its end clears (0x006C6170), e.g. the
/// food store's worker's search and work (0x006E9EA0 / 0x006E9F90) - **and** for the object kind
/// `0xAC` (172) always, whatever its flags (`*(char *)(record + 0xA) == -0x54`). The phase of a
/// playing body is the work's own: `0x0089D330` sets the animation's time to
/// `global - x-data 0x25 / 10`, and `0x25` is the step the work started at (the store writes it
/// at the work's start, 0x006E9EA0; the sim keeps it as `BuildingData::anim_start`). A building
/// that is not working keeps its body in its bind pose - a map's own building carries no `WORKING`
/// bit at all [T-001 saves: flags 2 under construction, 3 complete].
///
/// The condition lives here so the scene build and the per-frame pose can agree on it. The app
/// passes every working building's cell with the work's age to `LiveScene`
/// (`working_cells`, `apps/openforce/src/play/rtsplay.rs`; the age is
/// `(tick - BuildingData::anim_start) / 10` s, x-data `0x25` / 10), and the per-frame pose
/// (`crates/sf-render/src/live.rs::object_anim_updates`) plays only a listed cell's body and seeds
/// its movie from that age (`seeded_since`), so a new stroke restarts it. Only the refiner
/// (carpenter/food/smelter) searches write `anim_start`; a smith, club maker, priest or breeder
/// building keeps 0 and its movie runs with the clock, as the engine's x-data does (RACE-01-39).
pub fn building_anim_plays(flags: u8, kind: u16) -> bool {
    flags & sf_view::building_flags::WORKING != 0 || kind == 0xAC
}

/// The state clips a map object of `kind` drawn at `node`/`cell` carries (SCRIPT-02-13), or `None`
/// when its kind ships none. A `ChangeObject` to another kind takes the **new** kind's clips: the
/// old chest's lid stem would otherwise stay bound to a cell that now holds another object (round
/// 48).
pub fn object_state_of(
    library: &ObjectLibrary,
    kind: u16,
    cell: Cell,
    node: usize,
) -> Option<ObjectState> {
    let clips = library.state_clips(kind)?;
    Some(ObjectState {
        node,
        kind,
        cell,
        mesh: clips.mesh.clone(),
        rig: clips.rig.clone(),
        open: clips.open.clone(),
    })
}

/// The counters and the number of animated objects: [`FigureModel`] is not `Debug`, so the report
/// prints the count rather than the models.
impl std::fmt::Debug for ObjectReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObjectReport")
            .field("placed", &self.placed)
            .field("objects_drawn", &self.objects_drawn)
            .field("buildings_drawn", &self.buildings_drawn)
            .field("without_art", &self.without_art)
            .field("drawables", &self.drawables)
            .field("deposits_drawn", &self.deposits_drawn)
            .field("deposits_gone", &self.deposits_gone)
            .field("animated", &self.animated.len())
            .finish()
    }
}

/// One map object whose mesh ships a `.bob` of its own name: the scene node the object's mesh is
/// drawn in, and the model that poses it (RENDER-01-31). A building's moving part loops its movie
/// forever; a map object's clip plays once from the moment it appears (a `ChangeObject`).
pub struct AnimatedObject {
    pub node: usize,
    /// The body's model, shared by every placement of its kind: each poses the same immutable
    /// model into its own mesh (placestutter20; posing takes `&self`).
    pub model: std::sync::Arc<FigureModel>,
    /// Loop the clip forever (a building's crane/saw, `kDrwPlayLooped`) instead of clamping it at
    /// its end (a map object's gate/wall change).
    pub looped: bool,
    /// The building kind and cell this body belongs to (`None` for a map object): the body plays
    /// only while that building is working ([`building_anim_plays`]).
    pub building: Option<(u8, Cell)>,
}

/// The drawables of one building kind built in a scene of their own, so that any thread can
/// build them ([`prepare_building`]) and the game's thread only merges them
/// ([`DrawableCache::adopt`]) (placestutter20).
pub struct PreparedBuilding {
    kind: u8,
    /// The kind. `scene` holds its meshes, materials and textures (their pixels released).
    scene: Scene,
    /// The body model of a kind with a moving part, made here so the first placement on the
    /// game's thread does not read it (placestutter20).
    anim_model: Option<std::sync::Arc<FigureModel>>,
    /// The construction drawables: body, decal and scaffold.
    meshes: BTreeMap<DrawKey, Option<usize>>,
    textures: BTreeMap<String, Option<usize>>,
    /// The plan preview's mesh; none for a kind with a moving part, whose preview is posed.
    preview: Option<usize>,
}

impl PreparedBuilding {
    pub fn kind(&self) -> u8 {
        self.kind
    }

    /// The scene these drawables were built in and its body mesh; none for a kind with a moving
    /// part.
    pub fn body(&self) -> Option<(&Scene, usize)> {
        let key = (PlacedKind::Building(self.kind), BuildingPart::Body.step());
        Some((&self.scene, (*self.meshes.get(&key)?)?))
    }
}

impl PreparedBuilding {
    /// The body model of a kind with a moving part.
    pub fn anim_model(&self) -> Option<&FigureModel> {
        self.anim_model.as_deref()
    }
}

/// Build what a plan's click and the placements of `kind` draw: the preview mesh as
/// [`add_preview_objects`] builds it and the body, decal and scaffold as [`add_building`] asks
/// for them. A kind with a moving part (RENDER-01-31) builds its body model where it is drawn;
/// it is loaded here once so that its textures are in the art's shared figure cache.
pub fn prepare_building(art: &Art, library: &ObjectLibrary, kind: u8) -> PreparedBuilding {
    let mut scene = Scene::empty();
    // No drape: none of these four drawables is draped here (a placement drapes its decal).
    let mut cache = DrawableCache::without_decals();
    let mut built = 0usize;
    let mut preview = None;
    let mut anim_model = None;
    // The body model keeps its texels: the first placement hands them to the scene.
    if library.building_anim(kind).is_some() {
        anim_model = cache.anim_model(art, library, kind);
    }
    // Everything else gives its texels up below, so it is built from the files' shapes and no
    // texture is read twice (PERF-01-110).
    art.streamed_for(|| {
        if library.building_anim(kind).is_none() {
            let key = (PlacedKind::Building(kind), BuildingPart::Whole.step());
            // The preview's black-sheet verdicts are queued and dropped, as a preview's build
            // does ([`add_objects_inner`] defers them and its callers never settle).
            cache.textures.sheets.defer();
            preview = cache.mesh(art, library, &mut scene, key, &mut built);
            cache.textures.sheets = Default::default();
            cache.meshes.remove(&key);
        }
        for part in [BuildingPart::Body, BuildingPart::Decal, BuildingPart::Frame] {
            if part == BuildingPart::Body && library.building_anim(kind).is_some() {
                continue;
            }
            let key = (PlacedKind::Building(kind), part.step());
            let _ = cache.mesh(art, library, &mut scene, key, &mut built);
        }
    });
    // The texels are not handed over: with their pixels released (the verdicts are kept) the
    // renderer's growth takes each as a placeholder and the hand-over fills it from its file in
    // per-frame slices, as the map's own streamed load does (PERF-01-RAM). Handed over whole,
    // one extension uploaded every merged texture in a single frame.
    for texture in &mut scene.textures {
        texture.release_pixels();
    }
    PreparedBuilding {
        kind,
        anim_model,
        scene,
        meshes: cache.meshes,
        textures: cache.textures.by_name,
        preview,
    }
}

/// A drawable key: the placed kind and, for a deposit, its amount step.
type DrawKey = (PlacedKind, u8);

/// The scene meshes built so far, by drawable, and the textures they use.
pub struct DrawableCache {
    textures: TextureCache,
    meshes: BTreeMap<DrawKey, Option<usize>>,
    /// Drape each building's ground decal on the terrain under it (the default); a preview that
    /// moves every frame keeps it out.
    drape: bool,
    /// The decal parts of each drawable (a building's ground decal, an object's own decal
    /// element), in renderer space (local to the placement).
    decals: BTreeMap<DrawKey, Vec<Mesh>>,
    /// The animated building bodies (RENDER-01-31), one per placement: each poses its own mesh.
    building_anims: Vec<AnimatedObject>,
    /// Per animated building kind, the scene mesh whose materials (and textures) every later
    /// placement of the kind reuses, so a kind's textures are uploaded once.
    anim_materials: BTreeMap<u8, usize>,
    /// Per animated building kind, its body model: read and parsed once, then posed by every
    /// placement (placestutter20). A placement used to read `mesh/`, `animation/` and the
    /// textures again for each of its buildings.
    anim_models: BTreeMap<u8, std::sync::Arc<FigureModel>>,
}

impl Default for DrawableCache {
    fn default() -> Self {
        DrawableCache {
            textures: TextureCache::default(),
            meshes: BTreeMap::new(),
            drape: true,
            decals: BTreeMap::new(),
            building_anims: Vec::new(),
            anim_materials: BTreeMap::new(),
            anim_models: BTreeMap::new(),
        }
    }
}

impl DrawableCache {
    /// The looped bodies this cache built, one per placement (RENDER-01-31): the caller hands
    /// them to the scene, which poses each body's own mesh.
    pub fn take_building_anims(&mut self) -> Vec<AnimatedObject> {
        std::mem::take(&mut self.building_anims)
    }

    /// A cache whose buildings carry no decal: for a mesh that is moved around afterwards (the
    /// placement preview).
    pub fn without_decals() -> DrawableCache {
        DrawableCache {
            drape: false,
            ..DrawableCache::default()
        }
    }

    /// The generated normal maps beside an **animated building body's** colour textures (ours,
    /// `RENDER-01-90`): the body is a looped [`FigureModel`] built by the figure path, so
    /// each of its materials whose scene texture has `<stem>_n.ktx2` in the HD tier gets that map, and
    /// the model's own texture list is extended for it. Off unless the setting is generated.
    fn attach_normal_maps(art: &Art, model: &mut FigureModel) {
        if !crate::devtweak::normal_maps_on() {
            return;
        }
        let (materials, textures) = (&mut model.materials, &mut model.textures);
        for material in materials.iter_mut() {
            let Some(index) = material.texture else {
                continue;
            };
            let Some(name) = textures.get(index).map(|t| t.name.clone()) else {
                continue;
            };
            let Some(map) = art.normal_texture(&name) else {
                continue;
            };
            textures.push(map);
            material.normal_map = Some(textures.len() - 1);
            material.normal_strength = crate::devtweak::normal_strength();
        }
    }

    /// The body model of a building kind with a moving part (RENDER-01-31), loaded once per kind
    /// and kept (placestutter20): every placement poses this same model into its own mesh.
    pub fn anim_model(
        &mut self,
        art: &Art,
        library: &ObjectLibrary,
        kind: u8,
    ) -> Option<std::sync::Arc<FigureModel>> {
        if let Some(model) = self.anim_models.get(&kind) {
            return Some(std::sync::Arc::clone(model));
        }
        let stems = library.building_anim(kind)?;
        let mut model = FigureModel::load_object(art, stems)?;
        DrawableCache::attach_normal_maps(art, &mut model);
        let model = std::sync::Arc::new(model);
        self.anim_models.insert(kind, std::sync::Arc::clone(&model));
        Some(model)
    }

    /// Load the body models of the animated `kinds` this cache lacks on threads of their own
    /// (PERF-01-101): a loaded save's buildings read 17 of them one after another. They
    /// are kept in kind order; the scene is built from them as before.
    pub fn load_anim_models(&mut self, art: &Art, library: &ObjectLibrary, kinds: &[u8]) {
        let mut wanted: Vec<u8> = kinds
            .iter()
            .copied()
            .filter(|k| !self.anim_models.contains_key(k) && library.building_anim(*k).is_some())
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        if wanted.len() < 2 {
            return;
        }
        let workers = crate::live::scene_build_threads().clamp(1, wanted.len());
        let per_worker = wanted.len().div_ceil(workers);
        let loaded: Vec<(u8, FigureModel)> = std::thread::scope(|scope| {
            let jobs: Vec<_> = wanted
                .chunks(per_worker.max(1))
                .map(|chunk| {
                    let art = art.clone();
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .filter_map(|&kind| {
                                let stems = library.building_anim(kind)?;
                                let mut model = FigureModel::load_object(&art, stems)?;
                                DrawableCache::attach_normal_maps(&art, &mut model);
                                Some((kind, model))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            // A thread that stopped leaves its kinds to `anim_model`, which reads them.
            jobs.into_iter()
                .filter_map(|job| job.join().ok())
                .flatten()
                .collect()
        });
        for (kind, model) in loaded {
            self.keep_anim_model(kind, std::sync::Arc::new(model));
        }
    }

    /// The body model of a kind with a moving part, when this cache has read it.
    pub fn known_anim_model(&self, kind: u8) -> Option<std::sync::Arc<FigureModel>> {
        self.anim_models.get(&kind).cloned()
    }

    /// Keep a prototype built elsewhere ([`PreparedBuilding`], the warm-up's worker).
    pub fn keep_anim_model(&mut self, kind: u8, model: std::sync::Arc<FigureModel>) {
        self.anim_models.entry(kind).or_insert(model);
    }

    /// The scene mesh of a kind's still body, once built.
    pub fn body_mesh(&self, kind: u8) -> Option<usize> {
        let key = (PlacedKind::Building(kind), BuildingPart::Body.step());
        *self.meshes.get(&key)?
    }

    /// Merge a kind prepared elsewhere ([`prepare_building`]) into `scene` and this cache:
    /// only the drawables the cache does not hold yet, with the materials they use and the
    /// textures the scene does not have by name (what the cache already built, or a click built
    /// meanwhile, is kept). No node is added. `preview` asks for the kind's preview mesh too;
    /// its index in `scene` is returned.
    pub fn adopt(
        &mut self,
        scene: &mut Scene,
        prepared: PreparedBuilding,
        preview: bool,
    ) -> Option<usize> {
        let PreparedBuilding {
            kind,
            anim_model,
            scene: from,
            meshes,
            textures,
            preview: preview_mesh,
        } = prepared;
        if let Some(model) = anim_model {
            self.keep_anim_model(kind, model);
        }
        let names: BTreeMap<usize, &String> = textures
            .iter()
            .filter_map(|(name, index)| index.map(|i| (i, name)))
            .collect();
        let far = from.far_meshes;
        let mut from_meshes: Vec<Option<std::sync::Arc<Mesh>>> =
            from.meshes.into_iter().map(Some).collect();
        let mut from_textures: Vec<Option<_>> = from.textures.into_iter().map(Some).collect();
        let mut texture_at: BTreeMap<usize, usize> = BTreeMap::new();
        let mut material_at: BTreeMap<usize, usize> = BTreeMap::new();
        let mut texture = |scene: &mut Scene, cache: &mut TextureCache, index: usize| {
            if let Some(&at) = texture_at.get(&index) {
                return Some(at);
            }
            let name = names.get(&index).copied();
            let held = name.and_then(|n| cache.by_name.get(n).copied().flatten());
            let at = match held {
                Some(at) => at,
                None => {
                    let data = from_textures.get_mut(index)?.take()?;
                    scene.textures.push(data);
                    let at = scene.textures.len() - 1;
                    if let Some(name) = name {
                        cache.by_name.insert(name.clone(), Some(at));
                    }
                    at
                }
            };
            texture_at.insert(index, at);
            Some(at)
        };
        let mut take = |scene: &mut Scene, cache: &mut TextureCache, index: usize| {
            let mesh = from_meshes.get_mut(index)?.take()?;
            let mut mesh = std::sync::Arc::unwrap_or_clone(mesh);
            for sm in &mut mesh.submeshes {
                sm.material = match material_at.get(&sm.material) {
                    Some(&at) => at,
                    None => {
                        let mut material = from.materials.get(sm.material)?.clone();
                        material.texture = material.texture.and_then(|t| texture(scene, cache, t));
                        material.second_texture = material
                            .second_texture
                            .and_then(|t| texture(scene, cache, t));
                        material.normal_map =
                            material.normal_map.and_then(|t| texture(scene, cache, t));
                        if let crate::scene::Shading::Refractive(r) = &mut material.shading {
                            r.tint_blur = r.tint_blur.and_then(|t| texture(scene, cache, t));
                        }
                        scene.materials.push(material);
                        let at = scene.materials.len() - 1;
                        material_at.insert(sm.material, at);
                        at
                    }
                };
            }
            scene.meshes.push(mesh.into());
            Some(scene.meshes.len() - 1)
        };
        let mut place = |scene: &mut Scene, cache: &mut TextureCache, index: usize| {
            let at = take(scene, cache, index)?;
            if let Some(&twin) = far.get(&index) {
                if let Some(twin) = take(scene, cache, twin) {
                    scene.far_meshes.insert(at, twin);
                }
            }
            Some(at)
        };
        for (key, index) in meshes {
            if self.meshes.contains_key(&key) {
                continue;
            }
            let at = index.and_then(|i| place(scene, &mut self.textures, i));
            self.meshes.insert(key, at);
        }
        let shown = preview_mesh
            .filter(|_| preview)
            .and_then(|i| place(scene, &mut self.textures, i));
        // The files that did not load are not asked for again.
        for (name, index) in textures.iter() {
            if index.is_none() {
                self.textures.by_name.entry(name.clone()).or_insert(None);
            }
        }
        shown
    }

    /// The mesh of a drawable placed with `transform`: the shared body plus its decal draped on
    /// the terrain (RENDER-01-02); the body's own mesh when the drawable has no decal.
    fn with_draped_decals<W: TerrainView + PlacedView + ?Sized>(
        &self,
        scene: &mut Scene,
        world: &W,
        body: usize,
        key: DrawKey,
        transform: &Mat4,
    ) -> usize {
        let Some(parts) = self.decals.get(&key) else {
            return body;
        };
        let Some(shared) = scene.meshes.get(body) else {
            return body;
        };
        let first_vertex = shared.vertices.len();
        let mesh = drape_parts(
            shared,
            parts,
            &|x, z| terrain_height_at(world, x, z),
            transform,
        );
        let draped = mesh.vertices.len() > first_vertex;
        scene.meshes.push(mesh.into());
        let index = scene.meshes.len() - 1;
        if draped {
            scene.draped.insert(
                index,
                crate::scene::DrapedDecal {
                    first_vertex,
                    transform: *transform,
                },
            );
        }
        index
    }

    /// The scene mesh of a drawable, built on first use (`None` when nothing of it loads).
    fn mesh(
        &mut self,
        art: &Art,
        library: &ObjectLibrary,
        scene: &mut Scene,
        key: DrawKey,
        built: &mut usize,
    ) -> Option<usize> {
        if let Some(found) = self.meshes.get(&key) {
            return *found;
        }
        let (kind, step) = key;
        let object = match kind {
            PlacedKind::Object(id) if library.is_resource(id) => library.resource_art(id, step),
            _ => library.art_of(kind).cloned(),
        };
        let label = match kind {
            PlacedKind::Object(id) if library.is_resource(id) => format!("object {id} step {step}"),
            PlacedKind::Object(id) => format!("object {id}"),
            PlacedKind::Building(id) => format!("building {id} part {step}"),
        };
        let part = match kind {
            PlacedKind::Building(_) => Some(BuildingPart::from_step(step)),
            PlacedKind::Object(_) => None,
        };
        let mut decals = Vec::new();
        // Every drawable's decal element is draped per placement (RENDER-01-02): a building's
        // ground decal and an object's own decal both lie on the terrain, not on the flat node
        // plane. The construction parts keep theirs apart (the decal part is draped by
        // `add_building`).
        let drape = self.drape && matches!(part, None | Some(BuildingPart::Whole));
        // A kind whose mesh a state clip poses is drawn from the mesh the pose fits: its refined
        // mesh only when that carries the skin (OBJECT-01-08), else the shipped one.
        let posed = match kind {
            PlacedKind::Object(id) => library
                .state_clips(id)
                .is_some_and(|c| !crate::hd_models::has_skin(&c.mesh)),
            PlacedKind::Building(_) => false,
        };
        let mesh = object.and_then(|o| {
            build_object_mesh(
                art,
                scene,
                &mut self.textures,
                &label,
                &o,
                part,
                drape.then_some(&mut decals),
                !posed,
                None,
            )
        });
        if !decals.is_empty() {
            self.decals.insert(key, decals);
        }
        if mesh.is_some() {
            *built += 1;
        }
        self.meshes.insert(key, mesh);
        mesh
    }
}

/// How a deposit standing on a cell is drawn: its type's step and its scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepositLook {
    pub kind: u16,
    pub step: u8,
    pub scale: f32,
}

/// The look of a world deposit (RENDER-01-15).
pub fn deposit_look(o: &sf_game::rts::ResourceObject) -> DepositLook {
    DepositLook {
        kind: o.kind,
        step: resource_step(o.kind, o.amount, o.size),
        scale: tree_scale(o.kind, o.size),
    }
}

/// A deposit kind as the object tables key it (`u16`).
fn kind16(kind: u32) -> u16 {
    u16::try_from(kind).unwrap_or(u16::MAX)
}

/// [`deposit_look`] on a deposit as the view hands it out.
fn snap_look(o: &DepositSnap) -> DepositLook {
    let kind = kind16(o.kind);
    DepositLook {
        kind,
        step: resource_step(kind, o.amount, o.size),
        scale: tree_scale(kind, o.size),
    }
}

/// One placed kind's drawable, built **exactly as the map's scene builds it** (RENDER-01-01,
/// RENDER-01-02, RTS-01-22), for a preview: the body, the ground decal draped on flat ground, a
/// building's scaffold, and the materials and textures the map gets. It is the same builder the
/// map uses ([`build_object_mesh`] through [`DrawableCache::mesh`]), so a thumbnail shows the
/// object the game draws and not a second, simpler reading of its row: the HD mesh rule, the
/// material class, the alpha blend of a decal, the block's own tiling and the library's part
/// split (body / decal / scaffold) all come from one place.
///
/// A resource deposit is shown at its full step (the map's step 0), and a kind with a moving part
/// (RENDER-01-31) is posed at the first frame of its loop.
pub struct DrawablePreview {
    /// The drawable in a scene of its own: the body and the decal at the origin, in that order.
    pub scene: Scene,
    /// The body's mesh index, `None` when no element of the row loads.
    pub body: Option<usize>,
    /// The ground decal, draped on a flat ground at `y = 0` (one centimetre up, as the map lifts
    /// it) and drawn as its own node.
    pub decal: Option<usize>,
    /// A building's construction scaffold: built (so it can be shown while a building rises) but
    /// not a node, because a finished building draws none.
    pub frame: Option<usize>,
    /// The library meshes the body and the decal drew, in the row's order; the names the row
    /// names but the install lacks are left out.
    pub parts: Vec<String>,
    /// Whether the body is a kind with a moving part (RENDER-01-31), posed at rest here.
    pub animated: bool,
}

/// The drawable of one placed kind with the install's libraries loaded here; [`drawable_of`]
/// takes a library already in hand.
pub fn drawable(art: &Art, kind: PlacedKind) -> Option<DrawablePreview> {
    let library = ObjectLibrary::load(art);
    drawable_of(art, &library, kind)
}

/// The drawable of one placed kind, built as the map builds it.
pub fn drawable_of(
    art: &Art,
    library: &ObjectLibrary,
    kind: PlacedKind,
) -> Option<DrawablePreview> {
    let object = match kind {
        PlacedKind::Object(id) if library.is_resource(id) => library.resource_art(id, 0),
        _ => library.art_of(kind).cloned(),
    }?;
    let label = match kind {
        PlacedKind::Object(id) => format!("object {id}"),
        PlacedKind::Building(id) => format!("building {id}"),
    };
    let mut scene = Scene::empty();
    let mut textures = TextureCache::default();
    let mut decals: Vec<Mesh> = Vec::new();
    let mut parts: Vec<String> = Vec::new();
    let mut animated = false;
    let mut body;
    let mut frame = None;
    match kind {
        PlacedKind::Building(id) => {
            // A kind with a moving part (RENDER-01-31) draws its body from one posed model, not
            // from its still meshes; the decal parts are draped as for any building.
            let posed = library.building_anim(id).and_then(|stems| {
                let mut model = FigureModel::load_object(art, stems)?;
                let mut mesh = model.mesh.clone();
                mesh.vertices = model.pose(Some(crate::figure_anim::ClipKind::Idle), 0.0, 0.0);
                let model_textures = std::mem::take(&mut model.textures);
                parts.extend(stems.iter().cloned());
                Some(scene.add_model(mesh, model.materials.clone(), model_textures))
            });
            let whole = build_object_parts(
                art,
                &mut scene,
                &mut textures,
                &label,
                &object,
                Some(BuildingPart::Whole),
                Some(&mut decals),
                true,
                Some(&mut parts),
            );
            body = posed;
            if body.is_some() {
                animated = true;
            } else {
                body = whole.map(|(mesh, _)| {
                    scene.meshes.push(mesh.into());
                    scene.meshes.len() - 1
                });
            }
            frame = build_object_mesh(
                art,
                &mut scene,
                &mut textures,
                &format!("{label} frame"),
                &object,
                Some(BuildingPart::Frame),
                None,
                true,
                None,
            );
        }
        PlacedKind::Object(id) => {
            // A kind whose mesh a state clip poses (a chest) is drawn from the shipped mesh, as
            // the map draws it (SCRIPT-02-13).
            let posed = library
                .state_clips(id)
                .is_some_and(|c| !crate::hd_models::has_skin(&c.mesh));
            body = build_object_mesh(
                art,
                &mut scene,
                &mut textures,
                &label,
                &object,
                None,
                Some(&mut decals),
                !posed,
                Some(&mut parts),
            );
        }
    }
    if let Some(mesh) = body {
        scene.push_node(Node {
            mesh,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Object,
            label: label.clone(),
            skinned: animated,
        });
    }
    let mut decal = None;
    if !decals.is_empty() {
        let base = Mesh {
            name: format!("{label} decal"),
            vertices: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
        };
        // The map drapes a decal on the terrain under its placement; a model shown on its own
        // has flat ground, so the decal lies at its feet.
        let draped = drape_parts(&base, &decals, &|_, _| 0.0, &Mat4::IDENTITY);
        if !draped.indices.is_empty() {
            scene.meshes.push(draped.into());
            let mesh = scene.meshes.len() - 1;
            scene.push_node(Node {
                mesh,
                transform: Mat4::IDENTITY,
                kind: NodeKind::Object,
                label: format!("{label} decal"),
                skinned: false,
            });
            decal = Some(mesh);
        }
    }
    scene.camera = crate::CameraSpec::named(
        "drawable preview",
        crate::camera::Camera::look_at(Vec3::new(0.0, 1.0, -3.0), Vec3::ZERO, Vec3::Y),
    );
    Some(DrawablePreview {
        scene,
        body,
        decal,
        frame,
        parts,
        animated,
    })
}

/// The world's deposits by cell.
fn deposits_by_cell<W: PlacedView + ?Sized>(world: &W) -> BTreeMap<Cell, (u16, DepositLook)> {
    world
        .deposits()
        .map(|o| (o.cell, (kind16(o.id), snap_look(&o))))
        .collect()
}

/// The look of a placed deposit type that the world has no entry for: when the world carries its
/// deposits it is used up (`None`); else the type's full amount from the world's catalog.
fn unlisted_look<W: PlacedView + ?Sized>(world: &W, kind: u16) -> Option<DepositLook> {
    let full = world.unlisted_deposit_amount(u32::from(kind))?;
    Some(DepositLook {
        kind,
        step: resource_step(kind, full, 100),
        scale: 1.0,
    })
}

/// Add a node per placement whose drawable loads. Returns what was drawn.
/// The contact patches of a footprint mask: one square per solid/apron cell, all sharing the
/// reach of the whole footprint's half-width. The mask's own cells are what the engine rasterised
/// (`ObjectShape::mask`), so a monument or a large ruin beds into its real outline. (A building
/// lays none: RENDER-01-29 4h.)
fn mask_contact(mask: &[(i32, i32, u8)], cell: Cell) -> Vec<ContactPatch> {
    let mut out = Vec::new();
    let (mut lo_x, mut hi_x, mut lo_z, mut hi_z) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
    for &(dx, dy, bits) in mask {
        if bits & (sf_game::footprint::mask_bits::SOLID | sf_game::footprint::mask_bits::APRON) == 0
        {
            continue;
        }
        lo_x = lo_x.min(dx);
        hi_x = hi_x.max(dx);
        lo_z = lo_z.min(dy);
        hi_z = hi_z.max(dy);
    }
    if lo_x > hi_x {
        return out;
    }
    let half = (hi_x - lo_x).max(hi_z - lo_z) as f32 * CELL_SIZE * 0.5;
    for &(dx, dy, bits) in mask {
        if bits & (sf_game::footprint::mask_bits::SOLID | sf_game::footprint::mask_bits::APRON) == 0
        {
            continue;
        }
        let (cx, cz) = cell_centre(Cell::new(
            (i32::from(cell.x) + dx).max(0) as u16,
            (i32::from(cell.y) + dy).max(0) as u16,
        ));
        out.push(ContactPatch::of(
            ContactShape::Rect {
                cx,
                cz,
                half_x: CELL_SIZE * 0.5,
                half_z: CELL_SIZE * 0.5,
            },
            half,
        ));
    }
    out
}

/// The world position of a cell's centre.
fn cell_centre(cell: Cell) -> (f32, f32) {
    (
        (f32::from(cell.x) + 0.5) * CELL_SIZE,
        (f32::from(cell.y) + 0.5) * CELL_SIZE,
    )
}

/// The contact patches of a map object whose type carries a footprint outline (a monument, a
/// bindstone, a large ruin): its rasterised outline cells, the same rule a building's footprint
/// follows. `None` when the type has no outline, so the caller keeps the model's own ground
/// extent. The owner's round-35 finding: the monument read detached from the ground — a monument
/// is an object, not a building, so it had only the disc of its model's base.
fn object_contact<W: PlacedView + ?Sized>(
    world: &W,
    kind: u16,
    cell: Cell,
    angle: u16,
) -> Option<Vec<ContactPatch>> {
    // A kind without an outline answers `None` (the world's rule, `PlacedView::footprint_of`);
    // so does a hull footprint, which lays no cell patches.
    let Some(FootprintMask::Grid(mask)) = world.footprint_of(u32::from(kind), angle) else {
        return None;
    };
    if mask.is_empty() {
        return None;
    }
    let patches = mask_contact(&mask, cell);
    (!patches.is_empty()).then_some(patches)
}

/// The ground-foliage generator's draw: a 15-bit linear-congruential step fed with the previous
/// *output* (0x008754f0: `v * 1103515245 + 12345678`, bits 16..30).
fn adorn_roll(v: u32) -> u32 {
    (v.wrapping_mul(0x41C6_4E6D).wrapping_add(12_345_678) >> 16) & 0x7FFF
}

/// The graphics option `AdornMode`'s strength (0x00875330: modes 0..=3 give 0, 50, 80 and 100,
/// capped at 127). A roll below `strength * weight` places the entry.
pub const fn adorn_strength(mode: u32) -> u32 {
    match mode {
        0 => 0,
        1 => 50,
        2 => 80,
        _ => 100,
    }
}

/// The mode a scene is built with when the settings file names none: 3, the engine's highest (the
/// installed game's `config.lua` holds `AdornMode = 3`, the original's screenshots are taken at
/// it, RENDER-05-I6). The engine's own fallback when the option is missing is 2.
pub const ADORN_MODE_DEFAULT: u32 = 3;

/// The live `AdornMode` (the settings' row, applied by `shell::apply_graphics`). The engine reads
/// the option in 0x00875330 whenever the map is generated (a change marks the whole map for
/// regeneration); ours is read when a scene is built, so a change lands on the next map.
static ADORN_MODE: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(ADORN_MODE_DEFAULT);

/// Set the live `AdornMode` (0 off, 1..=3 the engine's strengths; the engine caps the mode at 3).
pub fn set_adorn_mode(mode: u32) {
    ADORN_MODE.store(mode.min(3), std::sync::atomic::Ordering::Relaxed);
}

/// The live `AdornMode`.
pub fn adorn_mode() -> u32 {
    ADORN_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

/// [`adorn_strength`] of the live mode.
pub fn adorn_strength_now() -> u32 {
    adorn_strength(adorn_mode())
}

/// How far from the camera the engine draws ground foliage and where it starts to fade
/// (0x00875330: modes 1..=3 give max 70/80/90 and fade 55/70/81; the fade distance is kept
/// 0.01 under the max). `(fade_start, max)`.
pub const fn adorn_distances(mode: u32) -> (f32, f32) {
    match mode {
        0 => (0.0, 0.0),
        1 => (55.0, 70.0),
        2 => (70.0, 80.0),
        _ => (81.0, 90.0),
    }
}

/// How much farther the RPG (third-person) camera draws ground foliage than the engine's
/// [`adorn_distances`]: the maximum is doubled and the fade starts at 1.5 times the engine's, so the
/// fade band is wider too. **Ours** (owner 2026-12-05, RENDER-05-I6a): the engine's 81-90 units
/// popped visibly at the RPG camera's low, forward view. The top-down camera keeps the engine's.
pub const RPG_ADORN_SCALE: (f32, f32) = (1.5, 2.0);

/// Whether the live view is the RPG camera ([`set_adorn_rpg`]).
static ADORN_RPG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tell the renderer whether the live view is the RPG (third-person) camera; the game sets it
/// every frame. Off (the default) keeps the engine's distances.
pub fn set_adorn_rpg(rpg: bool) {
    ADORN_RPG.store(rpg, std::sync::atomic::Ordering::Relaxed);
}

/// The foliage distances `(fade_start, max)` at `mode`, for the RPG camera when `rpg` is set.
pub fn adorn_distances_for(mode: u32, rpg: bool) -> (f32, f32) {
    let (start, max) = adorn_distances(mode);
    if rpg {
        (start * RPG_ADORN_SCALE.0, max * RPG_ADORN_SCALE.1)
    } else {
        (start, max)
    }
}

/// [`adorn_distances`] of the live mode and view.
pub fn adorn_distances_now() -> (f32, f32) {
    adorn_distances_for(
        adorn_mode(),
        ADORN_RPG.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// The fade (0 whole, 1 gone) of a ground-foliage block `distance` from the camera at `mode`: the
/// engine's blend factor is `1 - (d^2 - fade^2) / (max^2 - fade^2)` clamped to 0..1 (0x00874C50),
/// so it is whole up to the fade distance and gone at the max, quadratic in between.
pub fn adorn_fade_at(mode: u32, distance: f32) -> f32 {
    adorn_fade_between(adorn_distances(mode), distance)
}

/// The engine's quadratic fade between `(start, max)`.
fn adorn_fade_between((start, max): (f32, f32), distance: f32) -> f32 {
    if max <= start {
        return if distance >= max { 1.0 } else { 0.0 };
    }
    ((distance * distance - start * start) / (max * max - start * start)).clamp(0.0, 1.0)
}

/// [`adorn_fade_at`] at the live mode and view ([`adorn_distances_now`]).
pub fn adorn_fade(distance: f32) -> f32 {
    adorn_fade_between(adorn_distances_now(), distance)
}

/// The map's scattered ground foliage (RENDER-05-B3, 0x008754f0 `CDrwAdorn`): the per-cell scatter
/// grid (`0x1F`, a byte at `x * 1024 + y`) is a record index into the scatter table (`0x20`), whose
/// live entries name the bush, grass, fern and flower object ids. For each cell of the grid the
/// engine seeds its generator with `block_y * 65536 + block_x + dx + dy` (the 8x8 block's origin
/// and the cell's offsets in it), draws twice, then walks the record's 30 entries: an entry with a
/// weight rolls once and is placed when the roll is below `strength * weight`; a placed entry draws
/// its x, its y and its size from the chain, which goes on from the last of them. Each cell can
/// carry several instances, one per entry that passes. The engine draws only those within 80 units
/// of the camera; here every instance is placed once.
pub fn scatter_placements(doc: &sf_map::MapDocument) -> Vec<Placement> {
    scatter_placements_at(doc, adorn_strength_now())
}

/// [`scatter_placements`] at an explicit strength (see [`adorn_strength`]).
pub fn scatter_placements_at(doc: &sf_map::MapDocument, strength: u32) -> Vec<Placement> {
    let (Some(grid), Some(table), Some(size)) = (
        doc.views.scatter_grid.as_ref(),
        doc.views.scatter_table.as_ref(),
        doc.map_size(),
    ) else {
        return Vec::new();
    };
    let size = usize::from(size);
    let mut out = Vec::new();
    for by in (0..size).step_by(8) {
        for bx in (0..size).step_by(8) {
            for dy in 0..8usize {
                for dx in 0..8usize {
                    let (x, y) = (bx + dx, by + dy);
                    // The grid's first index is the world x (`x * 1024 + y`), so `class_at`
                    // (row-major in its own first argument) takes the pair swapped.
                    let Some(class) = grid.class_at(y, x).filter(|c| *c != 0) else {
                        continue;
                    };
                    let Some(rec) = table.record_for(class) else {
                        continue;
                    };
                    let (Ok(cx), Ok(cy)) = (u16::try_from(x), u16::try_from(y)) else {
                        continue;
                    };
                    let seed = (by as u32).wrapping_mul(0x1_0000) + (bx + dx + dy) as u32;
                    let mut state = adorn_roll(adorn_roll(seed));
                    for (id, weight) in rec.ids.iter().zip(rec.weights.iter()) {
                        if *weight == 0 {
                            continue;
                        }
                        state = adorn_roll(state);
                        if state >= strength * u32::from(*weight) {
                            continue;
                        }
                        let u = adorn_roll(state);
                        let v = adorn_roll(u);
                        let size_roll = adorn_roll(v);
                        state = size_roll;
                        out.push(Placement {
                            kind: PlacedKind::Object(*id),
                            cell: Cell::new(cx, cy),
                            angle: 0,
                            adorn: Some(Adorn {
                                u: u as u16,
                                v: v as u16,
                                size: size_roll as u16,
                            }),
                        });
                    }
                }
            }
        }
    }
    out
}

/// The node transform of a scattered ground-foliage instance: off its cell's anchor by its rolls,
/// on the terrain there, at its size.
pub fn adorn_transform<W: TerrainView + ?Sized>(world: &W, cell: Cell, adorn: Adorn) -> Mat4 {
    let gx = f32::from(cell.x) + f32::from(adorn.u) / 32767.0 - 0.5;
    let gy = f32::from(cell.y) + f32::from(adorn.v) / 32767.0 - 0.5;
    let ground = terrain_height_at(world, gx * CELL_SIZE, gy * CELL_SIZE);
    let at = to_render(Vec3::new(
        gx * CELL_SIZE,
        gy * CELL_SIZE,
        ground - OBJECT_SINK,
    ));
    let s = 0.9 + 0.2 * f32::from(adorn.size) / 32767.0;
    Mat4([
        [s, 0.0, 0.0, 0.0],
        [0.0, s, 0.0, 0.0],
        [0.0, 0.0, s, 0.0],
        [at.x, at.y, at.z, 1.0],
    ])
}

pub fn add_objects<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    art: &Art,
    library: &ObjectLibrary,
    placements: &[Placement],
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
) -> ObjectReport {
    let mut cache = DrawableCache::default();
    add_objects_with(
        world,
        art,
        library,
        placements,
        scene,
        base_transforms,
        &mut cache,
    )
}

/// [`add_objects`] with a drawable cache that outlives the call (shared with
/// [`sync_resources`]).
pub fn add_objects_with<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    art: &Art,
    library: &ObjectLibrary,
    placements: &[Placement],
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
    cache: &mut DrawableCache,
) -> ObjectReport {
    let sheets = std::mem::take(&mut cache.textures.sheets);
    let report = add_objects_inner(
        world,
        art,
        library,
        placements,
        scene,
        base_transforms,
        cache,
        ContactMode::Replace,
    );
    cache.textures.sheets = sheets;
    report
}

/// [`add_objects_with`] for an object that appears **after** the map's build (a script's
/// `AddBindPoint`, a runtime bindstone): its contact patch is added to the ground's map instead
/// of replacing the map's own patches (placestutter20).
pub fn add_objects_adding_contact<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    art: &Art,
    library: &ObjectLibrary,
    placements: &[Placement],
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
    cache: &mut DrawableCache,
) -> ObjectReport {
    let sheets = std::mem::take(&mut cache.textures.sheets);
    let report = add_objects_inner(
        world,
        art,
        library,
        placements,
        scene,
        base_transforms,
        cache,
        ContactMode::Add,
    );
    cache.textures.sheets = sheets;
    report
}

/// [`add_objects_with`] for a **preview** (placestutter20): nodes the caller hides or moves,
/// which stand on no ground.
///
/// * The terrain's contact map is left alone. A build rebuilds that map whole from the
///   placements of its one call ([`add_objects_inner`]'s end), so a preview's call would
///   replace every contact patch of the map with one under the preview's anchor. The renderer
///   writes the map only when it is built, which a plan click never reached; the load-time
///   preview warm-up runs before the first upload and would have.
/// * `textures_from` lends its texture table for the call: two caches that draw into the same
///   scene share what they decode, so a texture the preview has read is not read again by the
///   placement. The lender keeps what the call added and its own black-sheet state; the
///   preview cache's own table is untouched, and its black-sheet verdicts are treated as
///   [`add_objects_with`] treats them.
#[allow(clippy::too_many_arguments)]
pub fn add_preview_objects<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    art: &Art,
    library: &ObjectLibrary,
    placements: &[Placement],
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
    cache: &mut DrawableCache,
    textures_from: &mut DrawableCache,
) -> ObjectReport {
    let sheets = std::mem::take(&mut textures_from.textures.sheets);
    let own = std::mem::replace(
        &mut cache.textures,
        std::mem::take(&mut textures_from.textures),
    );
    let report = add_objects_inner(
        world,
        art,
        library,
        placements,
        scene,
        base_transforms,
        cache,
        ContactMode::Keep,
    );
    let grown = std::mem::replace(&mut cache.textures, own);
    textures_from.textures = grown;
    textures_from.textures.sheets = sheets;
    report
}

/// [`add_objects_with`] with the black-sheet verdicts kept by the caller: the verdicts are
/// queued here and made by the caller's [`crate::black_sheet::BlackSheets::settle`] (the scene
/// build makes them after the figures, PERF-01-RAM).
#[allow(clippy::too_many_arguments)]
pub fn add_objects_with_sheets<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    art: &Art,
    library: &ObjectLibrary,
    placements: &[Placement],
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
    sheets: &mut crate::black_sheet::BlackSheets,
) -> ObjectReport {
    let mut cache = DrawableCache::default();
    cache.textures.sheets = std::mem::take(sheets);
    let report = add_objects_inner(
        world,
        art,
        library,
        placements,
        scene,
        base_transforms,
        &mut cache,
        ContactMode::Replace,
    );
    *sheets = std::mem::take(&mut cache.textures.sheets);
    report
}

#[allow(clippy::too_many_arguments)] // the cache's own inputs plus the contact mode
fn add_objects_inner<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    art: &Art,
    library: &ObjectLibrary,
    placements: &[Placement],
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
    cache: &mut DrawableCache,
    contact_mode: ContactMode,
) -> ObjectReport {
    let mut report = ObjectReport {
        placed: placements.len(),
        ..ObjectReport::default()
    };
    let deposits = deposits_by_cell(world);
    // The textures the drawables this call builds will ask for, read ahead of the loop (PERF-01,
    // perf-r44): the files are independent and the curated ones are zstd, so reading them one
    // at a time inside the loop was most of a map's build. A drawable already in the cache
    // asks for nothing.
    read_ahead_drawable_textures(art, library, placements, world, &deposits, cache);
    // The contact patches each placement beds into the ground with (RENDER-01-02x): a tree's or
    // rock's point shadow, a monument's or ruin's footprint cells. A building lays none: its own
    // decal is the ground's darkening (RENDER-01-29 4h).
    let mut contact: Vec<ContactPatch> = Vec::new();
    // The black-sheet verdicts of the map's textures are made together after the loop, over
    // the cores (PERF-01-VRAM); nothing in the loop reads a material's blend.
    cache.textures.sheets.defer();
    for p in placements {
        let look = match p.kind {
            PlacedKind::Object(id) if library.is_resource(id) || (0x200..=0x2FF).contains(&id) => {
                let look = match deposits.get(&p.cell) {
                    Some((_, l)) if l.kind == id => Some(*l),
                    _ => unlisted_look(world, id),
                };
                if look.is_none() {
                    report.deposits_gone += 1;
                    continue;
                }
                look
            }
            _ => None,
        };
        let step = look.map_or(0, |l| {
            if library.is_resource(l.kind) {
                l.step
            } else {
                0
            }
        });
        // A building kind with a moving part (RENDER-01-31) is drawn as `add_building` draws a
        // placed one: the body is a looped model shared by every placement of the kind, the decal
        // and the scaffold are nodes of their own. The generic drawable below builds the whole
        // body static, which left the cranes, saws and smelting ramps of a map's own buildings
        // standing still (round 48).
        if let PlacedKind::Building(id) = p.kind {
            if p.adorn.is_none() && library.building_anim(id).is_some() {
                let nodes = add_building(
                    world,
                    art,
                    library,
                    cache,
                    id,
                    p.cell,
                    p.angle,
                    scene,
                    base_transforms,
                );
                // A map's building stands complete: its scaffold node is hidden, as the RTS
                // placement hides it once the construction ends (`place_construction`). Drawn, it
                // put the tar-cloth frame over the finished house (round 48).
                if let Some(frame) = nodes.frame {
                    let hidden = crate::live::hidden_transform();
                    if let Some(node) = scene.nodes.get_mut(frame) {
                        node.transform = hidden;
                    }
                    if let Some(slot) = base_transforms.get_mut(frame) {
                        *slot = hidden;
                    }
                }
                report.buildings_drawn += 1;
                let built_nodes = [nodes.body, nodes.decal, nodes.frame]
                    .iter()
                    .flatten()
                    .count();
                report.drawables = report.drawables.saturating_add(built_nodes);
                // No contact patch: a building's ground darkening is its own decal (RENDER-01-29
                // 4h, `object_building_init.lua` creates no `ElementPointShadow`).
                continue;
            }
        }
        let Some(mesh) = cache.mesh(art, library, scene, (p.kind, step), &mut report.drawables)
        else {
            report.without_art += 1;
            continue;
        };
        if !world.contains(p.cell) {
            report.without_art += 1;
            continue;
        }
        let ground = f32::from(world.height(p.cell)) * HEIGHT_UNIT;
        let mut transform = match p.kind {
            PlacedKind::Building(id) => building_transform(world, id, p.cell, p.angle),
            PlacedKind::Object(_) => match p.adorn {
                Some(adorn) => adorn_transform(world, p.cell, adorn),
                None => object_transform(p.cell, ground, p.angle),
            },
        };
        if let Some(l) = look.filter(|l| l.scale != 1.0) {
            transform = transform * Mat4::from_scale(l.scale);
        }
        // The placement's contact patch (RENDER-01-02x): a point shadow is a blob at the node's
        // world position, sized by the data's `shadow` field and the node's own scale. A building
        // takes none (RENDER-01-29 4h: its decal is the ground's darkening, and
        // `object_building_init.lua` gives it no point shadow).
        let scale =
            (transform.0[0][0] * transform.0[0][0] + transform.0[0][2] * transform.0[0][2]).sqrt();
        let (cx, cz) = (transform.0[3][0], transform.0[3][2]);
        match p.kind {
            PlacedKind::Object(id) => {
                // A placement that draws a ground decal lays none: the decal lies on the terrain
                // and is the ground's darkening (RENDER-01-29 4h, the engine's own `ElementDecal`
                // of `object_nature_init.lua`). The contact patch here was our stand-in for it and
                // stacked a second, uniform darkening under the decal's own blend.
                if draws_ground_decal(library, p.kind) {
                    // The decal is the contact (a monument, an elf tree, a rock).
                } else if !crate::terrain::point_shadow_blobs() {
                    // No soft second shadow under map objects (light-r45).
                } else if let Some(patches) = object_contact(world, id, p.cell, p.angle) {
                    contact.extend(patches);
                } else if let Some(shadow) = library
                    .point_shadow(id)
                    .filter(|_| crate::terrain::point_shadow_blobs())
                {
                    let radius = (2.0 * shadow).min(7.0) * 0.5 * scale;
                    if cx.is_finite() && cz.is_finite() && radius.is_finite() && radius > 0.0 {
                        contact.push(ContactPatch::of(
                            ContactShape::Blob { cx, cz, radius },
                            radius,
                        ));
                    }
                }
            }
            // A building lays no contact patch: RENDER-01-29 4h. Its decal, drawn on the
            // terrain's own vertices, is the ground's darkening; a second, ours-only patch
            // doubled it (0.45 under the decal's own blend).
            PlacedKind::Building(_) => {}
        }
        // A drawable's decal element lies on the terrain under it, so it gets a mesh of its own
        // (draped per placement; RENDER-01-02).
        let mesh = if cache.drape {
            cache.with_draped_decals(scene, world, mesh, (p.kind, step), &transform)
        } else {
            mesh
        };
        let label = match p.kind {
            PlacedKind::Object(id) => {
                report.objects_drawn += 1;
                if look.is_some() && library.is_resource(id) {
                    report.deposits_drawn += 1;
                }
                if p.adorn.is_some() {
                    // Scattered foliage is not a map object: its label is its own, so the cell
                    // lookups of a `ChangeObject` or a spent deposit never take it for the object
                    // that stands on the same cell.
                    format!("adorn {id} at {},{}", p.cell.x, p.cell.y)
                } else {
                    object_label(id, p.cell)
                }
            }
            PlacedKind::Building(id) => {
                report.buildings_drawn += 1;
                format!("building {id} at {},{}", p.cell.x, p.cell.y)
            }
        };
        // A map *object* is a static mesh: the engine registers it as an `ElementMesh`
        // (`object_nature_init.lua`), so only a building with a same-stem `.bob`+`.bor` animates
        // and that path is [`add_building`] (OBJECT-01-01). A gate moves by its door-leaf effect,
        // never by a mesh clip.
        let node = scene.nodes.len();
        scene.push_node(Node {
            mesh,
            transform,
            kind: NodeKind::Object,
            label,
            skinned: false,
        });
        base_transforms.push(transform);
        if p.adorn.is_some() {
            // The block (8x8 cells) the generator grew it in: its centre is what the engine
            // measures the camera distance to (0x00874C50).
            let bx = f32::from(p.cell.x & !7) + 4.0;
            let by = f32::from(p.cell.y & !7) + 4.0;
            let centre = to_render(Vec3::new(bx * CELL_SIZE, by * CELL_SIZE, 0.0));
            scene.mark_adorn(node, [centre.x, centre.z]);
        }
        // The install's state objects (SCRIPT-02-13): the chests. Their static mesh is the closed
        // pose; the scene plays `<stem>_open` once when the chest is emptied.
        if p.adorn.is_none() {
            if let PlacedKind::Object(id) = p.kind {
                report
                    .states
                    .extend(object_state_of(library, id, p.cell, node));
            }
        }
    }
    // The buildings' looped bodies (RENDER-01-31): one entry per placement, each posing its own
    // mesh.
    report
        .animated
        .extend(std::mem::take(&mut cache.building_anims));
    // The verdicts stay queued: the caller settles them (the scene build, after the figures).
    // The contact map follows the placements: rebuilt whole with each scene build or extend, and
    // *added to* for an object that appears after the map's build (placestutter20: a script's
    // bindstone used to replace every patch of the ground with its own).
    if let Some(surface) = scene.terrain_surface.as_mut() {
        let fresh = crate::terrain::contact_map(surface.side, &contact);
        surface.contact = match contact_mode {
            ContactMode::Replace => fresh,
            ContactMode::Add => {
                let old = std::mem::replace(&mut surface.contact, fresh);
                let new = &surface.contact;
                if old.len() == new.len() {
                    old.iter().zip(new).map(|(a, b)| *a.max(b)).collect()
                } else {
                    new.clone()
                }
            }
            ContactMode::Keep => {
                // The ground was not part of this call: give it back as it was.
                return report;
            }
        };
    }
    report
}

/// How a build treats the ground's contact map (placestutter20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContactMode {
    /// The map's own build and a change of the map's objects: the placements are the ground's
    /// whole set.
    Replace,
    /// An object that appears after the map was built: its patch joins the ones the ground has.
    Add,
    /// A preview, which stands on no ground: the map is left alone.
    Keep,
}

/// Read the textures of the drawables `placements` name ahead of the build (PERF-01, perf-r44).
///
/// The file names a drawable's materials carry are read off the `.msb` blocks without building
/// a mesh, in the loop's own order (first use first), and only for the drawables the cache does
/// not hold yet: the build then finds every file's bytes already read. A drawable's mesh files
/// are small next to a curated HD texture (2-4 MiB of zstd each), so they stay on the build's
/// own path.
fn read_ahead_drawable_textures<W: TerrainView + PlacedView + ?Sized>(
    art: &Art,
    library: &ObjectLibrary,
    placements: &[Placement],
    world: &W,
    deposits: &BTreeMap<Cell, (u16, DepositLook)>,
    cache: &DrawableCache,
) {
    let mut seen: BTreeSet<DrawKey> = BTreeSet::new();
    let mut names: Vec<String> = Vec::new();
    for p in placements {
        // The deposit's step, decided exactly as the loop decides it below.
        let step = match p.kind {
            PlacedKind::Object(id) if library.is_resource(id) || (0x200..=0x2FF).contains(&id) => {
                let look = match deposits.get(&p.cell) {
                    Some((_, l)) if l.kind == id => Some(*l),
                    _ => unlisted_look(world, id),
                };
                look.map_or(0, |l| {
                    if library.is_resource(l.kind) {
                        l.step
                    } else {
                        0
                    }
                })
            }
            _ => 0,
        };
        let key = (p.kind, step);
        if cache.meshes.contains_key(&key) || !seen.insert(key) {
            continue;
        }
        let object = match p.kind {
            PlacedKind::Object(id) if library.is_resource(id) => library.resource_art(id, step),
            _ => library.art_of(p.kind).cloned(),
        };
        let Some(object) = object else {
            continue;
        };
        let part = match p.kind {
            PlacedKind::Building(_) => Some(BuildingPart::from_step(step)),
            PlacedKind::Object(_) => None,
        };
        for name in &object.meshes {
            if name.is_empty() || name.starts_with('<') || part.is_some_and(|p| !p.takes(name)) {
                continue;
            }
            let Some(doc) = read_msb(art, name) else {
                continue;
            };
            for block in &doc.submeshes {
                if let Some(texture) = block.material_texture_name() {
                    names.push(texture);
                }
            }
        }
    }
    art.prefetch_textures(names.clone());
    // The texel-only verdicts need each file decoded; they are the objects stage's cost, so they
    // are read ahead on the same threads (perf-r47).
    art.prefetch_verdicts(names);
}

/// The label of an object node: `object <type> at <x>,<y>` ([`parse_object_label`] reads it).
pub fn object_label(kind: u16, cell: Cell) -> String {
    format!("object {kind} at {},{}", cell.x, cell.y)
}

/// The type and cell of an object node's label.
pub fn parse_object_label(label: &str) -> Option<(u16, Cell)> {
    let rest = label.strip_prefix("object ")?;
    let (kind, at) = rest.split_once(" at ")?;
    let (x, y) = at.split_once(',')?;
    Some((
        kind.parse().ok()?,
        Cell::new(x.trim().parse().ok()?, y.trim().parse().ok()?),
    ))
}

/// The drawn scene follows a script's object change (SCRIPT-02-06): the node at `cell` is hidden
/// (`kind: None`, `RemoveObject`/`SetObject` with the delete flag) or replaced with `kind`'s
/// (`ChangeObject`, `PlaceObject`), as the object manager leaves the map. The caller rebuilds
/// the renderer for the changed nodes. `true` when a node changed.
#[allow(clippy::too_many_arguments)] // the scene, its transforms, the art, the library, the
                                     // world, the cell, the kind and the angle are the object manager's own inputs; bundling them
                                     // into a struct would only move the list.
pub fn replace_object<W: TerrainView + PlacedView + ?Sized>(
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
    art: &Art,
    library: &ObjectLibrary,
    world: &W,
    cell: Cell,
    kind: Option<u16>,
    angle: u16,
    states: &mut Vec<ObjectState>,
) -> bool {
    // Every node the cell holds now goes out, as a spent resource's node does: the node takes the
    // hidden transform (zero scale) here, its base later (see below). Round 48 (objectr2-r48): only the base's
    // [0][0] was zeroed - for an object at an angle that shears the old mesh instead of hiding it
    // (at a quarter turn it is 0 already and nothing hid), the node's own transform kept drawing
    // it, and only the first node on the cell went, so a second change of the same cell (the
    // script's output, then the table sync) left the earlier replacement standing: the gate the
    // owner saw drawn twice and turned while it opened.
    // Only the scene's node is hidden here: the new node is drawn from the renderer rebuild the
    // caller asks for, and the old one must go in that same rebuild, or the cell stands empty
    // until it comes. The caller copies the hidden transform to the base when it takes the
    // rebuild (`Game::take_scene_change`).
    let mut changed = false;
    let hidden = crate::live::hidden_transform();
    for node in scene.nodes.iter_mut() {
        if parse_object_label(&node.label).is_some_and(|(_, c)| c == cell) {
            node.transform = hidden;
            changed = true;
        }
    }
    let _ = &base_transforms;
    let Some(kind) = kind else {
        return changed;
    };
    if !world.contains(cell) {
        return changed;
    }
    let mut cache = DrawableCache::default();
    let mut built = 0usize;
    let Some(mesh) = cache.mesh(
        art,
        library,
        scene,
        (PlacedKind::Object(kind), 0),
        &mut built,
    ) else {
        return changed;
    };
    let ground = f32::from(world.height(cell)) * HEIGHT_UNIT;
    let transform = object_transform(cell, ground, angle);
    // The new map object is a static mesh, like every other one (OBJECT-01-01): its motion is the
    // script's door-leaf effect and a `SetEffect`, not a mesh clip. Its state clips (a chest's lid)
    // follow the new kind below.
    let node = scene.nodes.len();
    scene.push_node(Node {
        mesh,
        transform,
        kind: NodeKind::Object,
        label: object_label(kind, cell),
        skinned: false,
    });
    base_transforms.push(transform);
    states.extend(object_state_of(library, kind, cell, node));
    true
}

/// One deposit node of a live scene.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DepositNode {
    node: usize,
    cell: Cell,
    angle_transform: Mat4,
    shown: Option<DepositLook>,
}

/// What [`sync_resources`] keeps between calls: the deposit nodes of the scene and the drawables
/// built for them.
#[derive(Default)]
pub struct ResourceSync {
    nodes: Vec<DepositNode>,
    scanned: bool,
    cache: DrawableCache,
}

/// What one [`sync_resources`] call changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResourceChanges {
    /// Nodes now drawing another step's mesh.
    pub restepped: usize,
    /// Deposits used up since, their nodes hidden.
    pub hidden: usize,
    /// Nodes added for deposits that came into the world (a tree grown back).
    pub added: usize,
    /// Nodes whose scale changed (a growing tree).
    pub rescaled: usize,
}

impl ResourceChanges {
    /// Whether the renderer must be rebuilt (a node draws another mesh, or a node was added);
    /// hiding and scaling only change the node transforms.
    pub fn needs_rebuild(&self) -> bool {
        self.restepped != 0 || self.added != 0
    }
}

/// Keep a live scene's deposits in step with the world (RENDER-01-15): a deposit whose amount
/// step changed draws that step's mesh, a used-up one is hidden, a growing tree is scaled, and a
/// deposit the world gained (a tree grown back on a free cell) gets a node. The first call finds
/// the scene's deposit nodes by their labels ([`object_label`]).
pub fn sync_resources<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    art: &Art,
    library: &ObjectLibrary,
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
    state: &mut ResourceSync,
) -> ResourceChanges {
    let mut changes = ResourceChanges::default();
    let deposits = deposits_by_cell(world);
    if !state.scanned {
        state.scanned = true;
        for (i, n) in scene.nodes.iter().enumerate() {
            let Some((kind, cell)) = parse_object_label(&n.label) else {
                continue;
            };
            if !(library.is_resource(kind) || (0x200..=0x2FF).contains(&kind)) {
                continue;
            }
            let shown = deposits
                .get(&cell)
                .map(|(_, l)| *l)
                .filter(|l| l.kind == kind);
            let unscale = shown.map_or(1.0, |l| l.scale);
            let base = base_transforms.get(i).copied().unwrap_or(n.transform);
            state.nodes.push(DepositNode {
                node: i,
                cell,
                angle_transform: if unscale != 0.0 && unscale != 1.0 {
                    base * Mat4::from_scale(1.0 / unscale)
                } else {
                    base
                },
                shown,
            });
        }
    }
    let mut seen: BTreeSet<Cell> = BTreeSet::new();
    let mut built = 0usize;
    for entry in &mut state.nodes {
        seen.insert(entry.cell);
        let now = deposits.get(&entry.cell).map(|(_, l)| *l);
        let now = match (now, entry.shown) {
            (Some(l), Some(was)) if l.kind != was.kind => None,
            (l, _) => l,
        };
        if now == entry.shown {
            continue;
        }
        let set = |scene: &mut Scene, base: &mut Vec<Mat4>, t: Mat4| {
            if let Some(n) = scene.nodes.get_mut(entry.node) {
                n.transform = t;
            }
            if let Some(b) = base.get_mut(entry.node) {
                *b = t;
            }
        };
        match now {
            None => {
                set(scene, base_transforms, crate::live::hidden_transform());
                changes.hidden += 1;
            }
            Some(l) => {
                let was = entry.shown;
                if library.is_resource(l.kind) && was.is_none_or(|w| w.step != l.step) {
                    let key = (PlacedKind::Object(l.kind), l.step);
                    if let Some(mesh) = state.cache.mesh(art, library, scene, key, &mut built) {
                        if let Some(n) = scene.nodes.get_mut(entry.node) {
                            n.mesh = mesh;
                        }
                        changes.restepped += 1;
                    }
                }
                if was.is_none_or(|w| w.scale != l.scale) {
                    changes.rescaled += 1;
                }
                let t = entry.angle_transform * Mat4::from_scale(l.scale);
                set(scene, base_transforms, t);
            }
        }
        entry.shown = now;
    }
    // Deposits with no node yet: trees grown back on a free cell.
    for (cell, (_, l)) in &deposits {
        if seen.contains(cell) || !world.contains(*cell) {
            continue;
        }
        let Some(o) = world.deposit_at(*cell) else {
            continue;
        };
        let step = if library.is_resource(l.kind) {
            l.step
        } else {
            0
        };
        let Some(mesh) = state.cache.mesh(
            art,
            library,
            scene,
            (PlacedKind::Object(l.kind), step),
            &mut built,
        ) else {
            continue;
        };
        let ground = f32::from(world.height(*cell)) * HEIGHT_UNIT;
        let base = object_transform(*cell, ground, o.angle);
        let t = base * Mat4::from_scale(l.scale);
        scene.push_node(Node {
            mesh,
            transform: t,
            kind: NodeKind::Object,
            label: object_label(l.kind, *cell),
            skinned: false,
        });
        base_transforms.push(t);
        state.nodes.push(DepositNode {
            node: scene.nodes.len() - 1,
            cell: *cell,
            angle_transform: base,
            shown: Some(*l),
        });
        changes.added += 1;
    }
    changes
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::expect_used)]
mod tests {
    use super::*;

    /// A building's moving part plays only while the record says it works (0x0089D5D0's
    /// `flags & 4`), and for the kind `0xAC` whatever its flags (the local animation 0x0089D330).
    #[test]
    fn a_buildings_moving_part_plays_only_while_it_works() {
        use sf_game::rts::construction::building_flags::{COMPLETE, STANDING, WORKING};
        assert!(
            !building_anim_plays(STANDING, 8),
            "an idle food store's box stands still"
        );
        assert!(
            !building_anim_plays(COMPLETE | STANDING, 8),
            "a complete idle store stands still too"
        );
        assert!(
            building_anim_plays(COMPLETE | STANDING | WORKING, 8),
            "a working store plays its box"
        );
        assert!(
            building_anim_plays(COMPLETE | STANDING, 0xAC),
            "the kind 0xAC plays whatever its flags"
        );
        assert!(
            !building_anim_plays(0, 4),
            "a hut built and idle stands still"
        );
    }

    /// A flat decal laid on a rising ground follows it: every vertex of the draped mesh stands on
    /// the slope (plus the lift), none stays on the node plane (the editor's live placements).
    #[test]
    fn a_flat_decal_drapes_onto_a_slope() {
        let side = 8u16;
        // Rising along x: 2 units per cell.
        let corner = |cx: u16, _cy: u16| f32::from(cx) * 2.0;
        let height = |x: f32, z: f32| plane_height_at(side, &corner, x, z);
        let at = Mat4::from_translation(Vec3::new(3.0 * CELL_SIZE, 0.0, 3.0 * CELL_SIZE));
        let half = CELL_SIZE;
        let vertex = |x: f32, z: f32| crate::scene::Vertex {
            position: [x, 0.01, z],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        };
        let flat = Mesh {
            name: "flat".into(),
            vertices: vec![
                vertex(-half, -half),
                vertex(half, -half),
                vertex(half, half),
                vertex(-half, half),
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: 6,
                material: 0,
            }],
            skin: None,
        };
        let draped = drape_decal(&flat, &at, &height);
        assert!(
            draped.vertices.len() > 4,
            "the decal is split to follow the ground"
        );
        let (low, high) = draped
            .vertices
            .iter()
            .fold((f32::MAX, f32::MIN), |(lo, hi), v| {
                (lo.min(v.position[1]), hi.max(v.position[1]))
            });
        assert!(high - low > 1.5, "it climbs with the slope: {low}..{high}");
        for v in &draped.vertices {
            let world = at.transform_point(Vec3::from_array(v.position));
            let expected = height(world.x, world.z) + DECAL_LIFT;
            assert!(
                (world.y - expected).abs() < 1e-3,
                "{} vs {expected}",
                world.y
            );
        }
    }

    /// A decal over creased ground lies on the ground's own triangles (0x007B7E80): every point
    /// of every draped triangle - its middle and its edges, not only its corners - stands the
    /// lift above the ground. A decal triangle that bridged a crease dipped under the ground,
    /// and the ground showed through it (r66, the owner's building-versus-surroundings flicker).
    #[test]
    fn a_draped_decal_never_dips_under_creased_ground() {
        let side = 16u16;
        // A rough ground: every corner its own height, so every cell has a crease.
        let corner = |cx: u16, cy: u16| f32::from((cx * 7 + cy * 13) % 5) * 0.4;
        let height = |x: f32, z: f32| plane_height_at(side, &corner, x, z);
        let at = Mat4::from_translation(Vec3::new(7.3 * CELL_SIZE, 0.0, 6.9 * CELL_SIZE));
        let half = 3.3 * CELL_SIZE;
        let vertex = |x: f32, z: f32, u: f32, v: f32| crate::scene::Vertex {
            position: [x, 0.0, z],
            normal: [0.0, 1.0, 0.0],
            uv: [u, v],
        };
        let flat = Mesh {
            name: "flat".into(),
            vertices: vec![
                vertex(-half, -half, 0.0, 0.0),
                vertex(half, -half, 1.0, 0.0),
                vertex(half, half, 1.0, 1.0),
                vertex(-half, half, 0.0, 1.0),
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: 6,
                material: 0,
            }],
            skin: None,
        };
        let draped = drape_decal(&flat, &at, &height);
        let mut area = 0.0;
        let mut worst = f32::MAX;
        for t in draped.indices.as_chunks::<3>().0 {
            let p = [t[0], t[1], t[2]].map(|i| {
                at.transform_point(Vec3::from_array(draped.vertices[i as usize].position))
            });
            area += 0.5
                * ((p[1].x - p[0].x) * (p[2].z - p[0].z) - (p[1].z - p[0].z) * (p[2].x - p[0].x))
                    .abs();
            for (a, b) in [
                (1.0, 1.0),
                (2.0, 1.0),
                (1.0, 2.0),
                (1.0, 0.0),
                (0.0, 1.0),
                (1.0, 1.0e-3),
            ] {
                let w = [a / 4.0, b / 4.0, 1.0 - (a + b) / 4.0];
                let q = p[0].scale(w[0]) + p[1].scale(w[1]) + p[2].scale(w[2]);
                worst = worst.min(q.y - height(q.x, q.z));
            }
            // The uv follows the decal's own mapping: u grows with x across the decal.
            for &i in t {
                let v = &draped.vertices[i as usize];
                let world = at.transform_point(Vec3::from_array(v.position));
                let u = (world.x - (7.3 * CELL_SIZE - half)) / (2.0 * half);
                assert!((v.uv[0] - u).abs() < 1e-3, "uv {} vs {u}", v.uv[0]);
            }
        }
        let full = (2.0 * half) * (2.0 * half);
        assert!(
            (area - full).abs() < 1e-2 * full,
            "the decal keeps its area: {area} vs {full}"
        );
        assert!(
            worst > DECAL_LIFT - 1e-3,
            "a draped point stands {worst} above the ground (lift {DECAL_LIFT})"
        );
    }

    #[test]
    fn ground_foliage_fades_between_the_fade_distance_and_the_max() {
        // Mode 3: whole to 81, gone at 90, quadratic between (0x00874C50).
        assert_eq!(adorn_distances(3), (81.0, 90.0));
        assert_eq!(adorn_fade_at(3, 10.0), 0.0);
        assert_eq!(adorn_fade_at(3, 81.0), 0.0);
        assert_eq!(adorn_fade_at(3, 90.0), 1.0);
        assert_eq!(adorn_fade_at(3, 200.0), 1.0);
        let mid = adorn_fade_at(3, 85.5);
        assert!((mid - (85.5f32 * 85.5 - 81.0 * 81.0) / (90.0 * 90.0 - 81.0 * 81.0)).abs() < 1e-6);
        // The option's mode moves the whole band (RND-10, 0x00875330): mode 0 draws none, mode 1
        // fades 55..70, mode 2 70..80.
        assert_eq!(adorn_distances(0), (0.0, 0.0));
        assert_eq!(adorn_distances(1), (55.0, 70.0));
        assert_eq!(adorn_distances(2), (70.0, 80.0));
        assert_eq!(adorn_fade_at(0, 10.0), 1.0, "mode 0 hides every block");
        assert_eq!(adorn_fade_at(1, 54.0), 0.0);
        assert_eq!(adorn_fade_at(1, 70.0), 1.0);
        assert_eq!(adorn_fade_at(2, 69.0), 0.0);
        assert_eq!(adorn_fade_at(2, 80.0), 1.0);
    }

    /// RND-10: the scene reads the option the settings hold, not a constant - the engine reads
    /// `AdornMode` in 0x00875330 whenever the map is generated.
    #[test]
    fn the_adorn_mode_follows_the_setting() {
        let was = adorn_mode();
        set_adorn_mode(1);
        assert_eq!(adorn_mode(), 1);
        assert_eq!(adorn_strength_now(), 50);
        assert_eq!(adorn_distances_now(), (55.0, 70.0));
        assert_eq!(adorn_fade(60.0), adorn_fade_at(1, 60.0));
        set_adorn_mode(9);
        assert_eq!(adorn_mode(), 3, "the engine caps the mode at 3");
        set_adorn_mode(was);
    }

    /// RENDER-05-I6a (owner 2026-12-05): the RPG camera draws foliage twice as far and fades it
    /// from 1.5 times the engine's start; the top-down camera keeps the engine's distances.
    #[test]
    fn the_rpg_camera_draws_foliage_farther_with_a_wider_fade() {
        for mode in 0..=3 {
            assert_eq!(adorn_distances_for(mode, false), adorn_distances(mode));
        }
        assert_eq!(adorn_distances_for(3, true), (121.5, 180.0));
        assert_eq!(adorn_distances_for(1, true), (82.5, 140.0));
        assert_eq!(adorn_distances_for(0, true), (0.0, 0.0), "mode 0 stays off");
        let rpg = adorn_distances_for(3, true);
        assert_eq!(
            adorn_fade_between(rpg, 90.0),
            0.0,
            "the old edge is whole now"
        );
        assert_eq!(adorn_fade_between(rpg, 180.0), 1.0);
        let mid = adorn_fade_between(rpg, 150.0);
        assert!(mid > 0.0 && mid < 1.0, "{mid}");
    }

    #[test]
    fn the_adorn_roll_is_the_engines_chain() {
        // 12345678 >> 16 = 188: the first step from a zero seed (0x008754f0's constant).
        assert_eq!(adorn_roll(0), 188);
        // Pure, 15 bits, and spread: over a long chain a weight-255 entry (the roll below
        // strength * weight = 25,500 of 32,768 at mode 3) is placed about 78 % of the time.
        let mut v = 7;
        let mut hits = 0;
        for _ in 0..20_000 {
            v = adorn_roll(v);
            assert!(v < 0x8000);
            if v < adorn_strength(3) * 255 {
                hits += 1;
            }
        }
        assert!((14_700..16_400).contains(&hits), "{hits}");
        assert_eq!([0, 1, 2, 3].map(adorn_strength), [0, 50, 80, 100]);
    }

    #[test]
    fn a_decal_over_the_maps_void_lies_on_the_drawn_sea_floor() {
        // Round 45: the Kathai opening hill's rocks stand over void cells (raw height 0). The
        // terrain mesh draws every void vertex at `-VOID_DRAWN_DEPTH`; a decal draped on the raw
        // height instead stood four world units above the ground and drew as a floating patch.
        // The void's drawn height is the terrain mesh's own rule, so the two cannot drift apart.
        let void = crate::terrain::vertex_drawn_height(0);
        assert!(
            (void + crate::terrain::VOID_DRAWN_DEPTH).abs() < 1e-6,
            "{void}"
        );
        let hill = crate::terrain::vertex_drawn_height(1500);
        assert!((hill - 15.0).abs() < 1e-6, "{hill}");
        // A flat grid of the map's usual height, and one whose right half is the void: the decal
        // height the drape reads is the drawn ground on both sides.
        let mut heights = [1500u16; 64];
        for y in 0..8 {
            for x in 4..8 {
                heights[y * 8 + x] = 0;
            }
        }
        let world = sf_game::World::new(
            sf_game::map::MapGrid::from_heights(8, &heights),
            sf_game::JobTable::from_millis(&[]),
        );
        let over_void = terrain_height_at(&world, 5.7 * CELL_SIZE, 3.3 * CELL_SIZE);
        assert!(
            (over_void - void).abs() < 1e-4,
            "over the void the drape reads {over_void}, the drawn ground {void}"
        );
        let on_hill = terrain_height_at(&world, 1.5 * CELL_SIZE, 2.5 * CELL_SIZE);
        assert!((on_hill - hill).abs() < 1e-4, "{on_hill}");
    }

    #[test]
    fn a_quarter_turn_takes_game_x_to_game_y() {
        let m = object_transform(Cell::new(0, 0), 0.0, 90);
        // Game +x is renderer +x; a quarter turn counter-clockwise in game x/y gives game +y,
        // which is renderer +z.
        let p = m.transform_point(Vec3::new(1.0, 0.0, 0.0));
        assert!(p.x.abs() < 1e-5 && (p.z - 1.0).abs() < 1e-5, "{p:?}");
    }

    /// `GetPower` (0x007D1C60) is the amount fraction: a full Aria spring 1, a nearly empty one
    /// near 0; the kinds the rule does not name stay at 1.
    #[test]
    fn a_deposits_effect_power_is_its_amount_fraction() {
        assert_eq!(resource_power(0x500, 3000, 0), 1.0);
        assert!((resource_power(0x500, 150, 0) - 0.05).abs() < 1e-6);
        assert_eq!(resource_power(0x500, 0, 0), 0.0);
        assert!((resource_power(0x580, 135, 0) - 0.5).abs() < 1e-6);
        assert_eq!(resource_power(0x703, 200, 0), 1.0);
        assert!((resource_power(0x703, 50, 0) - 0.25).abs() < 1e-6);
        assert_eq!(resource_power(0x205, 80, 100), 1.0, "a tree has no rule");
        // The step and the power are the one rule: step = (int)(top * power).
        for (kind, top, full) in [
            (0x500u16, 4.0f32, 3000u16),
            (0x600, 8.0, 500),
            (0x80, 4.0, 100),
        ] {
            for amount in [0, full / 10, full / 2, full] {
                let step = f32::from(resource_step(kind, amount, 0));
                let by_power = (top * resource_power(kind, amount, 0)).floor();
                assert_eq!(step, by_power, "kind {kind:#x} amount {amount}");
            }
        }
    }

    #[test]
    fn a_deposit_s_step_follows_its_amount() {
        // Greyfell's: berry bushes 40/60/80/100, stones 300/400, iron 100..400.
        let steps: Vec<u8> = [40, 60, 80, 100]
            .map(|a| resource_step(0x83, a, 0))
            .to_vec();
        assert_eq!(steps, vec![1, 2, 3, 4]);
        assert_eq!(resource_step(0x104, 300, 0), 4);
        assert_eq!(resource_step(0x106, 400, 0), 6);
        assert_eq!(resource_step(0x106, 9, 0), 0);
        assert_eq!(resource_step(0x106, 0, 0), 0);
        assert_eq!(resource_step(0x600, 100, 0), 1);
        assert_eq!(resource_step(0x606, 400, 0), 6);
        assert_eq!(
            resource_step(0x608, 500, 0),
            8,
            "a full 500 vein draws the ninth mesh"
        );
        assert_eq!(resource_step(0x580, 135, 0), 4);
        assert_eq!(resource_step(0x500, 3000, 0), 4);
        assert_eq!(resource_step(0x703, 200, 0), 3);
        assert_eq!(
            resource_step(0x300, 0, 120),
            12,
            "a ripe field: (11 * 1.1) truncated"
        );
        assert_eq!(resource_step(0x205, 80, 100), 0, "trees have no steps");
    }

    #[test]
    fn the_resource_script_names_the_meshes() {
        let mut lib = ObjectLibrary::default();
        lib.rows.extend([0x83, 0x106, 0x602, 0x680, 0x500]);
        let names = |k: u16, s: u8| lib.resource_art(k, s).map(|a| a.meshes);
        assert_eq!(names(0x83, 3), Some(vec!["nature_berry_04".to_string()]));
        assert_eq!(
            names(0x106, 6),
            Some(vec!["nature_crushable_rock7".to_string()])
        );
        assert_eq!(names(0x602, 8), Some(vec!["nature_iron_09".to_string()]));
        assert_eq!(
            names(0x680, 0),
            Some(vec!["nature_mitthril_01".to_string()])
        );
        assert_eq!(
            names(0x83, 6),
            Some(vec!["nature_berry_01".to_string()]),
            "fallback"
        );
        assert_eq!(names(0x500, 2), Some(Vec::new()), "Aria: the effect only");
        assert_eq!(names(0x84, 1), None, "no library row");
        assert!(lib.is_resource(0x106) && !lib.is_resource(0x205));
    }

    #[test]
    fn a_young_tree_is_drawn_small() {
        assert!((tree_scale(0x205, 1) - 0.109).abs() < 1e-6);
        assert!((tree_scale(0x205, 50) - 0.55).abs() < 1e-6);
        assert_eq!(tree_scale(0x205, 100), 1.0);
        assert_eq!(tree_scale(0x106, 1), 1.0);
    }

    #[test]
    fn a_building_rises_with_its_work() {
        // 0x0089D5D0: f = (max + 1 - left) / (max + 1).
        assert_eq!(construction_fraction(0, 80), 1.0);
        assert!((construction_fraction(80, 80) - 1.0 / 81.0).abs() < 1e-6);
        assert!((construction_fraction(40, 80) - 41.0 / 81.0).abs() < 1e-6);
        let base = Mat4::IDENTITY;
        let half = construction_transform(base, 4.0, 0.5);
        assert!((half.0[3][1] + 2.0).abs() < 1e-6, "sunk by half its height");
        assert_eq!(construction_transform(base, 4.0, 1.0), base);
        for (name, body, decal, frame) in [
            ("building_human_woodcutterhut", true, false, false),
            ("building_human_woodcutterhut_decal", false, true, false),
            ("building_human_woodcutterhut_frame", false, false, true),
        ] {
            assert_eq!(BuildingPart::Body.takes(name), body);
            assert_eq!(BuildingPart::Decal.takes(name), decal);
            assert_eq!(BuildingPart::Frame.takes(name), frame);
            assert_eq!(BuildingPart::Whole.takes(name), !frame);
        }
    }

    #[test]
    fn an_object_label_reads_back() {
        let l = object_label(262, Cell::new(220, 294));
        assert_eq!(l, "object 262 at 220,294");
        assert_eq!(parse_object_label(&l), Some((262, Cell::new(220, 294))));
        assert_eq!(parse_object_label("building 4 at 1,2"), None);
    }

    #[test]
    fn the_terrain_height_is_continuous_across_a_cells_diagonal() {
        let corners = (1.0, 2.0, 4.0, 3.0);
        for even in [true, false] {
            // The diagonal a-c (even) or b-d (odd): both triangles give the same height on it.
            for t in [0.0_f32, 0.25, 0.5, 1.0] {
                let (fx, fy) = if even { (t, t) } else { (t, 1.0 - t) };
                let a = cell_plane_height(even, fx + 1e-4, fy - 1e-4, corners);
                let b = cell_plane_height(even, fx - 1e-4, fy + 1e-4, corners);
                assert!((a - b).abs() < 1e-3, "{even} {t}: {a} {b}");
            }
            // The corners are the cell's own heights.
            assert!((cell_plane_height(even, 0.0, 0.0, corners) - 1.0).abs() < 1e-5);
            assert!((cell_plane_height(even, 1.0, 1.0, corners) - 4.0).abs() < 1e-5);
        }
    }

    #[test]
    fn an_object_stands_on_its_cell_at_the_ground() {
        let m = object_transform(Cell::new(10, 20), 3.5, 0);
        let p = m.transform_point(Vec3::ZERO);
        assert!((p.x - 14.0).abs() < 1e-4);
        assert!((p.z - 28.0).abs() < 1e-4);
        // The object is planted 2 cm into the ground, so its base is not coplanar with the
        // terrain (the flickering fences).
        assert!((p.y - (3.5 - OBJECT_SINK)).abs() < 1e-5, "{}", p.y);
    }

    #[test]
    fn the_ring_of_an_object_is_sized_by_its_select_size() {
        // `sql_object.lua`'s selectionscaling and the deposits' `SetSelectSize`, then the
        // ring rule of 0x00887F30: `max(1, size) * 0.5`.
        assert!((select_size(0x303) - 15.0).abs() < 1e-6); // human monument
        assert!((select_size(0x301) - 4.5).abs() < 1e-6); // bindstone
        assert!((select_size(0x30A) - 8.0).abs() < 1e-6); // world portal
        assert!((select_size(0x201) - 2.0).abs() < 1e-6); // a tree
        assert!((select_size(0x100) - 2.5).abs() < 1e-6); // crushable stone
        assert!((select_size(0x80) - 0.5).abs() < 1e-6); // berry bush
        assert!((select_size(0x700) - 0.0).abs() < 1e-6); // fish
        assert!((select_ring_radius(0x303) - 7.5).abs() < 1e-6);
        assert!((select_ring_radius(0x301) - 2.25).abs() < 1e-6);
        // A select size of 0 still gets the effect's smallest ring (max(1, r) * 0.5).
        assert!((select_size(2142) - 6.5).abs() < 1e-6); // stone gate
        assert!((select_ring_radius(2142) - 3.25).abs() < 1e-6);
        assert!((select_ring_radius(867) - 1.0).abs() < 1e-6); // treasure chest
        assert!((select_ring_radius(2013) - 5.0).abs() < 1e-6); // portal keep
        assert!((select_ring_radius(0x700) - 0.5).abs() < 1e-6);
        // The tree table follows the script: 0x219 is the 3.2 row, 0x21A the 4.0 one.
        assert!((select_size(0x219) - 3.2).abs() < 1e-6);
        assert!((select_size(0x21A) - 4.0).abs() < 1e-6);
    }

    /// The figure library's `ShadowSize` lookup and the marks it sizes (FIG-STAT-T9): the
    /// longest key wins, the bodies the round-23 titan work measured get the table's values, and
    /// the ring is `max(1, select x record scale) * 0.5`.
    #[test]
    fn a_figures_select_size_is_the_longest_shadow_size_key_of_its_body() {
        // `GetShadowSize` on the registered male body meshes.
        assert!((figure_shadow_size("figure_titan_human") - 2.0).abs() < 1e-6);
        assert!((figure_shadow_size("figure_titan_orc") - 2.0).abs() < 1e-6);
        assert!((figure_shadow_size("figure_npc_greif") - 1.2).abs() < 1e-6); // no key: default
        assert!((figure_shadow_size("figure_human_worker") - 1.0).abs() < 1e-6);
        assert!((figure_shadow_size("figure_hero_male_chest_naked") - 1.0).abs() < 1e-6);
        assert!((figure_shadow_size("figure_darkelf_swarm_bat") - 0.6).abs() < 1e-6);
        assert!((figure_shadow_size("figure_boss_aryn") - 3.0).abs() < 1e-6); // longer than `boss`
        assert!((figure_shadow_size("figure_boss_soulforger") - 2.0).abs() < 1e-6);
        assert!((figure_shadow_size("figure_rohen") - 1.0).abs() < 1e-6);
        assert!((figure_shadow_size("") - FIGURE_SHADOW_DEFAULT).abs() < 1e-6);
        // The extent (0x008AC3D0) and the ring (0x00887F30): select x record scale, then
        // max(1, that) * 0.5. The base and the upgraded titans of FIG-STAT-T9 rule 2.
        let ring = |mesh: &str, scale: f32| {
            figure_select_ring_radius(figure_select_extent(figure_shadow_size(mesh), scale))
        };
        assert!((ring("figure_titan_human", 0.90) - 0.9).abs() < 1e-6);
        assert!((ring("figure_titan_human", 1.15) - 1.15).abs() < 1e-6);
        assert!((ring("figure_titan_elf", 1.32) - 1.32).abs() < 1e-6);
        assert!((ring("figure_human_worker", 1.0) - 0.5).abs() < 1e-6);
        assert!((ring("figure_hero_male_chest_naked", 1.0) - 0.5).abs() < 1e-6);
        // A goblin's 0.6 and a rabbit's 0.4 fall under the effect's floor of 1.
        assert!((ring("figure_goblin", 1.0) - 0.5).abs() < 1e-6);
        assert!((ring("figure_rabbit", 1.0) - 0.5).abs() < 1e-6);
        // Not a body scale: the same mesh at double the record scale has 1.9.
        assert!((ring("figure_titan_human", 1.8) - 1.8).abs() < 1e-6);
    }

    #[test]
    fn a_building_ring_uses_the_rows_selectionscaling_in_full() {
        // `script/sql_building.lua`'s rows, the values `object_building_init.lua` hands to
        // `SetSelectSize`: 30 rows carry a fraction (the round-63 item 1 finding - the first
        // cut of the table truncated them to whole numbers, tower crossbow 4.5 -> 4.0).
        assert!((building_select_size(13) - 4.5).abs() < 1e-6);
        assert!((building_select_size(14) - 13.8).abs() < 1e-6);
        assert!((building_select_size(66) - 9.8).abs() < 1e-6); // orc boar breeding
        assert!((building_select_size(75) - 10.0).abs() < 1e-6); // human forge
        assert!((building_select_size(196) - 5.6).abs() < 1e-6);
        // And the ring rule of 0x00887F30 on top.
        assert!((building_select_ring_radius(13) - 2.25).abs() < 1e-6);
        assert!((building_select_ring_radius(75) - 5.0).abs() < 1e-6);
    }
}
