// SPDX-License-Identifier: GPL-3.0-or-later
//! The building effect slots (RENDER-01-37, item 3): the pass `0x0089DA20`'s remaining slots
//! next to the flags ([`crate::building_flag`]) — the race lanterns (slot `race + 7`), the
//! working smoke (slot 3) and the farm animals (slots 14..16).
//!
//! The engine plays the pass every frame on the building's attachment lists. `AddAttachments`
//! (0x008BEBC0) sorts the building's `.bor` bones into lists by the bone name's first letters
//! after its `Bip Bone ` stem, case-insensitively: `Light` -> list 4, `Destroy` -> 1,
//! `Flag` -> 2, `Smoke` -> 3, `Animal` -> 5. Each slot's effect then plays at every bone of
//! its list:
//!
//! - **Lights** (list 4, slot `race + 7`) play while the drawn state has `0x12` (standing,
//!   complete), power 1 = lit, 0 = the day lantern (`Choose{dim=kDrwDimPower}`). Lit when the
//!   building is "occupied" (the pennant's rule, [`crate::building_flag::flies_occupied`])
//!   **and** the day clock plus a per-building jitter lies outside `0.2 ..= 0.8`. The jitter
//!   [disassembly 0x0089DA54..0x0089DB05]: `seed = index * 32767`,
//!   `r = ((seed * 0x41C64E6D + 0xBC614E) >> 16) & 0x7FFF`, `jitter = r / 32767 * 0.02 - 0.01`.
//!   The record's race byte (0x006C6820) names the effect: engine races 1 human, 2 dwarf,
//!   3 elf, 4 troll, 5 orc, 6 dark elf -> `BuildingLight{Human, Dwarf, Elf, Troll, Orc,
//!   Darkelf}` (`object_effect_lantern.lua`); race 0's `Light` (slot 7) is not registered.
//! - **Smoke** (list 3, slot 3 `PlasmaSmoke`) plays while the record's byte `+0xC` has the
//!   mask 4 — our save byte `@8` `WORKING` — behind the same standing state the flag needs.
//! - **Animals** (list 5, after the state blocks, unconditional): race 2 `Pig` (15), race 5
//!   `Boar` (16), any other race `Cow` (14). Each effect is a `Choose` over 10 skins — the
//!   effects pass skips skins, so the scene poses them as nodes
//!   ([`BuildingAnimals`]): the cow 1.5 out at `150 + 6 i` degrees, the boar 0.8 out at
//!   `-110 + 4 i`, the pig turned `36 i`, all idle clips on absolute time with animal `i`
//!   starting `i * range / 10` in (`object_effect_tests.lua`, "Animals").

use crate::art::Art;
use crate::building_flag;
use crate::effects::movie::Frame;
use crate::figure_anim::{ClipKind, Grip};
use crate::figure_model::{FigureModel, MESH_FORWARD_YAW};
use crate::live::SceneEffect;
use crate::math::{Mat4, Vec3};
use crate::scene::Skeleton;
use crate::scene::{Material, Mesh, TextureData, Vertex};
use crate::std_camera::{CELL_SIZE, HEIGHT_UNIT};
use sf_assets::BorDocument;
use sf_view::{building_flags, BuildingSnap, Cell, PlacedView, RenderWorld, TerrainView, NO_OWNER};
use std::collections::BTreeMap;

/// A building kind as the SpellForce 1 effect tables key it (a `u8`); a kind off that range is
/// never one of theirs.
fn kind8(kind: u32) -> u8 {
    u8::try_from(kind).unwrap_or(u8::MAX)
}

/// A building kind's effect bones, at their reference frames in the mesh's space (game axes,
/// z up): the `light ..`, `smoke ..` and `animal ..` bones of its body stems.
#[derive(Default, Clone, Debug)]
pub struct Bones {
    /// The lantern bones (slot `race + 7`).
    pub light: Vec<Mat4>,
    /// The chimney bones (slot 3).
    pub smoke: Vec<Mat4>,
    /// The farm-animal bones (slots 14..16).
    pub animal: Vec<Mat4>,
    /// The `destroy ..` bones (list 1): where a damaged building's flame (slot 0) burns.
    pub destroy: Vec<Mat4>,
    /// The `Shoot` bone (only the towers' skeletons carry it): where a tower's shots leave from,
    /// the bone the shot cues name with `bonesource="Shoot"` (effects-r68, RENDER-02-17).
    pub shoot: Vec<Mat4>,
    /// The centre of the body meshes' box (mesh space, game axes): where the building draw puts
    /// the fall's `Destroy` (0x0089D5D0, DESTRUCT-01 12). `None` when no body mesh reads.
    pub centre: Option<[f32; 3]>,
}

/// The centre of the box round the body meshes `stems` (decal and scaffold stems skipped), in
/// mesh space (game axes, z up).
fn body_centre(art: &Art, stems: &[String]) -> Option<[f32; 3]> {
    let mut lo = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut hi = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for stem in stems {
        if stem.contains("decal") || stem.contains("frame") {
            continue;
        }
        let Some(bytes) = art.read(&format!("mesh/{stem}.msb")) else {
            continue;
        };
        let Ok(doc) = sf_assets::MsbDocument::parse(&bytes) else {
            continue;
        };
        let (mesh, _) = Mesh::from_msb(&doc, stem.clone(), None);
        if let Some((a, b)) = mesh.bounds() {
            lo = lo.min(a);
            hi = hi.max(b);
        }
    }
    let centre = [
        (lo.x + hi.x) * 0.5,
        (lo.y + hi.y) * 0.5,
        (lo.z + hi.z) * 0.5,
    ];
    centre.iter().all(|v| v.is_finite()).then_some(centre)
}

/// Where the fall's `Destroy` plays (the building draw 0x0089D5D0, its fall branch): the centre
/// of the drawn body's box, carried by the building's frame (cell, footprint offset, turn) - not
/// the anchor cell. Without a box, the frame's origin.
pub fn fall_frame<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    kind: u8,
    cell: Cell,
    angle: u16,
    bones: Option<&Bones>,
) -> Frame {
    let base = building_frame(world, kind, cell, angle);
    let mut frame = frame_of(&base);
    if let Some(c) = bones.and_then(|b| b.centre) {
        frame.pos = base.transform_point(Vec3::from_array(c)).to_array();
    }
    frame
}

/// A building skeleton bone in the world, as an effect object hangs on it: the building's own
/// frame (cell, footprint offset, turn) with the bone's **position** in its place. The bone
/// contributes a position only - an object on a bone keeps its parent's turn unless it asks for
/// the bone's (`kDrwCsBone`, EFFECT-01-08 rule 1; 0x007D9D70 likewise scales only the position
/// of the 12-float bone frame it is given). The bone is found by name in the building's skeleton
/// (0x0086E050 kind 2 -> 0x0089DE40 -> 0x008BEE80 -> 0x007D9510) and a name the skeleton lacks
/// puts the object at the building's origin. The `Shoot` bone is where a tower's shots leave from
/// (RENDER-02-17) and where the mindbreaker's standing orb sits - its effect object names that
/// bone by text (`bone="Shoot"`, object_effect_tests.lua:1498, EFFECT-02-10).
pub fn bone_frame(base: Mat4, bone: Mat4) -> Frame {
    let mut frame = frame_of(&base);
    let at = base * bone;
    frame.pos = [at.0[3][0], at.0[3][1], at.0[3][2]];
    frame
}

/// Which effect list a bone name joins (`AddAttachments` 0x008BEBC0): the name's first
/// letters after the `Bip Bone ` stem, case-insensitively (`Bip Bone light 02`,
/// `Bip bone smoke01`, `Bip Bone animal 01`).
fn slot_list(name: &str) -> Option<&'static str> {
    let name = name.to_ascii_lowercase();
    let name = name.strip_prefix("bip bone ").unwrap_or(&name);
    for (prefix, list) in [
        ("light", "light"),
        ("smoke", "smoke"),
        ("animal", "animal"),
        ("destroy", "destroy"),
        ("shoot", "shoot"),
    ] {
        if name.starts_with(prefix) {
            return Some(list);
        }
    }
    None
}

/// The effect bones of one building kind, from its body stems' `.bor`s.
pub fn bones(art: &Art, stems: &[String]) -> Bones {
    let mut out = Bones::default();
    for stem in stems {
        if stem.contains("decal") || stem.contains("frame") {
            continue;
        }
        let Some(bytes) = art.read(&format!("animation/{stem}.bor")) else {
            continue;
        };
        let Ok(bor) = BorDocument::parse(&bytes) else {
            continue;
        };
        let skeleton = Skeleton::from_bor(&bor);
        let world = skeleton.world_reference();
        for (bone, m) in skeleton.bones.iter().zip(&world) {
            let Some(list) = slot_list(&bone.name) else {
                continue;
            };
            let at = m.transform_point(Vec3::ZERO).to_array();
            if !at.iter().all(|v| v.is_finite()) {
                continue;
            }
            match list {
                "light" => out.light.push(*m),
                "smoke" => out.smoke.push(*m),
                "destroy" => out.destroy.push(*m),
                "shoot" => out.shoot.push(*m),
                _ => out.animal.push(*m),
            }
        }
    }
    out.centre = body_centre(art, stems);
    out
}

/// The light effect of a building record's race byte (0x006C6820): `None` for race 0 (slot 7
/// `Light` is not registered) and any other unregistered race.
pub fn light_effect(race: u8) -> Option<&'static str> {
    Some(match race {
        1 => "BuildingLightHuman",
        2 => "BuildingLightDwarf",
        3 => "BuildingLightElf",
        4 => "BuildingLightTroll",
        5 => "BuildingLightOrc",
        6 => "BuildingLightDarkelf",
        _ => return None,
    })
}

/// The owner's rule for the elf and dark elf building lanterns (FX-01-R33-elflight33-1, owner
/// 2026-12-07; ours, not the original's): in the Modern light with its point lights they burn
/// this much brighter. The lit ground of the lantern table asks for 4.8 (elf) and 7.3 (dark
/// elf) times to reach the other four races' median; the rule is held at 2.
pub const ELF_LANTERN_BOOST: f32 = 2.0;

/// The brightness multiplier of a lantern effect's light: [`ELF_LANTERN_BOOST`] for the elf and
/// dark elf lanterns, `None` for every other effect.
pub fn modern_lantern_boost(effect: &str) -> Option<f32> {
    matches!(effect, "BuildingLightElf" | "BuildingLightDarkelf").then_some(ELF_LANTERN_BOOST)
}

/// The per-building jitter of the light's day test [disassembly 0x0089DA54..0x0089DB05], in
/// day fractions (about a minute of the 24-minute day: +-0.01).
pub fn light_jitter(index: u16) -> f32 {
    let seed = u32::from(index).wrapping_mul(32_767);
    let r = (seed.wrapping_mul(0x41C6_4E6D).wrapping_add(0x00BC_614E) >> 16) & 0x7FFF;
    f32::from(r as u16) / 32_767.0 * 0.02 - 0.01
}

/// The light's power (0x0089DA20): 1 = the lit night lantern when the building is occupied
/// (the pennant's rule) and the day clock plus the jitter lies outside the day span
/// `0.2 ..= 0.8`; else 0, the day lantern.
pub fn light_power(kind: u8, workers: u8, day: f32, jitter: f32) -> f32 {
    let occupied = building_flag::flies_occupied(kind, workers);
    let lit = occupied && !(0.2..=0.8).contains(&(day + jitter));
    if lit {
        1.0
    } else {
        0.0
    }
}

/// The animal effect of a building record's race byte (0x0089DA20's tail): the dwarfs'
/// swinefarm shows pigs, the orcs' boarbreeding boars, every other race's farm cattle.
pub fn animal_effect(race: u8) -> &'static str {
    match race {
        2 => "Pig",
        5 => "Boar",
        _ => "Cow",
    }
}

/// One farm animal kind: its skin mesh, its idle clip and the clip's seconds per loop
/// (`object_effect_tests.lua`, "Animals"; `flics.cow/pig/boar` in `object_effect_mesh.lua`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AnimalKind {
    /// `Cow`: `figure_animal_cattle`, its own idle, 15 s.
    Cow,
    /// `Pig`: `figure_animal_swine_dirty` on the wildboar's idle (the swine ships none), 13 s.
    Pig,
    /// `Boar`: `figure_animal_wildboar_normal`, 13 s.
    Boar,
}

impl AnimalKind {
    /// The kind's slot in the models' array.
    pub fn slot(self) -> usize {
        match self {
            AnimalKind::Cow => 0,
            AnimalKind::Pig => 1,
            AnimalKind::Boar => 2,
        }
    }

    /// `(mesh, clip, range)` of the kind's posed skin.
    pub fn files(self) -> (&'static str, &'static str, f32) {
        match self {
            AnimalKind::Cow => (
                "figure_animal_cattle",
                "figure_animal_cattle_normal_idle",
                15.0,
            ),
            AnimalKind::Pig => (
                "figure_animal_swine_dirty",
                "figure_animal_wildboar_normal_idle",
                13.0,
            ),
            AnimalKind::Boar => (
                "figure_animal_wildboar_normal",
                "figure_animal_wildboar_normal_idle",
                13.0,
            ),
        }
    }

    /// The animal `i` of 10 stands `offset` out of the bone along the bone's axes and is
    /// turned `turn` degrees about the vertical (the effect's `Translation` then `Rotation`).
    pub fn placement(self, pick: usize) -> ([f32; 3], f32) {
        // The Lua's `iAnimal` runs 1..=10; the `Choose` pick `p` (0..10) is animal `p + 1`.
        let i = (pick.min(HERD - 1) + 1) as f32;
        match self {
            AnimalKind::Cow => ([0.0, -1.5, 0.0], 150.0 + 6.0 * i),
            AnimalKind::Pig => ([0.0, 0.0, 0.0], 36.0 * i),
            AnimalKind::Boar => ([-0.8, 0.0, 0.0], -110.0 + 4.0 * i),
        }
    }
}

/// How many animals the effect chooses among (`nAnimals`, `object_effect_tests.lua`).
pub const HERD: usize = 10;

/// The animal the effect's `Choose{dim=kDrwDimParticle, path=kDrwPathRandom}` shows at one
/// bone (EFFECT-01-04/-05): the movie has one particle (`i/n = 0`), so the track reads
/// `hash((0 + seed) / 100)` and picks `floor(t * 10)`. The engine's seed is the instance's
/// handle, object depth, begin time and two pointer bytes; ours is the instance key (the
/// building and the bone) plus the depth term `10`, so a pick is stable per bone.
pub fn herd_pick(key: u32) -> usize {
    let seed = key as f32 + 10.0;
    let t = crate::effects::movie::hash01(seed / 100.0);
    ((t * HERD as f32).floor().max(0.0) as usize).min(HERD - 1)
}

/// The animal kind a building of `race` shows (`animal_effect`), as the models' key.
pub fn animal_kind(race: u8) -> AnimalKind {
    match animal_effect(race) {
        "Pig" => AnimalKind::Pig,
        "Boar" => AnimalKind::Boar,
        _ => AnimalKind::Cow,
    }
}

/// A renderer-space matrix (y up) of a mesh-space frame (game axes, z up): the y/z swap
/// conjugates the matrix, exactly what [`crate::std_camera::to_render`] does to points.
pub fn swap_yz(m: &Mat4) -> Mat4 {
    let p = |i: usize| match i {
        1 => 2,
        2 => 1,
        other => other,
    };
    let mut out = Mat4::IDENTITY;
    for (i, col) in m.0.iter().enumerate() {
        for (j, v) in col.iter().enumerate() {
            if let Some(row) = out.0.get_mut(p(i)).and_then(|r| r.get_mut(p(j))) {
                *row = *v;
            }
        }
    }
    out
}

/// A world matrix (column-major) as an effect frame (game space, z up): the frame's rows are
/// the matrix's columns.
fn frame_of(m: &Mat4) -> Frame {
    Frame {
        pos: [m.0[3][0], m.0[3][1], m.0[3][2]],
        rows: [
            [m.0[0][0], m.0[1][0], m.0[2][0]],
            [m.0[0][1], m.0[1][1], m.0[2][1]],
            [m.0[0][2], m.0[1][2], m.0[2][2]],
        ],
    }
}

/// A game-space turn by `angle` degrees about the vertical, the drawn body's convention
/// (`object_transform`: the game x/y axes turn by +angle; stored column-major).
pub fn turn_y(angle: f32) -> Mat4 {
    let (s, c) = angle.to_radians().sin_cos();
    Mat4([
        [c, s, 0.0, 0.0],
        [-s, c, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

/// The game-space frame of a building of `kind` on `cell`, turned by `angle` degrees: the
/// anchor cell's ground (sunk like the drawn body) with the footprint's mesh offset
/// ([`crate::objects::building_transform`] in game axes).
pub fn building_frame<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    kind: u8,
    cell: Cell,
    angle: u16,
) -> Mat4 {
    use crate::objects::OBJECT_SINK;
    let ground = f32::from(world.height(cell)) * HEIGHT_UNIT;
    let (dx, dy) = world.building_mesh_offset(u32::from(kind), angle);
    let mut at = turn_y(f32::from(angle));
    at.0[3] = [
        f32::from(cell.x) * CELL_SIZE + dx * CELL_SIZE,
        f32::from(cell.y) * CELL_SIZE + dy * CELL_SIZE,
        ground - OBJECT_SINK,
        1.0,
    ];
    at
}

/// Whether the effect pass plays a building's state slots at all (the drawn state's bit 2,
/// "standing, complete": the flags' own test): a building with an owner, complete and alive.
pub fn plays_slots(record: &sf_game::rts::construction::BuildingRecord) -> bool {
    record.owner != NO_OWNER && record.is_complete() && record.health > 0
}

/// [`plays_slots`] on a building as the view hands it out.
pub fn snap_plays_slots(b: &BuildingSnap) -> bool {
    b.owner != NO_OWNER && b.is_complete() && b.health > 0
}

/// [`building_frame`] as an effect [`Frame`]: the frame a building's **sub-object** effects
/// hang from (`ElementSubObject` on the building's own draw object, `object_building_init.lua`
/// `AttachEffect`).
pub fn building_effect_frame<W: TerrainView + PlacedView + ?Sized>(
    world: &W,
    kind: u8,
    cell: Cell,
    angle: u16,
) -> Frame {
    frame_of(&building_frame(world, kind, cell, angle))
}

/// One effect `object_building_init.lua` hangs on a building kind (`AttachEffect`, [lua] its
/// lines 114-119): which building kind, the effect object it saves under a name, and the offset
/// the script's wrapper moves it by (the wrapper is `NewObject{subobject, movie=Translation}`,
/// a fixed translation in the building's own frame; the script's own rows carry their offsets
/// inside their movies).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubObjectEffect {
    /// The `sql_building` kind the effect is attached to.
    pub kind: u8,
    /// The effect's `EffectSave` name (the row's).
    pub name: &'static str,
    /// The effect's object (`EffectLibrary::named`).
    pub effect: crate::effects::ObjectId,
    /// The `AttachEffect` offset, in the building's frame (game axes, z up); `[0; 3]` without
    /// one.
    pub offset: [f32; 3],
}

/// The shipped `AttachEffect` rows of `object_building_init.lua` (114-119), in its order: the
/// temple of light's turning crystal (17, `Temple`), the Soulforger's crystals (166 black,
/// 165 green; both on the same fountain mesh), and the undead spawns' fog (153 grave at its
/// own origin, 148 crypt three down). The three other rows of that script are not these: it
/// registers the building's own `kDrwBuildingEffect*` slots (the fire, the smoke, the flags,
/// the lanterns), which are [`bones`]' lists.
pub const SUB_OBJECT_EFFECTS: [(u8, &str, [f32; 3]); 5] = [
    (17, "Temple", [0.0, 0.0, 0.0]),
    (166, "SoulforgerCrystal", [0.0, 0.0, 0.0]),
    (165, "SoulforgerCrystalGreen", [0.0, 0.0, 0.0]),
    (153, "MiniFog", [0.0, 0.0, 0.0]),
    (148, "MiniFog", [0.0, -3.0, 0.0]),
];

/// [`SUB_OBJECT_EFFECTS`] resolved in the effect library, by building kind: the effects every
/// drawn building of that kind carries for its whole life. A name the shipped scripts do not
/// save is left out (with the library's own note appended by the caller's load).
pub fn sub_object_effects(
    lib: &crate::effects::EffectLibrary,
) -> BTreeMap<u8, Vec<SubObjectEffect>> {
    let mut out: BTreeMap<u8, Vec<SubObjectEffect>> = BTreeMap::new();
    for (kind, name, offset) in SUB_OBJECT_EFFECTS {
        let Some(effect) = lib.named(name) else {
            continue;
        };
        out.entry(kind).or_default().push(SubObjectEffect {
            kind,
            name,
            effect,
            offset,
        });
    }
    out
}

/// A building burns over this damage fraction (25 %; the owner's rule).
pub const BURN_ABOVE: f32 = 0.25;

/// The flame's power (the effect pass 0x0089DA20, slot 0): the whole-percent damage
/// `100 - health * 100 / max`, over 100; 0 for an undamaged building (no flame).
pub fn flame_power(health: u16, max: u16) -> f32 {
    let max = u32::from(max).max(1);
    let damage = 100u32.saturating_sub(u32::from(health) * 100 / max);
    damage as f32 / 100.0
}

/// The flame slot's power for an object with `health` of `max` left, or `None` while it does
/// not burn: alive (`health > 0`) and more than [`BURN_ABOVE`] damaged. The one rule every
/// burning thing shares - buildings and held monuments alike (owner 2026-11-21: an attacked
/// monument burns like an attacked building).
pub fn burning_power(health: u16, max: u16) -> Option<f32> {
    let power = flame_power(health, max);
    (power > BURN_ABOVE && health > 0).then_some(power)
}

/// The construction dust's power (RENDER-01-77, slot 2 `Build`): the builders at
/// work on the site times 0.3, at most 1. `None` with nobody at work (power 0 draws nothing:
/// the effect's colour runs on its power).
pub fn build_power(builders: usize) -> Option<f32> {
    (builders > 0).then(|| (builders.min(4) as f32 * 0.3).min(1.0))
}

/// The building effect slots that ride the effects pass at the day fraction `day`
/// (`0..1` from midnight): every standing building's race lantern at each `light ..` bone
/// (power 1 lit at night, 0 the day lantern) and its working smoke at each `smoke ..` bone.
/// `bones_of` carries the kinds' effect bones ([`bones`]). `falling` holds the buildings that
/// fell under attack and still sink: their record's index and how far the drawn body has sunk
/// (world units); a fallen building **keeps burning** while it sinks - its damage is 100 %, so
/// the flame burns at power 1 and drops with the body (DOC-11; the effect pass 0x0089DA20 plays
/// the flame from the drawn state's own bit, and the sink is the same draw's other branch).
pub fn scene_effects<W: RenderWorld + ?Sized>(
    world: &W,
    bones_of: &BTreeMap<u8, Bones>,
    day: f32,
    falling: &BTreeMap<u16, f32>,
) -> Vec<SceneEffect> {
    let mut out = Vec::new();
    let records: Vec<BuildingSnap> = world.buildings().collect();
    for record in &records {
        let id = record.id;
        let kind = kind8(record.kind);
        // Slot 2 (RENDER-01-77): a site with work left raises the `Build` dust at
        // the centre of its body's box while builders strike it (0x0089D5D0).
        if record.owner != NO_OWNER && !record.is_complete() && record.health > 0 {
            if let Some(power) = build_power(usize::from(record.builders)) {
                out.push(SceneEffect {
                    effect: "Build",
                    frame: fall_frame(world, kind, record.cell, record.angle, bones_of.get(&kind)),
                    cell: record.cell,
                    power,
                    window: None,
                    key: id * 64 + 62,
                });
            }
        }
        if !snap_plays_slots(record) {
            continue;
        }
        let Some(bones) = bones_of.get(&kind) else {
            continue;
        };
        let base = building_frame(world, kind, record.cell, record.angle);
        // The lights: slot `race + 7`, power 1 lit, 0 the day lantern.
        // A faction's building wears its engine race's lantern and plays its engine building's
        // role (FACTION-01).
        if let Some(name) = light_effect(world.engine_race(record.race)) {
            let jitter = light_jitter(id as u16);
            let power = light_power(
                kind8(u32::from(world.engine_building(kind))),
                record.workers,
                day,
                jitter,
            );
            for (n, bone) in bones.light.iter().enumerate() {
                out.push(SceneEffect {
                    effect: name,
                    frame: frame_of(&(base * *bone)),
                    cell: record.cell,
                    power,
                    window: None,
                    key: id * 64 + n as u32,
                });
            }
        }
        // The flame: slot 0 at every `destroy ..` bone, power = the damage percent / 100
        // (0x0089DA20: `100 - life * 100 / max`, played while it is not 0).
        // It burns over 25 % damage (the owner's rule, derived from the files; worldfx-r47).
        if let Some(power) = burning_power(record.health, record.max_health) {
            for (n, bone) in bones.destroy.iter().take(16).enumerate() {
                out.push(SceneEffect {
                    effect: "BuildingFire",
                    // Upright: the bone frames are turned 90 degrees (their z axis lies flat)
                    // and a flame rises on the world's vertical from the bone's position.
                    frame: Frame::at(frame_of(&(base * *bone)).pos),
                    cell: record.cell,
                    power,
                    window: None,
                    key: id * 64 + 48 + n as u32,
                });
            }
        }
        // Slot 1 (RENDER-01-78): while the flame's damage is over 25 % the pass
        // also plays `BuildingFireSound` (`NoEffect` with the loop `object_house_burn`) at the
        // building's own frame.
        if burning_power(record.health, record.max_health).is_some() {
            out.push(SceneEffect {
                effect: "BuildingFireSound",
                frame: frame_of(&base),
                cell: record.cell,
                power: 1.0,
                window: None,
                key: id * 64 + 63,
            });
        }
        // The smoke: slot 3 while the building works.
        if record.flags & building_flags::WORKING != 0 {
            for (n, bone) in bones.smoke.iter().enumerate() {
                out.push(SceneEffect {
                    effect: "PlasmaSmoke",
                    // Upright like the flame: the bone frames lie turned, the smoke rises on
                    // the world's vertical from the bone's position (fx2-r60).
                    frame: Frame::at(frame_of(&(base * *bone)).pos),
                    cell: record.cell,
                    power: 1.0,
                    window: None,
                    key: id * 64 + 32 + n as u32,
                });
            }
        }
    }
    // A building that fell under attack keeps burning while its body sinks (DOC-11): the flame
    // is still the draw's slot 0 and its power the damage percent - 100 - so it burns at 1. The
    // body it burns on is dropping, so the flame's bone frames drop with it.
    for (id, drop) in falling {
        let Some(record) = records.iter().find(|r| r.id == u32::from(*id)) else {
            continue;
        };
        let kind = kind8(record.kind);
        let Some(bones) = bones_of.get(&kind) else {
            continue;
        };
        let base = building_frame(world, kind, record.cell, record.angle);
        for (n, bone) in bones.destroy.iter().take(16).enumerate() {
            let mut at = frame_of(&(base * *bone)).pos;
            at[2] -= *drop;
            out.push(SceneEffect {
                effect: "BuildingFire",
                frame: Frame::at(at),
                cell: record.cell,
                power: 1.0,
                window: None,
                key: (*id as u32) * 64 + 48 + n as u32,
            });
        }
    }
    out
}

/// The farm animals the scene poses as nodes (the effects pass skips skins): one animal kind
/// per race, ten per `animal ..` bone, each posed on absolute time with its `i * range / 10`
/// phase. The animals of one phase share a scene mesh (the pose is the same), so a farm's
/// ten differ and two farms' same-phase animals walk their clip together.
#[derive(Default)]
pub struct BuildingAnimals {
    /// The three models: `None` until first asked for, `Some(None)` when they do not load.
    pub(crate) models: Option<Option<[Option<AnimalModel>; 3]>>,
    /// Nodes of retired herds, by scene mesh, ready to be shown again for the same pick.
    pub(crate) free: BTreeMap<usize, Vec<usize>>,
    /// The scene mesh of each (kind, phase); textures upload once per mesh, ten per kind.
    pub(crate) mesh_of: BTreeMap<(AnimalKind, usize), usize>,
    /// The animals placed per building: what they were placed for, and per bone the ten
    /// nodes' transforms.
    pub(crate) placed: BTreeMap<u16, PlacedAnimals>,
    /// The pose frame last uploaded (1/30 s).
    pub(crate) frame: u32,
}

/// What a building's animals were placed for: its kind, cell, angle and race.
pub(crate) type AnimalKey = (u8, Cell, u16, u8);

pub(crate) struct PlacedAnimals {
    pub(crate) key: AnimalKey,
    /// Per animal bone, the one node the effect's `Choose` shows and its pick (`0..10`).
    pub(crate) bones: Vec<(usize, usize)>,
}

impl BuildingAnimals {
    /// How many buildings show animals now, and how many animal nodes they fill
    /// (the scenario probe).
    pub fn counts(&self) -> (usize, usize) {
        (
            self.placed.len(),
            self.placed.values().map(|p| p.bones.len()).sum(),
        )
    }
}

/// A farm animal's figure model: the animal skin built the way the figure renderer builds it (the
/// `.bsi` skin binding, up to four bones with byte weights, the clip's track `i` on bone `i`),
/// posed by the animal's own idle clip. The building's animal bone only places it.
pub(crate) struct AnimalModel {
    model: FigureModel,
    /// The textures the scene copies into each phase's mesh.
    pub(crate) textures: Vec<TextureData>,
    /// The seconds the effect stretches one loop of the idle over.
    range: f32,
}

impl AnimalModel {
    /// Load the animal of `kind` (`None` when a file is missing or it ships no idle).
    pub(crate) fn load(art: &Art, kind: AnimalKind) -> Option<AnimalModel> {
        let (mesh, clip, range) = kind.files();
        // The clip's library: the clip's name without its `_idle`.
        let animset = clip.strip_suffix("_idle").unwrap_or(clip).to_string();
        let recipe = crate::art::Recipe {
            meshes: vec![mesh.to_string()],
            animset,
            attachments: Vec::new(),
            carry: Vec::new(),
            grip: Grip::default(),
            body_scale: 100,
            select_size: 120, // `default` in the library's ShadowSize table: an animal body
            additional_skins: false,
        };
        let mut model = FigureModel::load(art, &recipe).ok()?;
        model.clip_duration(ClipKind::Idle)?;
        let textures = std::mem::take(&mut model.textures);
        Some(AnimalModel {
            model,
            textures,
            range,
        })
    }

    pub(crate) fn materials(&self) -> Vec<Material> {
        self.model.materials.clone()
    }

    /// A scene mesh of the animal (posed at 0), named `name`.
    pub(crate) fn instance(&self, name: &str) -> Mesh {
        let mut mesh = self.model.mesh.clone();
        mesh.name = name.to_string();
        mesh.skin = None;
        mesh.vertices = self.pose(0.0);
        mesh
    }

    /// The animal posed `seconds` into the effect's loop: the idle stretched over `range`.
    pub(crate) fn pose(&self, seconds: f32) -> Vec<Vertex> {
        let duration = self.model.clip_duration(ClipKind::Idle).unwrap_or(0.0);
        let phase = if seconds.is_finite() && self.range > 0.0 {
            seconds.rem_euclid(self.range) / self.range
        } else {
            0.0
        };
        self.model
            .pose(Some(ClipKind::Idle), phase * duration, MESH_FORWARD_YAW)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// RENDER-01-77: the construction dust's power is the builders at work times
    /// 0.3, at most 1, and nobody at work draws none.
    #[test]
    fn the_build_dust_grows_with_the_builders() {
        assert_eq!(build_power(0), None);
        assert!((build_power(1).unwrap_or(0.0) - 0.3).abs() < 1e-6);
        assert!((build_power(3).unwrap_or(0.0) - 0.9).abs() < 1e-6);
        assert_eq!(build_power(4), Some(1.0));
        assert_eq!(build_power(200), Some(1.0));
    }

    #[test]
    fn a_building_burns_only_over_a_quarter_damage() {
        let burns = |health, max| flame_power(health, max) > BURN_ABOVE && health > 0;
        assert!(!burns(100, 100));
        assert!(!burns(75, 100), "exactly 25 % damage does not burn");
        assert!(burns(74, 100));
        assert!(!burns(0, 100), "a destroyed building does not burn");
    }

    #[test]
    fn the_flame_power_is_the_damage_percent() {
        assert_eq!(flame_power(100, 100), 0.0);
        assert!((flame_power(70, 100) - 0.30).abs() < 1e-6);
        assert!((flame_power(1, 100) - 0.99).abs() < 1e-6);
        assert_eq!(flame_power(0, 0), 1.0);
    }

    #[test]
    fn the_bone_prefixes_sort_into_the_lists() {
        // The real bone names (probe over the install's building `.bor`s).
        assert_eq!(slot_list("Bip Bone light 02"), Some("light"));
        assert_eq!(slot_list("Bip bone light 01"), Some("light"));
        assert_eq!(slot_list("Bip Bone light07"), Some("light"));
        assert_eq!(slot_list("Bip Bone smoke01"), Some("smoke"));
        assert_eq!(slot_list("Bip Bone smoke 02"), Some("smoke"));
        assert_eq!(slot_list("Bip Bone smoke"), Some("smoke"));
        assert_eq!(slot_list("Bip Bone animal01"), Some("animal"));
        assert_eq!(slot_list("Bip Bone animal 03"), Some("animal"));
        // The other lists' prefixes and plain bones join none of these three.
        assert_eq!(slot_list("Bip Bone flag 01"), None);
        // (fx-r60: `Destroy` is list 1, where the damaged building's flame burns.)
        assert_eq!(slot_list("Bip Bone Destroy 01"), Some("destroy"));
        assert_eq!(slot_list("Bip Bone Spine"), None);
        // A prefix must open the name (the engine compares the first letters).
        assert_eq!(slot_list("Bip Bone spotlight"), None);
    }

    #[test]
    fn the_race_names_the_light_effect_and_the_animal() {
        assert_eq!(light_effect(1), Some("BuildingLightHuman"));
        assert_eq!(light_effect(2), Some("BuildingLightDwarf"));
        assert_eq!(light_effect(3), Some("BuildingLightElf"));
        assert_eq!(light_effect(4), Some("BuildingLightTroll"));
        assert_eq!(light_effect(5), Some("BuildingLightOrc"));
        assert_eq!(light_effect(6), Some("BuildingLightDarkelf"));
        // Race 0's slot 7 `Light` is not registered.
        assert_eq!(light_effect(0), None);
        assert_eq!(animal_effect(2), "Pig");
        assert_eq!(animal_effect(5), "Boar");
        assert_eq!(animal_effect(1), "Cow");
        assert_eq!(animal_effect(6), "Cow");
    }

    #[test]
    fn the_light_is_lit_at_night_for_occupied_buildings_only() {
        // A tower (13) is always "occupied": lit outside 0.2..0.8, day lantern inside.
        assert_eq!(light_power(13, 0, 0.0, 0.0), 1.0);
        assert_eq!(light_power(13, 0, 0.9, 0.0), 1.0);
        assert_eq!(light_power(13, 0, 0.5, 0.0), 0.0);
        // The jitter moves the edge about a minute either way.
        assert_eq!(light_power(13, 0, 0.195, 0.01), 0.0);
        assert_eq!(light_power(13, 0, 0.195, -0.01), 1.0);
        // A worker building (4, the sawmill) without workers shows the day lantern all night.
        assert_eq!(light_power(4, 0, 0.0, 0.0), 0.0);
        assert_eq!(light_power(4, 1, 0.0, 0.0), 1.0);
    }

    #[test]
    fn the_jitter_is_small_and_stable() {
        for index in [0u16, 1, 2, 999, 500] {
            let j = light_jitter(index);
            assert!((-0.01..=0.01).contains(&j), "index {index}: {j}");
        }
        assert_eq!(light_jitter(7), light_jitter(7));
    }

    #[test]
    fn the_animal_placements_are_the_effects_numbers() {
        // Cow: 1.5 out at 150 + 6 i degrees; pig turned 36 i; boar 0.8 out at -110 + 4 i.
        // Pick p is the Lua's animal p + 1.
        assert_eq!(AnimalKind::Cow.placement(0), ([0.0, -1.5, 0.0], 156.0));
        assert_eq!(AnimalKind::Cow.placement(9), ([0.0, -1.5, 0.0], 210.0));
        assert_eq!(AnimalKind::Pig.placement(4), ([0.0, 0.0, 0.0], 180.0));
        assert_eq!(AnimalKind::Boar.placement(0), ([-0.8, 0.0, 0.0], -106.0));
        assert_eq!(AnimalKind::Boar.placement(9), ([-0.8, 0.0, 0.0], -70.0));
    }

    #[test]
    fn one_animal_per_bone_picked_by_the_engines_hash() {
        let mut seen = std::collections::BTreeSet::new();
        for key in 0..400u32 {
            let p = herd_pick(key);
            assert!(p < HERD);
            assert_eq!(p, herd_pick(key));
            seen.insert(p);
        }
        assert_eq!(seen.len(), HERD);
    }

    #[test]
    fn the_axis_swap_moves_y_into_z() {
        // A mesh-space offset (0, -1.5, 0) becomes the renderer's (0, 0, -1.5); a turn about
        // the game vertical stays a turn about the renderer vertical.
        let t = Mat4::from_translation(Vec3::new(0.0, -1.5, 0.0));
        let r = swap_yz(&t);
        assert_eq!(r.0[3], [0.0, 0.0, -1.5, 1.0]);
        let turn = swap_yz(&turn_y(90.0));
        let x = turn.transform_point(Vec3::new(1.0, 0.0, 0.0));
        // The game's +x turns into the game's +y, which is the renderer's +z.
        assert!(
            (x.x - 0.0).abs() < 1e-5 && (x.z - 1.0).abs() < 1e-5,
            "{x:?}"
        );
        // And a world matrix back through the swap reads as an effect frame again.
        let f = frame_of(&swap_yz(&turn));
        assert!(f.rows[0][0].abs() - 0.0 < 1e-5);
    }
}
