// SPDX-License-Identifier: GPL-3.0-or-later
//! One effect instance at one moment: the object tree walked, each movie's particles placed and
//! coloured, and the elements emitted (EFFECT-01-08..10).
//!
//! The walk follows the engine's (0x008AA610 for an object, 0x008AD1F0 / 0x008AD8B0 for its
//! movie's particles, 0x008AD680 for an element):
//! 1. the object hangs on its parent's frame; on a figure target a bone other than the root
//!    moves it to that bone (position only unless `kDrwCsBone`), `kDrwCsObject` takes the
//!    figure's turn, `kDrwCsSwap` uses the source figure instead;
//! 2. `kDrwCsAim` / `kDrwCsProjectile` / `kDrwCsSpan` put it on the line from the source's bone
//!    to where step 1 put it: aimed along its y axis, flying along the line over the effect's
//!    time, or stretched over it; `kDrwCsWorld` drops the turn and keeps the scale;
//!    `kDrwCsFloor` puts it on the ground;
//! 3. with a movie, each particle `i` of `n` gets the movie's colour times the parent's and the
//!    frame its transform tracks build (last track first), and the elements are drawn in
//!    `parent * particle` (all of them, or the one the choose track picks); without a movie
//!    the elements are drawn in the object's frame.

use super::library::{restriction, EffectLibrary, Element, ObjectId};
use super::movie::{apply, colour_value, parameter, Frame, Moment, Shape, TrackKind};
use crate::figure_model::BoneLookup;

/// Bones an effect can hang on (`kDrwBone*`: root, main, chest, head, crown, the hands, palms,
/// finger tips, knees, feet, shoulders, elbows, thighs).
pub const BONE_COUNT: usize = 21;

/// The bone source a cue names by text, `bonesource="Shoot"` (RENDER-02-17). The engine keeps
/// every bone source as a name - a `kDrwBone*` number becomes its name from the bone-name table
/// (0x007CD900 -> 0x008AAD10, table 0x00D7B318), a string is kept as given (0x007CD860 ->
/// 0x008AAD30). A bone is found by its name in a skeleton (0x008B69D0, as 0x008B6930 does for
/// the `kDrwBone*` names); a name the skeleton lacks gives the node's own origin (0x008B6930's
/// miss path). The caller that resolves a cue's bone source is unread. Only the towers'
/// skeletons carry `Bip Bone Shoot` (12 shipped `.bor`s, all `building_*_tower_*`), so a tower
/// shot's source is the tower's bone (ours: the shooter carries it, [`Anchor::shoot`]).
pub const BONE_SHOOT: u8 = 0xFE;

/// The skeleton bone each `kDrwBone*` names (0x0053C550; matched at the end of a bone's name,
/// `Bip01 Pelvis`). Row 4 is the table's own `Crown`, which **no shipped skeleton carries**; the
/// anchor resolves that index positionally ([`BONE_LOOKUPS`], 0x008B6930).
pub const BONE_NAMES: [&str; BONE_COUNT] = [
    "Footsteps",
    "Pelvis",
    "Spine1",
    "Head",
    "Crown",
    "R Hand",
    "L Hand",
    "R Finger1",
    "L Finger1",
    "R Finger12",
    "L Finger12",
    "R Calf",
    "L Calf",
    "R Foot",
    "L Foot",
    "R UpperArm",
    "L UpperArm",
    "R ForeArm",
    "L ForeArm",
    "R Thigh",
    "L Thigh",
];

/// The `kDrwBone*` row `Head` sits at (the bone-name table 0x00D7B318, entry 3 at 0x00D7B348).
pub const BONE_HEAD: u8 = 3;

/// The `kDrwBone*` row `kDrwBoneCrown`: it names no bone of its own. 0x008B6930 branches on the
/// index, looks entry 3 (`Head`) up in the figure's own skeleton and takes **the bone after it**
/// (the found index plus one). No shipped `.bor` carries a bone named `Crown` (0 of 400 sampled;
/// 229 carry `Head`), so every crown-anchored effect - the talk marks, the halo, the mental
/// cast's rings, Hypno, the necromancer's skulls, the spark cluster - hung on a height share.
pub const BONE_CROWN: u8 = 4;

/// How each `kDrwBone*` index finds its bone in a skeleton (0x008B6930): the table's own name
/// (0x008B69D0, matched at the end of a bone's name), except [`BONE_CROWN`], which the engine
/// resolves as the bone after `Head`.
pub const BONE_LOOKUPS: [BoneLookup<'static>; BONE_COUNT] = [
    BoneLookup::Name(BONE_NAMES[0]),
    BoneLookup::Name(BONE_NAMES[1]),
    BoneLookup::Name(BONE_NAMES[2]),
    BoneLookup::Name(BONE_NAMES[3]),
    // `kDrwBoneCrown`: the engine looks entry 3 (`Head`) up and takes the bone after it.
    BoneLookup::After(BONE_NAMES[3]),
    BoneLookup::Name(BONE_NAMES[5]),
    BoneLookup::Name(BONE_NAMES[6]),
    BoneLookup::Name(BONE_NAMES[7]),
    BoneLookup::Name(BONE_NAMES[8]),
    BoneLookup::Name(BONE_NAMES[9]),
    BoneLookup::Name(BONE_NAMES[10]),
    BoneLookup::Name(BONE_NAMES[11]),
    BoneLookup::Name(BONE_NAMES[12]),
    BoneLookup::Name(BONE_NAMES[13]),
    BoneLookup::Name(BONE_NAMES[14]),
    BoneLookup::Name(BONE_NAMES[15]),
    BoneLookup::Name(BONE_NAMES[16]),
    BoneLookup::Name(BONE_NAMES[17]),
    BoneLookup::Name(BONE_NAMES[18]),
    BoneLookup::Name(BONE_NAMES[19]),
    BoneLookup::Name(BONE_NAMES[20]),
];

/// The bones the effect data names by text beyond the `kDrwBone*` rows: `Shoot`, the towers' bone
/// (`bonesource="Shoot"` and `bone="Shoot"`, RENDER-02-17, EFFECT-02-10). The engine keeps every
/// bone as a name and resolves it against the parent's skeleton; ours carries these as codes the
/// effect drawing knows.
pub const NAMED_BONES: [(&str, u8); 1] = [("Shoot", BONE_SHOOT)];

/// The first code of a bone the effect data names by a text no `kDrwBone*` row and no
/// [`NAMED_BONES`] entry carries (`"tail02"`, `"bone41"`, `"wing_elbow_l"`). The engine keeps such a
/// bone as its name and finds it in the parent's skeleton (0x007CD710 -> 0x008AACB0 keeps the text,
/// 0x008B69D0 looks it up); ours numbers the distinct names the scripts give in the order they
/// appear ([`super::EffectLibrary::skeleton_bone_names`]) from this code on, and an [`Anchor`]
/// carries each name's place in the figure's own skeleton ([`Anchor::named`]).
pub const SKELETON_BONE_BASE: u8 = 0x80;

/// How many such names fit below [`BONE_SHOOT`].
pub const SKELETON_BONE_MAX: usize = (BONE_SHOOT - SKELETON_BONE_BASE) as usize;

/// A bone named by text, as `SetBone`/`SetBoneSource` take it (0x007CD710 -> 0x008AACB0 keeps the
/// name): a `kDrwBone*` row's own name (0x0053C550's table, matched at the end of a skeleton
/// bone's name, `Bip01 Pelvis`) or one of [`NAMED_BONES`]. A name none of them carries keeps bone
/// 0, the node's origin - the engine's lookup miss (0x008B6930 for a figure, 0x008BEE80 for a
/// building).
pub fn bone_named(name: &str) -> u8 {
    known_bone(name).unwrap_or(0)
}

/// [`bone_named`] without the miss: `None` when neither a `kDrwBone*` row nor [`NAMED_BONES`]
/// carries the name, so the library can keep it as a skeleton name ([`SKELETON_BONE_BASE`]).
pub fn known_bone(name: &str) -> Option<u8> {
    let lowered = name.trim().to_ascii_lowercase();
    if let Some(i) = BONE_NAMES
        .iter()
        .position(|n| lowered.ends_with(&n.to_ascii_lowercase()))
    {
        return Some(i as u8);
    }
    NAMED_BONES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name.trim()))
        .map(|(_, bone)| *bone)
}

/// A figure an effect hangs on or starts from.
#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    /// The figure's feet and turn, game space (z up).
    pub root: Frame,
    /// Each bone's position in the figure's own space (unturned, from the feet); `None` falls
    /// back to a share of the figure's height.
    pub bones: [Option<[f32; 3]>; BONE_COUNT],
    /// The figure's height, for bones the model does not name.
    pub height: f32,
    /// The figure's size (the diagonal of its bounding box, `kDrwDimTargetSize`).
    pub size: f32,
    /// The `Shoot` bone in the world ([`BONE_SHOOT`]): a tower's shooter carries its tower's;
    /// `None` for every other figure (the name is not in its skeleton: the node's origin).
    pub shoot: Option<[f32; 3]>,
    /// The bones the effect data names by text ([`SKELETON_BONE_BASE`] on, in the library's
    /// order), each in the figure's own space; `None` (or a short list) where the figure's
    /// skeleton lacks the name. Filled only for a figure that carries an effect naming one.
    pub named: Vec<Option<[f32; 3]>>,
}

impl Anchor {
    /// A figure standing at `root` with no skeleton: bones at shares of `height`.
    pub fn standing(root: Frame, height: f32) -> Anchor {
        Anchor {
            root,
            bones: [None; BONE_COUNT],
            height,
            size: height.max(0.1),
            shoot: None,
            named: Vec::new(),
        }
    }

    /// Bone `bone` in the figure's own space.
    pub fn bone_local(&self, bone: u8) -> [f32; 3] {
        if bone == BONE_SHOOT {
            // The named bone has no place in a figure's own skeleton: the node's origin.
            return [0.0; 3];
        }
        if bone >= SKELETON_BONE_BASE {
            // A bone named by text: its place in this figure's skeleton, else the engine's
            // lookup miss (0x008B69D0 finds nothing): the node's origin.
            return self
                .named
                .get(usize::from(bone - SKELETON_BONE_BASE))
                .copied()
                .flatten()
                .unwrap_or([0.0; 3]);
        }
        if let Some(Some(p)) = self.bones.get(usize::from(bone)) {
            return *p;
        }
        // Shares of the height for a figure without a skeleton (draft).
        let share = match bone {
            0 => 0.0,
            1 => 0.5,
            2 => 0.7,
            3 => 0.88,
            4 => 1.0,
            5..=10 => 0.5,
            11 | 12 => 0.27,
            13 | 14 => 0.03,
            15 | 16 => 0.8,
            17 | 18 => 0.62,
            _ => 0.45,
        };
        [0.0, 0.0, self.height * share]
    }

    /// Bone `bone` in the world.
    pub fn bone_world(&self, bone: u8) -> [f32; 3] {
        match (bone, self.shoot) {
            (BONE_SHOOT, Some(at)) => at,
            _ => self.root.point(self.bone_local(bone)),
        }
    }
}

/// Where an effect is.
#[derive(Clone, Debug, PartialEq)]
pub enum Placement {
    Figure(Box<Anchor>),
    /// A map position or an object, with its turn.
    Point(Frame),
}

impl Placement {
    fn root(&self) -> Frame {
        match self {
            Placement::Figure(a) => a.root,
            Placement::Point(f) => *f,
        }
    }

    fn anchor(&self) -> Option<&Anchor> {
        match self {
            Placement::Figure(a) => Some(a),
            Placement::Point(_) => None,
        }
    }

    fn bone_world(&self, bone: u8) -> [f32; 3] {
        match self {
            Placement::Figure(a) => a.bone_world(bone),
            Placement::Point(f) => f.pos,
        }
    }
}

/// One running effect.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectInstance {
    pub object: ObjectId,
    /// A number of its own (the random seed's part, EFFECT-01-05).
    pub key: u32,
    /// When it began and ends, seconds of the effect clock.
    pub begin: f32,
    pub end: f32,
    /// `0..=1`.
    pub power: f32,
    /// The fade of a stopped effect (`1` while it runs).
    pub alpha: f32,
    /// The record's own type and line (the `kGdEffect*` the cast chain added, RENDER-01-18),
    /// what the light keys a no-draw cue onto; 0 when the effect is the renderer's own.
    pub kind: u16,
    pub line: u16,
    pub target: Placement,
    pub source: Option<Placement>,
}

/// What an element puts on screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Draw<'a> {
    /// A camera-facing quad of the mesh's texture.
    Billboard {
        centre: [f32; 3],
        width: f32,
        height: f32,
        colour: [f32; 4],
        mesh: &'a str,
        /// The frame's heading ([`Frame::heading`]): the quad is rolled on screen by its
        /// difference to the camera's heading (EFFECT-01-06b).
        heading: f32,
    },
    /// The mesh in `frame`.
    Mesh {
        frame: Frame,
        colour: [f32; 4],
        mesh: &'a str,
    },
    /// The mesh laid on the ground under `frame`.
    Decal {
        frame: Frame,
        colour: [f32; 4],
        mesh: &'a str,
    },
}

/// How Lighting Extreme treats an effect instance's lights (ours, owner 2026-12-08,
/// `crate::xlight`, RENDER-01-R34-xlight34-2/-3).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LightClass {
    /// Standing where it is for as long as it burns (a map object's, a building's or a
    /// monument's effect): its lights go into the world light grid. Else they join the moving
    /// list.
    pub fixed: bool,
    /// A fire or a torch (a campfire, a torch, a burning building, a burning weapon): its light
    /// may cast shadows. A lantern casts none.
    pub fire: bool,
    /// The height (game space, z) of the top of the instance's flame: a standing or carried
    /// fire's light hangs at least there at Extreme (RENDER-01-R35-xlight35-1).
    pub flame_top: Option<f32>,
    /// The effect's data carries no light: one is derived from what it adds
    /// (RENDER-01-R36-xlight36-1, `super::glow`).
    pub derive: bool,
    /// A bank of haze ([`super::glow::HAZE`]): no light, nothing in the air.
    pub haze: bool,
    /// A flame we draw our own look on: it shows in the air (RENDER-01-R36-xlight36-3).
    pub flame: bool,
    /// The flicker the instance's lights take this frame (`super::glow::flicker`).
    pub flicker: Option<f32>,
    /// Where a derived light hangs (game space) when it must not move with the particles: a
    /// standing glow's or a fire's. `None`: the middle of what it draws.
    pub anchor: Option<[f32; 3]>,
    /// How high `anchor` hangs above the instance's place (0 without one): the derived light
    /// reaches the ground under it (RENDER-01-R37-xlight37-3).
    pub hang: f32,
    /// A spell's own effect (a cast's, a hit's, a tick's, a resolve's, a projectile's): at
    /// Lighting Extreme its data light gets the minimum reach and gain (ours, RENDER-02-19a).
    pub spell: bool,
}

/// How far above its root a fire effect's flame stands: the highest top of its visible
/// billboards over a few seconds of its own movie (RENDER-01-R35-xlight35-1). 0 for an effect
/// that draws none.
pub fn flame_top(lib: &EffectLibrary, object: ObjectId) -> f32 {
    let inst = EffectInstance {
        object,
        key: 1,
        begin: 0.0,
        end: 0.0,
        power: 1.0,
        alpha: 1.0,
        kind: 0,
        line: 0,
        target: Placement::Point(Frame::at([0.0; 3])),
        source: None,
    };
    let floor = |_: f32, _: f32| 0.0;
    let mut top = 0.0f32;
    for step in 0..24 {
        let mut out = Emitted::default();
        evaluate(lib, &inst, 2.0 + step as f32 * 0.17, &floor, &mut out);
        for draw in &out.draws {
            if let Draw::Billboard {
                centre,
                height,
                colour,
                ..
            } = draw
            {
                if colour[3] > 0.15 {
                    top = top.max(centre[2] + height * 0.5);
                }
            }
        }
    }
    top
}

/// Everything an instance emits at a moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Emitted<'a> {
    /// How Lighting Extreme treats the instance's lights; no other level reads it.
    pub light_class: LightClass,
    pub draws: Vec<Draw<'a>>,
    /// The target figure's tint (`TargetColor`), the product of every one that played.
    pub tint: Option<[f32; 4]>,
    /// The lights the effect's elements emit (a fireball's glow, EFFECT-01-01's
    /// `SetSphericalLight`), in game space.
    pub lights: Vec<LightDraw>,
    /// Drawn under the water: before the water surface, so the surface covers it (the fish
    /// deposits, drawn by the thing draw before the lakes; RENDER-01, render-r66). Set by the
    /// caller; the evaluation leaves it false.
    pub under_water: bool,
    /// A world light (a building's lantern, a chest's or a map object's light): its `Radiosity`
    /// halo draws (RENDER-02-18, liannonfx-r69), adding in gamma space like every adding part
    /// (EFFECT-02-06). Set by the caller **before** [`evaluate`]; the evaluation reads it.
    pub world_light: bool,
    /// The Modern light's brightness multiplier on this instance's lights (an elf or dark elf
    /// building lantern, FX-01-R33-elflight33-1). Set by the caller; the evaluation leaves it.
    pub lantern_boost: Option<f32>,
    /// The draws (indices into [`Self::draws`]) of the halos of a [`Self::world_light`] (the
    /// probe's count; their blend is every adding part's, EFFECT-02-06).
    pub world_halos: Vec<std::ops::Range<usize>>,
    /// The draws (indices into [`Self::draws`]) of an instance whose registered effect object
    /// casts a shadow (`CastShadow`, 0x008AA310): the engine redraws the whole object with the
    /// shadow technique, its sub-objects with it. Their solid mesh parts go into the sun's map
    /// (RENDER-01-79).
    pub shadow_draws: Vec<std::ops::Range<usize>>,
}

/// One light an effect element puts in the world (game space, z up): its centre, its reach in
/// world units and its colour (encoded rgb, alpha the instance's fade).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightDraw {
    pub pos: [f32; 3],
    pub range: f32,
    pub colour: [f32; 4],
}

/// The colour alpha that marks a step light (`near == far`, the engine's infinite falloff):
/// full light out to its reach, none past it (H5, RENDER-02-11). Its band is
/// `DISC_LIGHT..DISC_LIGHT + 0.5`, the ground pool's share of the reach riding above it
/// (0x008A8910, [`POOL_LIGHT`]). A falloff light without a pool carries 1.
pub const DISC_LIGHT: f32 = 2.0;

/// The colour alpha band base that marks a falloff light whose ground pool is stamped
/// (`POOL_LIGHT..POOL_LIGHT + 0.5`, the pool's share of the reach above it, the terrain
/// shader's decode): the same stamp the engine gives every effect light (0x008A8910 — the
/// sprite's half-size `sqrt(reach² − height²)` for a light hanging `0..reach` above its own
/// cell's ground, none otherwise). A light whose height is out of that window carries 1 and
/// lights no ground.
pub const POOL_LIGHT: f32 = 3.0;

/// The ground pool's alpha for a light at `pos` with `range`: `POOL_LIGHT` plus the share of
/// the reach the light's own-cell height leaves (`sqrt(reach² − h²) / reach`, 0x008A8910), or
/// 1.0 when the light hangs under the ground or at its reach and higher (no stamp).
pub fn stamped_alpha(pos: [f32; 3], range: f32, floor: &dyn Fn(f32, f32) -> f32) -> f32 {
    let pool = stamp_half_size(pos, range, floor);
    if pool > 0.0 {
        POOL_LIGHT + 0.5 * (pool / range)
    } else {
        1.0
    }
}

/// The float tolerance 0x008A8910 allows on both ends of its height gate (`FLT_EPSILON`).
const STAMP_TOLERANCE: f32 = 1.192_092_9e-7;

/// The half-size of the ground sprite the engine stamps for a light (0x008A8910): the height
/// is the light's z over the terrain *vertex* of its cell (`int(x / 1.4)`, `int(y / 1.4)`), not
/// the interpolated ground under it, and the stamp needs `-eps <= height <= reach + eps`; the
/// half-size is `sqrt(reach² - height²)`. 0 where the gate skips the stamp.
fn stamp_half_size(pos: [f32; 3], range: f32, floor: &dyn Fn(f32, f32) -> f32) -> f32 {
    let cell = crate::std_camera::CELL_SIZE;
    let vertex = |v: f32| (v / cell).trunc() * cell;
    let above = pos[2] - floor(vertex(pos[0]), vertex(pos[1]));
    if above < -STAMP_TOLERANCE || above - range > STAMP_TOLERANCE {
        return 0.0;
    }
    (range * range - above * above).max(0.0).sqrt()
}

/// Whether a spell record's cue gets lights the effect data does not carry (the flight's carried
/// light, the strike's flash, the resolve pool, the stub flash below; RENDER-02, ours). The
/// effect scripts' own `SetSphericalLight` atoms are always drawn; these invented pools lit the
/// ground white or green around every impact (G3, spellfx-r38: the owner's finding that the
/// impacts are wrong), so they are off. The standing flames of map objects are unaffected.
pub const INVENTED_SPELL_POOLS: bool = false;

/// The projectile's carried light alone (ours, light-r45: the owner's finding that spells do not
/// emit light). Of the invented pools above only the moving flight light is back - the strike,
/// resolve and stub pools that lit the ground white or green stay off.
pub const SPELL_FLIGHT_LIGHT: bool = true;

/// The spell's carried flight light (ours, draft, RENDER-02: the owner's round-31 decision —
/// a fired spell is a moving light source, its pool on the ground, its rim on the walls it
/// passes, even where the shipped movie carries no light atom of its own). `FLIGHT_RANGE` is the
/// pool's reach in world units; `FLIGHT_GAIN` scales the flight's own billboard colour into the
/// light's colour, capped at `FLIGHT_CAP` in *luminance* — the hue survives the cap, so the pool
/// reads orange (fire) or cold blue (frost) instead of the white flat a per-channel clamp gives.
/// The hit and burn cues' own light data, where a movie ships them, ride on top unchanged.
pub const FLIGHT_RANGE: f32 = 7.0;
pub const FLIGHT_GAIN: f32 = 2.2;
/// The carried light's luminance cap (the shader's own brightness scale sits over this one; a
/// flight pool caps the same window the shipped spell lights live in).
pub const FLIGHT_CAP: f32 = 1.35;
/// How much the carried light's colour rises over the flight's last frames (`FLIGHT_FLASH_END`
/// starts the rise): the short impact flash — it rides the flight's own hold at the landing and
/// is gone with it.
pub const FLIGHT_FLASH: f32 = 1.6;
/// Where along the flight the flash's rise starts (0 = cast, 1 = land).
pub const FLIGHT_FLASH_END: f32 = 0.55;
/// The flight record's own light (`SPAN` draws along the source-target line, so the strike
/// point is the line's target; the same palette probe and cap, and the instance's own fade is
/// the flash's shape).
pub const STRIKE_RANGE: f32 = 9.5;
pub const STRIKE_GAIN: f32 = 3.0;
/// The resolve cue's pool at the landing (ours, draft, RENDER-02): the flash the ball leaves
/// where the flight's own frames are over, over the cue's own bright billboards, gone with the
/// cue's own fade. A short pool and a modest gain: the ring is the flash, not a bonfire.
pub const RESOLVE_RANGE: f32 = 6.0;
pub const RESOLVE_GAIN: f32 = 1.3;
/// The palette luminance a resolve cue must reach to earn the pool (the dark scorch and smoke
/// decals do not glow; the ring and the fire pool do).
const RESOLVE_LUM: f32 = 0.12;

/// A standing flame's pool (**ours, round 33**, RENDER-02: the map's own fires — the gate
/// torches, the campfires, the monuments' flames — draw bright billboards and ship no light
/// atom of their own, so the flame's own palette lights its ground; the standing twin of the
/// flight's carried light, and the owner's round-31 decision carried over). The app's bridge
/// pushes these for the map's object effects at night.
pub const FLAME_RANGE: f32 = 6.0;
pub const FLAME_GAIN: f32 = 1.6;

/// The billboards' palette from `first_draw` on (ours, draft, RENDER-02): a saturation-weighted
/// mean — the flame's own colour leads the pool, a pale halo's only a quarter of a fully
/// saturated one's (weighted by alpha, 0.25 for a colourless part), so a fire's light reads the
/// flame's fire, not its glow's white. `None` where nothing draws a billboard.
pub fn billboard_palette(draws: &[Draw], first_draw: usize) -> Option<[f32; 3]> {
    let mut pool = [0.0f32; 3];
    let mut weight = 0.0f32;
    for draw in draws.iter().skip(first_draw) {
        if let Draw::Billboard { colour, .. } = draw {
            let sat = colour[..3]
                .iter()
                .fold(f32::MIN, |hi, v| hi.max(*v))
                .max(0.0)
                - colour[..3]
                    .iter()
                    .fold(f32::MAX, |lo, v| lo.min(*v))
                    .max(0.0);
            let w = colour[3].max(0.0) * (0.25 + 0.75 * sat.clamp(0.0, 1.0));
            for (slot, value) in pool.iter_mut().zip(&colour[..3]) {
                *slot += value.max(0.0) * w;
            }
            weight += w;
        }
    }
    (weight >= 0.02).then(|| pool.map(|v| v / weight))
}

/// The standing palette of a map-object effect (**ours, round 33**, RENDER-02): the same
/// saturation weighting as [`billboard_palette`], but over everything the effect draws — the
/// Bindstone's glow is a striped *mesh*, not a billboard, and the torches draw billboards. The
/// alpha-weighted mean keeps a faint part faint. `None` where nothing draws.
pub fn standing_palette(draws: &[Draw]) -> Option<[f32; 3]> {
    let mut pool = [0.0f32; 3];
    let mut weight = 0.0f32;
    for draw in draws {
        let colour = match draw {
            Draw::Billboard { colour, .. } => colour,
            Draw::Mesh { colour, .. } | Draw::Decal { colour, .. } => colour,
        };
        let sat = colour[..3]
            .iter()
            .fold(f32::MIN, |hi, v| hi.max(*v))
            .max(0.0)
            - colour[..3]
                .iter()
                .fold(f32::MAX, |lo, v| lo.min(*v))
                .max(0.0);
        let w = colour[3].max(0.0) * (0.25 + 0.75 * sat.clamp(0.0, 1.0));
        for (slot, value) in pool.iter_mut().zip(&colour[..3]) {
            *slot += value.max(0.0) * w;
        }
        weight += w;
    }
    (weight >= 0.02).then(|| pool.map(|v| v / weight))
}

/// One pool light from a palette (**ours, draft, RENDER-02**): the palette through `gain`, then
/// the hue-keeping luminance cap (`cap`) — a cap per channel would flatten a hot pool to white;
/// the pool keeps its colour (fire orange, frost blue, the bolt white).
pub fn pool_light(pos: [f32; 3], palette: [f32; 3], range: f32, gain: f32, cap: f32) -> LightDraw {
    let mut rgb = [palette[0] * gain, palette[1] * gain, palette[2] * gain];
    let lum = crate::math::luminance(rgb);
    if lum > cap {
        for slot in &mut rgb {
            *slot *= cap / lum;
        }
    }
    LightDraw {
        pos,
        range,
        colour: [rgb[0], rgb[1], rgb[2], 1.0],
    }
}

/// How a frame's flight effect reads (ours, draft, RENDER-02): a flier carries its light at
/// its own position, a strike flashes at the span's target end, neither carries.
#[derive(Clone, Copy, Debug)]
enum FlightKind {
    None,
    Flown([f32; 3]),
    Struck([f32; 3]),
}

/// How deep sub-objects may nest (the shipped trees are at most a few levels deep).
const MAX_DEPTH: u32 = 24;

/// The effect objects' recent positions for their global trails (EFFECT-01-21): the engine keeps
/// them in one table keyed by the movie's handle and the object's depth (0x0086BC80 pushes a
/// frame's time and position, trims the list to `SetGlobalTrailTime`'s seconds; 0x0086BDA0
/// interpolates it for the moment a particle draws).
#[derive(Default, Debug)]
pub struct Trails {
    /// `(the instance's key, the effect object, the depth)` -> samples oldest first.
    #[allow(clippy::type_complexity)]
    entries: std::collections::BTreeMap<(u32, u32, u32), Vec<(f32, [f32; 3])>>,
}

/// How many samples one trail keeps (ours: at 10 ticks a second the longest shipped buffer, 1.5 s,
/// is a few dozen; the cap only bounds a pathological clock).
const TRAIL_SAMPLES_MAX: usize = 512;

impl Trails {
    /// Push the object's position at `now`, keeping the history `seconds` long (0x0086BC80).
    /// A repeated clock replaces the last sample.
    pub fn push(&mut self, key: (u32, u32, u32), now: f32, pos: [f32; 3], seconds: f32) {
        if !now.is_finite() || !seconds.is_finite() || seconds <= 0.0 {
            return;
        }
        let list = self.entries.entry(key).or_default();
        // The engine drops the samples older than `now - seconds`; one older than that is kept
        // so the oldest moment still has a bracketing sample to interpolate from.
        let oldest = now - seconds;
        let keep = list.iter().rposition(|(t, _)| *t <= oldest).unwrap_or(0);
        if keep > 0 {
            list.drain(..keep);
        }
        match list.last_mut() {
            Some((t, p)) if *t == now => *p = pos,
            _ => list.push((now, pos)),
        }
        if list.len() > TRAIL_SAMPLES_MAX {
            let drop = list.len() - TRAIL_SAMPLES_MAX;
            list.drain(..drop);
        }
    }

    /// The position at `time`, interpolated between the two samples around it (0x0086BDA0);
    /// clamped to the ends. Ours: before the oldest sample the oldest holds - the engine returns
    /// the origin there (a one-frame glitch at an effect's start).
    pub fn at(&self, key: (u32, u32, u32), time: f32) -> Option<[f32; 3]> {
        let list = self.entries.get(&key)?;
        let (first, last) = (list.first()?, list.last()?);
        if time <= first.0 {
            return Some(first.1);
        }
        if time >= last.0 {
            return Some(last.1);
        }
        let after = list.partition_point(|(t, _)| *t < time);
        let (t1, p1) = *list.get(after)?;
        let (t0, p0) = *list.get(after.checked_sub(1)?)?;
        let span = t1 - t0;
        let u = if span > 0.0 { (time - t0) / span } else { 1.0 };
        Some([
            p0[0] + (p1[0] - p0[0]) * u,
            p0[1] + (p1[1] - p0[1]) * u,
            p0[2] + (p1[2] - p0[2]) * u,
        ])
    }

    /// Whether any history is kept for `key` (a test and probe convenience).
    pub fn len(&self, key: (u32, u32, u32)) -> usize {
        self.entries.get(&key).map_or(0, Vec::len)
    }

    /// Whether the store holds nothing.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The keys the store holds (a test convenience).
    pub fn keys(&self) -> Vec<(u32, u32, u32)> {
        self.entries.keys().copied().collect()
    }
}

struct Walk<'a, 'b> {
    lib: &'a EffectLibrary,
    inst: &'b EffectInstance,
    now: f32,
    floor: &'b dyn Fn(f32, f32) -> f32,
    out: &'b mut Emitted<'a>,
    /// The position histories of the movies' global trails, when the caller keeps them.
    trails: Option<&'b mut Trails>,

    /// Walk only the branches that carry a light (the impact light's template: its particles,
    /// decals and target tint are the template cue's own and are not drawn).
    lights_only: bool,
    /// The owner's colour a `kDrwDimPlayer` colour track reads (`Color{dim=kDrwDimPlayer}`, the
    /// hero's `Aura2` ring: `object_effect_tests.lua`); `None` leaves the track's own values.
    player: Option<[f32; 3]>,
}

/// A colour track's value with the player-colour dimension applied: `kDrwDimPlayer` tints by the
/// owner's colour (0x0086C020's scalar has no meaning for it; the engine's dim name reads a
/// colour), every other dimension keeps [`colour_value`]'s value. lights21, ours (the dimension was
/// read as 0, a black tint, so no such track could draw).
fn colour_with_player(
    lib: &EffectLibrary,
    track: &super::movie::Track,
    m: &Moment,
    player: Option<[f32; 3]>,
) -> [f32; 4] {
    let mut c = colour_value(lib, track, m);
    if let (Some(p), super::movie::Dim::Player) = (player, track.timing.dim) {
        for (slot, k) in c.iter_mut().zip(p) {
            *slot *= k;
        }
    }
    c
}

/// The impact light (**deviation**, render-r66, the owner's 11-15 answer "yes, to all impact
/// spells"; `docs/PARITY.md`): a hit cue whose own tree ships no light - the Fire Ball's
/// `FireBall` burst, `DefaultGlow`, the falls' hits - borrows the light of the data's default
/// world hit (`AreaHit`, [`EffectLibrary::impact_light_template`]) with the cue's own palette
/// as its colour. A cue that ships a light keeps only its own.
pub const IMPACT_LIGHT: bool = true;

/// The record kinds that are impacts (`kGdEffect*`): 2 the hit on the world, 3 the hit on a
/// target, 4 the damage-over-time hit (each tick of an ongoing spell), 14 / 16 / 18 the meteor,
/// blizzard and stone falls' hits.
pub const IMPACT_KINDS: [u16; 6] = [2, 3, 4, 14, 16, 18];

/// Evaluate `inst` at `now` (seconds); `floor(x, y)` is the ground height there.
pub fn evaluate<'a>(
    lib: &'a EffectLibrary,
    inst: &EffectInstance,
    now: f32,
    floor: &dyn Fn(f32, f32) -> f32,
    out: &mut Emitted<'a>,
) {
    evaluate_for(lib, inst, now, floor, None, out);
}

/// [`evaluate`] with the owner's colour a `kDrwDimPlayer` colour track reads (the hero's `Aura2`
/// ring, lights21).
pub fn evaluate_for<'a>(
    lib: &'a EffectLibrary,
    inst: &EffectInstance,
    now: f32,
    floor: &dyn Fn(f32, f32) -> f32,
    player: Option<[f32; 3]>,
    out: &mut Emitted<'a>,
) {
    evaluate_with(lib, inst, now, floor, player, None, out);
}

/// [`evaluate_for`] with the trails' position histories (EFFECT-01-14): an object whose movie has
/// a global trail draws its particles where it was an earlier moment ago. `None` evaluates them
/// at the current position, as a caller with no history across frames (the editor's preview, a
/// test still) must; the running game keeps one [`Trails`] and passes it every frame.
pub fn evaluate_with<'a>(
    lib: &'a EffectLibrary,
    inst: &EffectInstance,
    now: f32,
    floor: &dyn Fn(f32, f32) -> f32,
    player: Option<[f32; 3]>,
    trails: Option<&mut Trails>,
    out: &mut Emitted<'a>,
) {
    let mut walk = Walk {
        lib,
        inst,
        now,
        floor,
        out,
        trails,
        lights_only: false,
        player,
    };
    let root = inst.target.root();
    let first_draw = walk.out.draws.len();
    walk.object(inst.object, &root, [1.0, 1.0, 1.0, inst.alpha], 0);
    if lib.objects.get(inst.object).is_some_and(|o| o.casts_shadow) {
        let end = walk.out.draws.len();
        if end > first_draw {
            walk.out.shadow_draws.push(first_draw..end);
        }
    }
    if let Some((template, palette)) = impact_light(lib, inst) {
        if matches!(inst.kind, 3 | 4) {
            // A hit on one target borrows the data's standard light as it stands (O5-39).
            if let Some(light) = standard_light(inst, now, &root, palette, floor) {
                walk.out.lights.push(light);
            }
        } else {
            // An area hit borrows the area hit's own light, never past its cue's window.
            walk.lights_only = true;
            let life = area_light_life(inst);
            // The template runs on its own clock, squeezed to the light's life.
            walk.now = inst.begin + (now - inst.begin) * (AREA_HIT_LIFE / life);
            walk.object(
                template,
                &root,
                [palette[0], palette[1], palette[2], inst.alpha],
                0,
            );
        }
    }
    // The resolve cue's pool at the landing (ours, draft, RENDER-02: the pool the spell leaves
    // over a bright cue at the target, riding the cue's own fade, where its shipped light is
    // only a small marker). Only over a spell record's own cue: the map's own fires (the
    // monument's or a torch's) keep their shipped light and never feed the pool.
    resolve_pool(out, inst, lib, now);
}

/// The default world hit's light (`AreaHit`, `object_effect_area.lua` 355-360): its reach, in world
/// units (`Att2`), and the seconds its scale takes to shrink to nothing (`Scale{range=2}`).
#[cfg(test)]
const AREA_HIT_REACH: f32 = 15.0;
const AREA_HIT_LIFE: f32 = 2.0;

/// The data's standard light (`lights.simple`, `object_effect_standard.lua` 611-614): reach 3 at
/// the colour 0.5 grey, faded in over 0.2 s and out over 0.5 s.
const STANDARD_LIGHT_REACH: f32 = 3.0;
const STANDARD_LIGHT_GAIN: f32 = 0.5;
const STANDARD_LIGHT_LIFE: f32 = 0.2 + 0.5;

/// The data's standard light's fade (`FadeScale{fadein=0.2, fadeout=0.5}`,
/// `object_effect_standard.lua` 607-610): seconds in and out. It scales the light's frame, so its
/// reach (0x00871CD0: far x the frame's axis).
const STANDARD_LIGHT_FADE_IN: f32 = 0.2;
const STANDARD_LIGHT_FADE_OUT: f32 = 0.5;

/// The standard light's offset in its cue's frame (`Translation{min = {0,-0.2,1}}`).
const STANDARD_LIGHT_OFFSET: [f32; 3] = [0.0, -0.2, 1.0];

/// The light a hit on one target borrows (O5-39): the data's standard light itself (`lights.simple`,
/// `object_effect_standard.lua` 604-611) - reach 3 (`Att2`), grey 0.5 times the cue's own palette,
/// standing at `(0, -0.2, 1)` in the hit's frame, its reach faded in over 0.2 s and out over the
/// last 0.5 s of the cue's window (at least 0.7 s). The O2-9 cut (5d27b0c30) instead walked the
/// area hit's template squeezed to 0.7 s at a fifth of its size: that template shrinks to nothing
/// over its own life and ramps its colour down, so the light the hit drew peaked at reach 1.7 and
/// colour 0.17 - none to see (the owner's "missing again").
fn standard_light(
    inst: &EffectInstance,
    now: f32,
    root: &Frame,
    palette: [f32; 3],
    floor: &dyn Fn(f32, f32) -> f32,
) -> Option<LightDraw> {
    let age = now - inst.begin;
    let end = inst.begin + (inst.end - inst.begin).max(STANDARD_LIGHT_LIFE);
    if age < 0.0 || now > end {
        return None;
    }
    let fade_in = (age / STANDARD_LIGHT_FADE_IN).clamp(0.0, 1.0);
    let fade_out = ((end - now) / STANDARD_LIGHT_FADE_OUT).clamp(0.0, 1.0);
    let at = root.then(&Frame::at(STANDARD_LIGHT_OFFSET));
    let range = STANDARD_LIGHT_REACH * fade_in * fade_out * at.axis_length(0);
    if range <= f32::EPSILON {
        return None;
    }
    let pool = stamp_half_size(at.pos, range, floor);
    let alpha = if pool > 0.0 {
        POOL_LIGHT + 0.5 * (pool / range)
    } else {
        1.0
    };
    let channel = |c: f32| (c * STANDARD_LIGHT_GAIN * inst.alpha).clamp(0.0, 1.5);
    Some(LightDraw {
        pos: at.pos,
        range,
        colour: [
            channel(palette[0]),
            channel(palette[1]),
            channel(palette[2]),
            alpha,
        ],
    })
}

/// How long an area hit's borrowed light lives (O2-9, the owner's "far too long"): `AreaHit` is
/// the data's light of an *area* hit (reach 15, 2 s); an area impact (the world hit and the
/// falls) keeps its reach and colour but never outlives its cue: the record's own window ends it
/// when that is shorter than 2 s. A hit on one target takes [`standard_light`] instead.
fn area_light_life(inst: &EffectInstance) -> f32 {
    let span = inst.end - inst.begin;
    if span >= 0.1 {
        span.min(AREA_HIT_LIFE)
    } else {
        AREA_HIT_LIFE
    }
}

/// The impact light an instance borrows ([`IMPACT_LIGHT`]): the template's root and the colour
/// it is drawn in - the cue's own palette (its particle movies' colour keys,
/// [`EffectLibrary::cue_palette`]). `None` for a non-impact record, a cue that ships a light of
/// its own or draws nothing, or no template in the data.
fn impact_light(lib: &EffectLibrary, inst: &EffectInstance) -> Option<(ObjectId, [f32; 3])> {
    if !IMPACT_LIGHT || !IMPACT_KINDS.contains(&inst.kind) || lib.tree_has_light(inst.object, 0) {
        return None;
    }
    // A cue that is itself a flight is no impact (effects-r68, regression from f7f43ad5): the
    // arrow tower registers its shot as the target hit (`hit="ArrowTower"`), and `ArrowTower` is
    // the flying arrow, a `kDrwCsProjectile` object. It borrowed the reach-15 light in the
    // arrow's white with every shot.
    if lib
        .tree_find_restriction(inst.object, restriction::PROJECTILE, 0)
        .is_some()
    {
        return None;
    }
    let template = lib.impact_light_template()?;
    // A cue that draws nothing (`NoEffect`: Fire Burst's hit, the `FireBallEffect` line's
    // companion records) has no palette and gets no light - the data shows nothing there.
    let palette = lib.cue_palette(inst.object)?;
    Some((template, palette))
}

/// The registered spell kinds a record pool rides (`kGdEffect*`, RENDER-01-18's cast-chain
/// kinds): 1 the cast's mark, 2 the hit on the world, 3 the flight, 4 the burn tick, 5 the
/// miss, 6 the resolve. Kinds above (20: the map's own `SetEffect` on objects / attachments,
/// 24: the wave's flying projectile) keep their shipped light only and never feed the pool.
const MAX_POOL_KIND: u16 = 6;

/// The resolve pool (ours, draft, RENDER-02): a spell record's cue that shows bright billboards
/// and which carries no *real* light of its own glows at the palette's own centre, with the
/// resolve's own reach and gain and the flight cap. A shipped *marker* atom (a reach the
/// resolve's own window calls a spark; the small white the landing rings carry) does not stop
/// the pool — a big shipped light (a proper fire) does.
const MARKER_RANGE: f32 = 3.5;

fn resolve_pool(out: &mut Emitted<'_>, inst: &EffectInstance, lib: &EffectLibrary, now: f32) {
    // The pool rides the spell records' own cues (the cast chain's kinds); the map's
    // own fires keep their shipped light and never feed the pool.
    if !INVENTED_SPELL_POOLS || inst.kind == 0 || inst.kind > MAX_POOL_KIND {
        return;
    }
    // The shipped stub (RENDER-02, ours): the cast chain adds spell records whose cue ships
    // no billboard at all - the Fire Ball's burn lands as object 0 - and so nothing draws at
    // the landing. The light is still the spell's own (the line's cue palette) and the
    // record's own clock is the flash's shape, so a look stays the same on every machine.
    if out.draws.is_empty() {
        stub_flash(out, inst, lib, now);
        return;
    }
    if out.lights.iter().any(|l| l.range > MARKER_RANGE) {
        return;
    }
    let mut pool = [0.0f32; 3];
    let mut centre = [0.0f32; 3];
    let mut weight = 0.0f32;
    for draw in &out.draws {
        let (at, colour) = match draw {
            Draw::Billboard { centre, colour, .. } => (centre, colour),
            // The ground rings and pools draw as decals and the shipped `.msh`-only effect
            // meshes: the same palette probe on them (EFFECT-01-17).
            Draw::Decal { frame, colour, .. } => (&frame.pos, colour),
            Draw::Mesh { frame, colour, .. } => (&frame.pos, colour),
        };
        let w = colour[3].max(0.0);
        for (slot, value) in pool.iter_mut().zip(&colour[..3]) {
            *slot += value.max(0.0) * w;
        }
        for (slot, value) in centre.iter_mut().zip(&at[..3]) {
            *slot += value * w;
        }
        weight += w;
    }
    if weight < 0.02 {
        return;
    }
    for slot in pool.iter_mut().chain(centre.iter_mut()) {
        *slot /= weight;
    }
    let lum = crate::math::luminance(pool);
    if lum < RESOLVE_LUM {
        return;
    }
    out.lights.push(LightDraw {
        pos: centre,
        range: RESOLVE_RANGE,
        colour: [
            pool[0] * RESOLVE_GAIN,
            pool[1] * RESOLVE_GAIN,
            pool[2] * RESOLVE_GAIN,
            1.0,
        ],
    });
}

/// The stub flash's knobs (ours, draft, RENDER-02): the light the empty cue lands the spell
/// with, over the line's own flight/cast palette, riding the record's own clock - the same
/// seconds on every machine. The reach sits over the shader's own scale
/// ([`crate::lighting::MODERN_LIGHT_REACH`]); the cap keeps the pool's hue as in
/// [`carry_light`], the flash's rise and decay are the record's own span's shares.
pub const STUB_RANGE: f32 = 8.0;
pub const STUB_GAIN: f32 = 2.6;
/// Where in the record's hour (0..1) the flash peaks, holds, and is gone: the record is the
/// cue the cast chain left at the landing (the burn's record), so the flash reads through the
/// landing and fades while the cue's own record fades and is gone.
pub const STUB_FLASH_PEAK: f32 = 0.02;
pub const STUB_FLASH_HOLD: f32 = 0.14;
pub const STUB_FLASH_END: f32 = 0.5;

fn stub_flash(out: &mut Emitted<'_>, inst: &EffectInstance, lib: &EffectLibrary, now: f32) {
    if out.lights.iter().any(|l| l.range > MARKER_RANGE) {
        return;
    }
    let Some(pool) = lib.line_palette(u32::from(inst.line)) else {
        return;
    };
    // The record's own clock: peak just after the landing, hold, fade away over half the
    // record. The 0.5-cap clamp keeps the flash out of a per-channel white flat.
    let span = (inst.end - inst.begin).max(0.1);
    let t = ((now - inst.begin) / span).clamp(0.0, 1.0);
    let flash = if t < STUB_FLASH_PEAK {
        t / STUB_FLASH_PEAK
    } else if t < STUB_FLASH_HOLD {
        1.0
    } else if t < STUB_FLASH_END {
        1.0 - (t - STUB_FLASH_HOLD) / (STUB_FLASH_END - STUB_FLASH_HOLD)
    } else {
        return;
    };
    let a = inst.alpha.clamp(0.0, 1.0);
    if a <= 0.01 {
        return;
    }
    let mut rgb = [
        pool[0] * STUB_GAIN * flash,
        pool[1] * STUB_GAIN * flash,
        pool[2] * STUB_GAIN * flash,
    ];
    let lum = crate::math::luminance(rgb);
    if lum > FLIGHT_CAP {
        for slot in &mut rgb {
            *slot *= FLIGHT_CAP / lum;
        }
    }
    out.lights.push(LightDraw {
        pos: inst.target.root().pos,
        range: STUB_RANGE,
        colour: [rgb[0] * a, rgb[1] * a, rgb[2] * a, 1.0],
    });
}

/// The record kinds the flight's own light keys onto (`kGdEffect*`): a missile's flight (3)
/// and a wave's flying projectile (24).
const FLIGHT_RECORD_KINDS: [u16; 2] = [3, 24];

impl<'a> Walk<'a, '_> {
    fn object(&mut self, id: ObjectId, parent: &Frame, colour: [f32; 4], depth: u32) {
        if depth > MAX_DEPTH {
            return;
        }
        let Some(o) = self.lib.objects.get(id) else {
            return;
        };
        let flags = o.restriction;
        let mut frame = *parent;
        let on = if flags & restriction::SWAP != 0 {
            self.inst.source.as_ref()
        } else {
            Some(&self.inst.target)
        };
        if let Some(anchor) = on.and_then(Placement::anchor) {
            if o.bone != 0 || flags & restriction::OBJECT != 0 {
                frame = frame.then(&Frame::at(anchor.bone_local(o.bone)));
                if flags & restriction::OBJECT != 0 {
                    frame.rows = anchor.root.rows;
                }
            }
        }
        let mut line = None;
        let mut flight_kind = FlightKind::None;
        if flags & (restriction::AIM | restriction::PROJECTILE | restriction::SPAN) != 0 {
            let from_placement = if flags & restriction::SWAP != 0 {
                Some(&self.inst.target)
            } else {
                self.inst.source.as_ref()
            };
            if let Some(from) = from_placement {
                let source = from.bone_world(o.bone_source);
                let scale = frame.axis_length(0);
                line = Some(Line {
                    source,
                    target: frame.pos,
                    scale,
                });
                frame = flight(source, frame.pos, flags, self.progress(), scale);
                flight_kind = if flags & restriction::PROJECTILE != 0 {
                    FlightKind::Flown(frame.pos)
                } else if flags & restriction::SPAN != 0 {
                    // The span's own line carries the strike's flash at its target end (the
                    // bolt's landing, the mark hit).
                    FlightKind::Struck(line.map_or(frame.pos, |l| l.target))
                } else {
                    FlightKind::None
                };
            }
        }
        if flags & restriction::WORLD != 0 {
            frame = frame.unrotated();
        }
        if flags & restriction::FLOOR != 0 {
            frame.pos[2] = (self.floor)(frame.pos[0], frame.pos[1]);
        }
        match o.movie {
            Some(m) => {
                let drawn = self.out.draws.len();
                let lit = self.out.lights.len();
                self.particles(id, m, &frame, colour, depth + 1, (flags, line));
                match flight_kind {
                    FlightKind::None => {
                        // The record's own flight (ours, draft, RENDER-02): a flight record
                        // (a missile's flight, a wave's projectile) is moved by the engine's
                        // own effect anchor - its movie objects carry no flight bits, so the
                        // restriction-driven carry above never fires. The record's kind (the
                        // registry's spell-flight kinds) keys the light: its palette is the
                        // flight's own billboards', its reach the strike's, and the record's
                        // own length is the flash's shape. The cues' own shipped lights,
                        // where a movie ships them, come first.
                        if INVENTED_SPELL_POOLS && FLIGHT_RECORD_KINDS.contains(&self.inst.kind) {
                            self.struck_light(frame.pos, drawn, lit);
                        }
                    }
                    // The spell's flight carries a light (ours, draft, RENDER-02: a fireball is
                    // a moving light source even where the shipped movie carries no light
                    // atom — the owner's round-31 decision). Its colour is the flight's own
                    // billboards' (the movie's palette: a fireball's orange core, an ice spear's
                    // blue; no school rules), a short pool's reach, and the flash rises where
                    // the flight lands; the hit and burn cues' own lights, where the movie
                    // ships them, come on on top.
                    FlightKind::Flown(pos) if INVENTED_SPELL_POOLS || SPELL_FLIGHT_LIGHT => {
                        self.carried_light(pos, drawn, lit);
                    }
                    FlightKind::Flown(_) => {}
                    // A strike (the span's flash) puts its light at the strike point.
                    FlightKind::Struck(pos) if INVENTED_SPELL_POOLS => {
                        self.struck_light(pos, drawn, lit);
                    }
                    FlightKind::Struck(_) => {}
                }
            }
            None => {
                for (k, _) in o.elements.iter().enumerate() {
                    self.element(id, k, &frame, colour, depth);
                }
            }
        }
    }

    /// The flight's own billboards, mixed into one palette ([`billboard_palette`]).
    fn flight_palette(&self, first_draw: usize) -> Option<[f32; 3]> {
        billboard_palette(&self.out.draws, first_draw)
    }

    /// The flight's carried light (ours, draft, RENDER-02). The palette is the flight's own
    /// billboards' (the movie's tint, weighted by the billboards' alpha), the reach and the
    /// gain are the constants at the top of the file, and the flash rises over the flight's
    /// last frames. The carry only fills in where the movie shipped no light of its own on
    /// this frame.
    fn carried_light(&mut self, pos: [f32; 3], first_draw: usize, lit_before: usize) {
        // Only fills in where the movie shipped no light of its own on this frame.
        if self.out.lights.len() > lit_before {
            return;
        }
        // The palette is the flight's own billboards' alpha-weighted mean: a per-channel max
        // would pick a pale glow's channel over the flame's and wash the pool to yellow.
        let Some(pool) = self.flight_palette(first_draw) else {
            return;
        };
        self.carry_light(
            pos,
            pool,
            FLIGHT_RANGE,
            FLIGHT_GAIN,
            FLIGHT_CAP,
            self.progress(),
        );
    }

    /// The strike's flash light (ours, draft, RENDER-02): the same palette probe at the strike
    /// point, the strike's own reach and gain, no rise (the span's own life is the flash — the
    /// billboards' fade is the light's).
    fn struck_light(&mut self, pos: [f32; 3], first_draw: usize, lit_before: usize) {
        if self.out.lights.len() > lit_before {
            return;
        }
        let Some(pool) = self.flight_palette(first_draw) else {
            return;
        };
        self.carry_light(pos, pool, STRIKE_RANGE, STRIKE_GAIN, FLIGHT_CAP, 1.0);
    }

    /// The shared carried-light push (ours, draft, RENDER-02): the palette through `gain`, the
    /// flash's rise over `flash_end..=1`, then the hue-keeping luminance cap (`cap`): a cap per
    /// channel would flatten a hot pool to white — the pool keeps its colour (fire orange,
    /// frost blue, the bolt white).
    fn carry_light(
        &mut self,
        pos: [f32; 3],
        pool: [f32; 3],
        range: f32,
        gain: f32,
        cap: f32,
        flash_end: f32,
    ) {
        let mut light = pool_light(pos, pool, range, gain, cap);
        let t = self.progress();
        let flash = if flash_end < 1.0 {
            let rise = 1.0 + (FLIGHT_FLASH - 1.0) * ((t - flash_end) / (1.0 - flash_end)).max(0.0);
            rise.min(FLIGHT_FLASH)
        } else {
            1.0
        };
        light.colour = [
            light.colour[0] * flash,
            light.colour[1] * flash,
            light.colour[2] * flash,
            stamped_alpha(pos, range, self.floor),
        ];
        self.out.lights.push(light);
    }

    /// The effect's progress from begin to end, `0..=1`.
    fn progress(&self) -> f32 {
        let span = self.inst.end - self.inst.begin;
        if span > 0.0 {
            ((self.now - self.inst.begin) / span).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    fn particles(
        &mut self,
        id: ObjectId,
        movie: usize,
        frame: &Frame,
        colour: [f32; 4],
        depth: u32,
        (flags, line): (u32, Option<Line>),
    ) {
        let lib = self.lib;
        let Some(mv) = lib.movies.get(movie) else {
            return;
        };
        if self.lights_only && !object_carries_light(lib, id) {
            return;
        }
        // The movie's position history (0x0086BC80): pushed once per movie and depth per frame
        // while it carries a global trail, trimmed to `SetGlobalTrailTime`'s seconds.
        if mv.global_trail.is_some() && mv.global_trail_seconds > 0.0 {
            if let Some(trails) = self.trails.as_deref_mut() {
                trails.push(
                    (self.inst.key, id as u32, depth),
                    self.now,
                    frame.pos,
                    mv.global_trail_seconds,
                );
            }
        }
        let size = self.inst.target.anchor().map_or(1.0, |a| a.size);
        // The key's low 16 bits only (ours; the engine seeds from its record handle, a small
        // number): the host's keys sit at 7 000 000 and above, and in f32 a seed that large
        // swallows the random shape's per-particle step of 0.01 (`movie::value`), so every
        // particle of a host-keyed effect drew the same "random" angle - the fall's `Destroy`
        // smoke flew out as one streak (render-r64 item 3).
        let seed = (self.inst.key & 0xFFFF) as f32
            + (depth as f32 + 1.0) * 10.0
            + self.inst.begin
            + (id & 0xFF) as f32;
        let (now, begin, end, power) = (self.now, self.inst.begin, self.inst.end, self.inst.power);
        let at = |index: u16, count: u16| Moment {
            now,
            begin,
            end,
            power,
            index,
            count,
            size,
            seed,
        };
        if let Some(track) = mv
            .target_colour
            .filter(|_| !self.lights_only)
            .and_then(|t| lib.tracks.get(t))
        {
            let c = colour_with_player(lib, track, &at(1, 1), self.player);
            let tint = self.out.tint.get_or_insert([1.0; 4]);
            for (t, c) in tint.iter_mut().zip(c) {
                *t *= c;
            }
        }
        let mut count = mv.particles;
        if let Some(track) = mv.numbers.and_then(|t| lib.tracks.get(t)) {
            let t = parameter(lib, track, &at(0, 1));
            if t >= 0.0 {
                count = ((f32::from(count.saturating_sub(1)) * t + 1.0) as u32)
                    .min(u32::from(u16::MAX)) as u16;
            }
        }
        let Some(o) = lib.objects.get(id) else {
            return;
        };
        // Every particle walks the elements, a `Choose` movie's too (EFFECT-01-05, 0x008AD1F0
        // calls the one-particle step 0x008AD8B0 `count` times; the choose track is read inside
        // that step with the particle's own index, so a `kDrwDimParticle` pick differs per
        // particle). A power-dimensioned pick such as the day/night lanterns' `NewMovie(2)`
        // repeats the same element at every index, as the engine does; their light flood is held
        // by the ground stamp's clamp (0x008A8910), not by skipping particles (audit r63 C #1).
        for i in 0..count {
            let m = at(i, count);
            let mut c = colour;
            if let Some(track) = mv.colour.and_then(|t| lib.tracks.get(t)) {
                for (c, k) in c
                    .iter_mut()
                    .zip(colour_with_player(lib, track, &m, self.player))
                {
                    *c *= k;
                }
            }
            let mut local = Frame::IDENTITY;
            for track in mv
                .transforms
                .iter()
                .rev()
                .filter_map(|t| lib.tracks.get(*t))
            {
                let t = parameter(lib, track, &m);
                if t >= 0.0 {
                    apply(track, t, &mut local);
                }
            }
            let mut at_moment = *frame;
            // The global trail (EFFECT-01-20): a particle sits where the object was
            // `SetGlobalTrailTime`'s seconds times the trail track's value ago. Both halves are
            // the engine's: 0x008AD1F0's global-trail branch subtracts `seconds * value` from the
            // clock, and the value is the track's own evaluation function (`SetRangeAndModes`
            // 0x0086B7D0 picks it from the table at 0x00CFC1D8; for Looped/Linear/Time with a
            // trail constant that is 0x00815DB0, which returns
            // `frac((clock - begin) / range + trail * index / count)` - the shift is inside the
            // wrap, so the copies stand on the buffer's ladder, never on an unwrapped `-shift`).
            // The lookup is the movie's position history (0x0086BDA0) and returns a position
            // only; the particle keeps its current orientation. A projectile's flight is known,
            // so its moment is taken from the line instead of the history (ours).
            if let Some(track) = mv.global_trail.and_then(|t| lib.tracks.get(t)) {
                let value = parameter(lib, track, &m);
                let back = mv.global_trail_seconds * value;
                if value >= 0.0 && back > 0.0 {
                    if let (Some(line), true) = (&line, flags & restriction::PROJECTILE != 0) {
                        let span = self.inst.end - self.inst.begin;
                        let before = if span > 0.0 {
                            ((self.now - back - self.inst.begin) / span).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        at_moment = flight(line.source, line.target, flags, before, line.scale);
                    } else if let Some(trails) = self.trails.as_deref() {
                        if let Some(pos) =
                            trails.at((self.inst.key, id as u32, depth), self.now - back)
                        {
                            at_moment.pos = pos;
                        }
                    }
                }
            }
            let mut world = at_moment.then(&local);
            if flags & restriction::RESET_ROTATION != 0 {
                world = world.unrotated();
            }
            // A light takes a steady frame (round 41, the owner's "purple disco"): the movie's
            // spin (`Rotation{range=0.5}`) and its hundredth-step random translation are
            // particle motion; applied to the bindstone's single light they orbit and teleport
            // it ten times a second, flashing whatever stands inside its step reach. The light
            // keeps the translation track's midpoint and takes no rotation, so it is a steady
            // glow at the data's offset (RENDER-02-LIGHTING §10.3, ours). The light usually
            // rides as a sub-object of the movie's container (`NewObject{light=...}` wraps it),
            // so the check follows the element tree.
            let light_world = object_carries_light(lib, id).then(|| {
                let mut steady = Frame::IDENTITY;
                for track in mv
                    .transforms
                    .iter()
                    .rev()
                    .filter_map(|t| lib.tracks.get(*t))
                {
                    if matches!(track.kind, TrackKind::Rotation { .. }) {
                        continue;
                    }
                    let t = if track.timing.shape == Shape::Random {
                        0.5
                    } else {
                        parameter(lib, track, &m)
                    };
                    if t >= 0.0 {
                        apply(track, t, &mut steady);
                    }
                }
                at_moment.then(&steady)
            });
            let element_is_light = |k: usize| element_carries_light(lib, id, k, 0);
            match mv.choose.and_then(|t| lib.tracks.get(t)) {
                Some(track) => {
                    let t = parameter(lib, track, &m);
                    let n = o.elements.len();
                    if t >= 0.0 && n > 0 {
                        let pick = ((n as f32 * t).floor().max(0.0) as usize).min(n - 1);
                        let shown = if element_is_light(pick) {
                            light_world.as_ref().unwrap_or(&world)
                        } else {
                            &world
                        };
                        self.element(id, pick, shown, c, depth);
                    }
                }
                None => {
                    for k in 0..o.elements.len() {
                        let shown = if element_is_light(k) {
                            light_world.as_ref().unwrap_or(&world)
                        } else {
                            &world
                        };
                        self.element(id, k, shown, c, depth);
                    }
                }
            }
        }
    }

    fn element(&mut self, id: ObjectId, k: usize, frame: &Frame, colour: [f32; 4], depth: u32) {
        let lib = self.lib;
        let Some(e) = lib.objects.get(id).and_then(|o| o.elements.get(k)) else {
            return;
        };
        if self.lights_only && !element_carries_light(lib, id, k, 0) {
            return;
        }
        match e {
            Element::Billboard(mesh) => self.out.draws.push(Draw::Billboard {
                centre: frame.pos,
                width: frame.axis_length(0),
                height: frame.axis_length(2),
                colour,
                mesh,
                heading: frame.heading(),
            }),
            Element::Mesh(mesh) => self.out.draws.push(Draw::Mesh {
                frame: *frame,
                colour,
                mesh,
            }),
            Element::Decal(mesh) => self.out.draws.push(Draw::Decal {
                frame: *frame,
                colour,
                mesh,
            }),
            // A world light's `Radiosity` halo (RENDER-02-18): the caller marks the map's lights -
            // the buildings' lanterns, the chests', the map objects' - and their halo draws as
            // the data says, its draws noted so the batch adds them as the original's screen
            // value (effects-r68 had left the halo out: the light read as a bare pool on the
            // ground with nothing at its source, the owner's 11-17 "green, near ground").
            Element::Sub(sub) if self.out.world_light && lib.is_light_halo(id, *sub) => {
                let start = self.out.draws.len();
                self.object(*sub, frame, colour, depth + 1);
                let end = self.out.draws.len();
                if end > start {
                    self.out.world_halos.push(start..end);
                }
            }
            Element::Sub(sub) => self.object(*sub, frame, colour, depth + 1),
            // A skin (a bone-rigged sub-object) is not drawn here; the monument banners and a
            // mesh's own moving parts are drawn by their own passes (RENDER-01-26, -31).
            Element::Skin(_) => {}
            Element::Light(light) => {
                // `SetSphericalLight(near, far)` (0x008721C0) keeps `far / (far - near)` and
                // `1 / (near - far)` as the light's falloff, and the draw (0x00871CD0) scales
                // both reaches by the frame. `near == far` (the helper `NewLight`'s
                // `Att1 = Att2 = 1`, the Bindstone's light) makes both infinite: a step, full
                // light inside the reach and none outside it. Such a light was dropped before
                // (H5); it is drawn as a flat disc ([`DISC_LIGHT`] in the colour's alpha).
                let disc = light.far > 0.0 && light.far <= light.near;
                if disc || light.far > light.near || light.far == 0.0 && light.near == 0.0 {
                    // `LightMovie` carries the light's size in the movie's scale and its colour in
                    // the movie's colour; `SetSphericalLight` only sets the reach (Att2) and the
                    // ambient triple. The movie colour's alpha is a halo strength, not a fade, so
                    // a zero alpha still emits (campfire: alpha 0).
                    // r59: the engine's light draw (0x00871CD0) multiplies the light's colour
                    // triple by the instance colour's red, green and blue only; the alpha (the
                    // lanterns' halo strength 0.1 / 0.05) never dims the light (RENDER-01-39).
                    let fade = 1.0_f32;
                    let inst_alpha = self.inst.alpha;
                    // Every light carries its data's colour and reach, spell cues' as well as the
                    // map's (0x00871CD0 multiplies the light's colour triple by the element
                    // colour and its far distance by the frame's axis, nothing more; the effect
                    // light map is an 8-bit target). The r45 spell gain x2.5 and reach x4 (up to
                    // 10 units) were ours (D19, light-r45) and are out (render-r64 item 5).
                    // The reach is the far distance times the frame's axis length (0x00871CD0,
                    // which skips a light whose axis is zero); there is no floor and no cap
                    // (the `max(1)` and `2..24` of c65425d6 were ours).
                    let axis = frame.axis_length(0);
                    if axis <= f32::EPSILON {
                        return;
                    }
                    let range = light.far * axis;
                    // The ground pool the engine stamps from an effect light (0x008A8910): the
                    // stamp reads the terrain height once, at the light's own cell, and skips
                    // the sprite unless the light hangs `0..reach` above it — a light under the
                    // ground or at its reach and higher paints nothing. The pool's radius
                    // `sqrt(reach² − height²)` rides the colour's alpha (the terrain shader's
                    // decode): `DISC_LIGHT`..+0.5 the step lights' band, [`POOL_LIGHT`]..+0.5
                    // the falloff lights', 1.0 no pool.
                    let pool = stamp_half_size(frame.pos, range, self.floor);
                    let alpha = if disc {
                        DISC_LIGHT + 0.5 * (pool / range).min(1.0)
                    } else if pool > 0.0 {
                        POOL_LIGHT + 0.5 * (pool / range)
                    } else {
                        1.0
                    };
                    self.out.lights.push(LightDraw {
                        pos: frame.pos,
                        range,
                        colour: [
                            (light.ambient[0] * colour[0] * fade * inst_alpha).clamp(0.0, 1.5),
                            (light.ambient[1] * colour[1] * fade * inst_alpha).clamp(0.0, 1.5),
                            (light.ambient[2] * colour[2] * fade * inst_alpha).clamp(0.0, 1.5),
                            alpha,
                        ],
                    });
                }
            }
        }
    }
}

/// The line a flying object follows: its source bone, where the target put it, and its scale.
#[derive(Clone, Copy)]
struct Line {
    source: [f32; 3],
    target: [f32; 3],
    scale: f32,
}

/// How deep the element tree is followed when looking for a light: an effect's sub-objects nest
/// a handful of levels at most (`NewObject{light=...}` wraps one), so this bounds the walk.
const LIGHT_SEARCH_DEPTH: u32 = 8;

/// Whether the object `id` carries a light anywhere in its element tree (round 41: a light takes
/// a steady frame).
fn object_carries_light(lib: &EffectLibrary, id: ObjectId) -> bool {
    (0..lib.objects.get(id).map_or(0, |o| o.elements.len()))
        .any(|k| element_carries_light(lib, id, k, 0))
}

/// Whether element `k` of object `id` is a light, or a sub-object that carries one.
fn element_carries_light(lib: &EffectLibrary, id: ObjectId, k: usize, depth: u32) -> bool {
    if depth >= LIGHT_SEARCH_DEPTH {
        return false;
    }
    match lib.objects.get(id).and_then(|o| o.elements.get(k)) {
        Some(Element::Light(_)) => true,
        Some(Element::Sub(sub)) => lib.objects.get(*sub).is_some_and(|s| {
            (0..s.elements.len()).any(|i| element_carries_light(lib, *sub, i, depth + 1))
        }),
        _ => false,
    }
}

/// The frame of an object on the line from `source` to `target` (0x008AA610's aim part): its y
/// axis along the line, at the source (`kDrwCsAim`), at `progress` of the way
/// (`kDrwCsProjectile`), the y axis stretched to the line's length (`kDrwCsSpan`).
fn flight(source: [f32; 3], target: [f32; 3], flags: u32, progress: f32, scale: f32) -> Frame {
    let d = [
        target[0] - source[0],
        target[1] - source[1],
        target[2] - source[2],
    ];
    let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let y = if length > 1e-6 {
        d.map(|v| v / length)
    } else {
        [0.0, 1.0, 0.0]
    };
    let up = if y[2].abs() > 0.99 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let norm = |a: [f32; 3]| {
        let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        if l > 1e-6 {
            a.map(|v| v / l)
        } else {
            a
        }
    };
    let x = norm(cross(y, up));
    let z = cross(x, y);
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let sy = if flags & restriction::SPAN != 0 {
        length * s
    } else {
        s
    };
    let pos = if flags & restriction::PROJECTILE != 0 {
        [
            source[0] + d[0] * progress,
            source[1] + d[1] * progress,
            source[2] + d[2] * progress,
        ]
    } else {
        source
    };
    // Columns are the axes.
    Frame {
        pos,
        rows: [
            [x[0] * s, y[0] * sy, z[0] * s],
            [x[1] * s, y[1] * sy, z[1] * s],
            [x[2] * s, y[2] * sy, z[2] * s],
        ],
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::super::library::EffectLibrary;
    use super::*;

    fn lib(script: &[u8]) -> EffectLibrary {
        let s = script.to_vec();
        let read = move |p: &str| (p == "object/object_effect_helper.lua").then(|| s.clone());
        EffectLibrary::load(&read).unwrap()
    }

    const PRELUDE: &str = r#"
        gEffectNames = {}
        giEffects = 0
        function EffectSave(name)
            giEffects = giEffects + 1
            gEffectNames[name] = giEffects
            ObjectLibrary:AddObject(pObject, kGtCategoryEffect, giEffects, kGdEffectTest)
        end
    "#;

    fn instance(object: ObjectId, target: Placement) -> EffectInstance {
        EffectInstance {
            object,
            key: 1,
            begin: 0.0,
            end: 5.0,
            power: 1.0,
            alpha: 1.0,
            kind: 0,
            line: 0,
            target,
            source: None,
        }
    }

    #[test]
    fn a_burst_of_particles_spreads_around_the_target() {
        let script = format!(
            "{PRELUDE}
            pMovie = CDrwParticleMovie:new()
            pMovie:SetNumberOfParticles(8)
            local r = pMovie:AddRotation()
            r:SetAxisAndAngles(0, 0, 1, 0, 628 / 100, -1)
            r:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimParticle)
            local t = pMovie:AddTranslation()
            t:SetStart(2, 0, 0)
            t:SetEnd(2, 0, 0)
            t:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            local s = pMovie:AddScale()
            s:SetStart(0.5, 0.5, 0.5)
            s:SetEnd(0.5, 0.5, 0.5)
            s:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            pObject:ElementBillboard('effect_spell_flare.msh')
            EffectSave('Ring')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Ring").unwrap();
        let inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
        let mut out = Emitted::default();
        evaluate(&lib, &inst, 0.5, &|_, _| 0.0, &mut out);
        assert_eq!(out.draws.len(), 8);
        for d in &out.draws {
            let Draw::Billboard {
                centre,
                width,
                height,
                ..
            } = d
            else {
                panic!("a billboard");
            };
            let r = ((centre[0] - 10.0).powi(2) + (centre[1] - 20.0).powi(2)).sqrt();
            assert!((r - 2.0).abs() < 1e-3, "{centre:?}");
            assert!((width - 0.5).abs() < 1e-4 && (height - 0.5).abs() < 1e-4);
        }
    }

    /// r59: the building's chimney smoke (`PlasmaSmoke`, played with no window) draws
    /// (corpus; skipped without `SPELLFORCE_CORPUS`).
    #[test]
    fn the_shipped_plasma_smoke_draws_without_a_window() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let read = |p: &str| std::fs::read(root.join(p)).ok();
        let lib = EffectLibrary::load(&read).unwrap();
        let o = lib.named("PlasmaSmoke").expect("PlasmaSmoke ships");
        for now in [0.5_f32, 3.0, 12.0] {
            let mut inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
            inst.end = 0.0;
            let mut out = Emitted::default();
            evaluate(&lib, &inst, now, &|_, _| 0.0, &mut out);
            eprintln!("PlasmaSmoke at {now}: {} draws", out.draws.len());
            assert!(!out.draws.is_empty(), "no smoke drawn at {now}");
        }
    }

    /// r63c: the summoning fountain replays itself. The data's `Summon` (`object_effect_init.lua`)
    /// throws its 33 particles on `Throw`/`Burst` translations of range 5 whose play mode is the
    /// helper's default `kDrwPlayLooped` (`SetEffectParams`), so one record over the whole
    /// summoning re-fires the burst every 5 s by the movie's own loop — no record re-fires it
    /// (corpus; skipped without `SPELLFORCE_CORPUS`).
    #[test]
    fn the_shipped_summon_fountain_loops_over_one_window() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let read = |p: &str| std::fs::read(root.join(p)).ok();
        let lib = EffectLibrary::load(&read).unwrap();
        let o = lib.named("Summon").expect("Summon ships");
        let at = |now: f32| {
            let mut inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
            inst.begin = 0.0;
            inst.end = 30.0;
            let mut out = Emitted::default();
            evaluate(&lib, &inst, now, &|_, _| 0.0, &mut out);
            out.draws
        };
        // The fountain draws inside its first flight and in the loops after it.
        for now in [0.5_f32, 7.0, 12.0, 27.0] {
            let draws = at(now);
            eprintln!("Summon at {now}: {} draws", draws.len());
            assert!(!draws.is_empty(), "no fountain drawn at {now}");
        }
        // The particles move: the first billboard at 6 s and 7 s sit at different places (the
        // loop's second cycle runs, the fountain is not frozen at the tracks' end).
        let spot = |draw: &Draw<'_>| match draw {
            Draw::Billboard { centre, .. } => *centre,
            Draw::Mesh { frame, .. } | Draw::Decal { frame, .. } => frame.pos,
        };
        let first = at(6.0).first().map(spot).expect("no draw at 6 s");
        let next = at(7.0).first().map(spot).expect("no draw at 7 s");
        let moved =
            (first[0] - next[0]).abs() + (first[1] - next[1]).abs() + (first[2] - next[2]).abs();
        eprintln!("Summon particle moved {moved} between 6 s and 7 s ({first:?} vs {next:?})");
        assert!(
            moved > 0.05,
            "the fountain is frozen: {first:?} vs {next:?}"
        );
    }

    /// O5-41: a burning building's flame grows with its damage. The building effect pass plays
    /// `BuildingFire` at power = the damage percent / 100 (0x0089DA20), and the effect's own
    /// `Fire{powerscale={0.3, 1}}` / `Smoke{powerscale={0.1, 1}}` (`object_effect_tests.lua`
    /// 946/949, the `PowerScale` helper's clamped linear `Scale` over `kDrwDimPower`) scale every
    /// flame billboard by `0.3 + 0.7 p` and every smoke puff by `0.1 + 0.9 p`. Over the burning
    /// range (26 % .. 99 % damage) each billboard's size at `p` over its size at full power is one
    /// of those two lines (same instance key: the same particles). Corpus; skips without it.
    #[test]
    fn a_burning_buildings_flame_grows_with_its_damage() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let read = |p: &str| std::fs::read(root.join(p)).ok();
        let lib = EffectLibrary::load(&read).unwrap();
        let o = lib.named("BuildingFire").expect("BuildingFire ships");
        let sizes = |power: f32, now: f32| {
            let mut inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
            inst.end = 0.0;
            inst.power = power;
            let mut out = Emitted::default();
            evaluate(&lib, &inst, now, &|_, _| 0.0, &mut out);
            out.draws
                .iter()
                .filter_map(|d| match d {
                    Draw::Billboard { width, .. } => Some(*width),
                    _ => None,
                })
                .collect::<Vec<f32>>()
        };
        let fire = |p: f32| 0.3 + 0.7 * p;
        let smoke = |p: f32| 0.1 + 0.9 * p;
        let mut checked = 0;
        for now in [1.3f32, 2.7, 4.1] {
            let full = sizes(1.0, now);
            assert!(!full.is_empty(), "BuildingFire draws nothing at {now} s");
            for power in [0.26f32, 0.5, 0.75, 0.99] {
                let at = sizes(power, now);
                assert_eq!(at.len(), full.len(), "the particle count follows no power");
                for (a, f) in at.iter().zip(&full) {
                    if *f < 1e-4 {
                        continue;
                    }
                    let ratio = a / f;
                    let on_a_line = (ratio - fire(power)).abs() < 0.02 * fire(power)
                        || (ratio - smoke(power)).abs() < 0.02 * smoke(power);
                    assert!(
                        on_a_line,
                        "power {power} at {now} s: a billboard at {ratio} of its full size \
                         (fire {}, smoke {})",
                        fire(power),
                        smoke(power)
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 20, "only {checked} billboards compared");
    }

    /// r59: the shipped race lanterns at power 1 add one light each (corpus; skipped without
    /// `SPELLFORCE_CORPUS`), and at power 0 (the day lantern) none.
    #[test]
    fn the_shipped_lit_lanterns_add_a_light() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let read = |p: &str| std::fs::read(root.join(p)).ok();
        let lib = EffectLibrary::load(&read).unwrap();
        for name in [
            "BuildingLightHuman",
            "BuildingLightDwarf",
            "BuildingLightElf",
            "BuildingLightOrc",
            "BuildingLightDarkelf",
        ] {
            let o = lib.named(name).expect("the lantern ships");
            let at = |power: f32| {
                let mut inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
                inst.end = 0.0;
                inst.power = power;
                let mut out = Emitted::default();
                evaluate(&lib, &inst, 3.0, &|_, _| 0.0, &mut out);
                out.lights
            };
            let lit = at(1.0);
            eprintln!("{name}: lit lights {lit:?}");
            assert!(!lit.is_empty(), "{name} lit adds no light");
            // One light per particle: `NewMovie(2)` gives the lantern two particles, and the
            // engine walks the power pick at each (0x008AD1F0 -> 0x008AD8B0), so both submit the
            // same light at the same spot; the ground stamp clamps (0x008A8910).
            assert_eq!(lit.len(), 2, "{name} lights {lit:?}");
            assert_eq!(lit[0].pos, lit[1].pos, "{name} lights {lit:?}");
            if name == "BuildingLightHuman" {
                // LightMovie size 3.1 reaches the light through PowerScale{powerscale=1}.
                assert!((lit[0].range - 3.1).abs() < 0.01, "{:?}", lit[0]);
            }
            assert!(at(0.0).is_empty(), "{name} by day adds a light");
        }
    }

    /// r59: a lit lantern adds a light to the frame's list, and the movie colour's alpha (the
    /// lanterns' halo strength 0.1) does not dim it: the light carries the colour's rgb.
    #[test]
    fn a_lantern_light_ignores_the_halo_alpha() {
        let build = |alpha: f32| {
            let script = format!(
                "{PRELUDE}
                pMovie = CDrwParticleMovie:new()
                local c = pMovie:EffectColor()
                c:SetRange(VEC_Color_RGBA_F32:new(0.7, 0.4, 0, {alpha}), VEC_Color_RGBA_F32:new(0.7, 0.4, 0, {alpha}))
                c:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
                local s = pMovie:AddScale()
                s:SetStart(3, 3, 3)
                s:SetEnd(3, 3, 3)
                s:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
                local light = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
                light:ElementLight():SetSphericalLight(0, 1, 1, 1, 1, 0, 0, 0)
                pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
                pObject:ElementSubObject(light)
                EffectSave('Lantern')"
            );
            let lib = lib(script.as_bytes());
            let o = lib.named("Lantern").unwrap();
            let inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
            let mut out = Emitted::default();
            evaluate(&lib, &inst, 0.3, &|_, _| 0.0, &mut out);
            out.lights.first().map(|l| l.colour)
        };
        let faint = build(0.1).expect("a lit lantern adds a light");
        let full = build(1.0).expect("a lit lantern adds a light");
        assert!(faint[0] > 0.0);
        for i in 0..3 {
            assert!((faint[i] - full[i]).abs() < 1e-4, "{faint:?} vs {full:?}");
        }
    }

    /// RENDER-02-18 (liannonfx-r69, replaces effects-r68's `a_world_light_shows_its_light_
    /// without_the_halo_disc`, whose halo-less rule left a bare ground pool): a world light marked
    /// by its caller draws the same halo and light as the data, and notes the halo's draw so the
    /// batch adds it as a screen value. The base (r68) drew no billboard for the marked light.
    #[test]
    fn a_world_light_draws_its_halo_and_marks_it_for_the_screen_add() {
        let script = format!(
            "{PRELUDE}
            local light = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            light:ElementLight():SetSphericalLight(0, 1, 1, 1, 1, 0, 0, 0)
            local halo = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            halo:ElementBillboard('circle.msh')
            pMovie = CDrwParticleMovie:new()
            local s = pMovie:AddScale()
            s:SetStart(3, 3, 3)
            s:SetEnd(3, 3, 3)
            s:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            local radiosity = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            radiosity:ElementSubObject(halo)
            radiosity:ElementSubObject(light)
            pObject = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            pObject:ElementMesh('lantern.msh')
            pObject:ElementSubObject(radiosity)
            EffectSave('Lantern')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Lantern").unwrap();
        let inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
        let billboards = |out: &Emitted| {
            out.draws
                .iter()
                .filter(|d| matches!(d, Draw::Billboard { .. }))
                .count()
        };
        let mut data = Emitted::default();
        evaluate(&lib, &inst, 0.3, &|_, _| 0.0, &mut data);
        assert_eq!(billboards(&data), 1, "{:?}", data.draws);
        assert_eq!(data.lights.len(), 1);
        assert!(
            data.world_halos.is_empty(),
            "an unmarked effect notes no halo"
        );
        let mut world = Emitted {
            world_light: true,
            ..Emitted::default()
        };
        evaluate(&lib, &inst, 0.3, &|_, _| 0.0, &mut world);
        assert_eq!(world.draws, data.draws, "the same lantern mesh and halo");
        assert_eq!(world.lights, data.lights, "the light itself is unchanged");
        assert_eq!(world.world_halos.len(), 1, "{:?}", world.world_halos);
        let halo = world.world_halos[0].clone();
        assert_eq!(halo.len(), 1);
        assert!(matches!(
            world.draws.get(halo.start),
            Some(Draw::Billboard { .. })
        ));
    }

    /// render-r64 (0x00871CD0): a light's reach is its far distance times the frame's axis
    /// length, with no floor - a `Radiosity` (far 1) under a 0.8 scale (a campfire's
    /// `LightMovie{size=8}` inside `Scale{min=0.1}`) reaches 0.8, where the base read 2.0.
    #[test]
    fn a_light_reach_is_far_times_the_frame_with_no_floor() {
        let script = format!(
            "{PRELUDE}
            pMovie = CDrwParticleMovie:new()
            local c = pMovie:EffectColor()
            c:SetRange(VEC_Color_RGBA_F32:new(0.8, 0.5, 0.2, 0), VEC_Color_RGBA_F32:new(0.8, 0.5, 0.2, 0))
            c:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            local s = pMovie:AddScale()
            s:SetStart(0.8, 0.8, 0.8)
            s:SetEnd(0.8, 0.8, 0.8)
            s:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            local light = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            light:ElementLight():SetSphericalLight(0, 1, 1, 1, 1, 0, 0, 0)
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            pObject:ElementSubObject(light)
            EffectSave('Small')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Small").unwrap();
        let inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
        let mut out = Emitted::default();
        evaluate(&lib, &inst, 0.3, &|_, _| 0.0, &mut out);
        let light = out.lights.first().expect("the light is drawn");
        assert!((light.range - 0.8).abs() < 1e-3, "{light:?}");
    }

    /// render-r66 item 1 (EFFECT-02-04, a deviation): an impact cue without a light of its own
    /// borrows the default world hit's light in the cue's own palette; the base drew no light.
    #[test]
    fn an_impact_without_a_light_borrows_the_world_hits_light_in_its_own_colour() {
        // The default world hit (line 0) carries a light of reach 15 next to a white billboard;
        // the target hit draws an orange billboard and ships no light (the Fire Ball's case).
        let script = format!(
            "{PRELUDE}
            local lm = CDrwParticleMovie:new()
            local light = ObjectLibrary:CreateNewEffect(lm)
            light:ElementLight():SetSphericalLight(0, 15, 1, 1, 1, 0, 0, 0)
            local wm = CDrwParticleMovie:new()
            local glow = ObjectLibrary:CreateNewEffect(wm)
            glow:ElementBillboard('glow.msh')
            pObject = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            pObject:ElementSubObject(glow)
            pObject:ElementSubObject(light)
            ObjectLibrary:AddObject(pObject, kGtCategoryEffect, 0, kGdEffectSpellHitWorld)
            pMovie = CDrwParticleMovie:new()
            local c = pMovie:EffectColor()
            c:SetRange(VEC_Color_RGBA_F32:new(1, 0.5, 0, 1), VEC_Color_RGBA_F32:new(1, 0.5, 0, 1))
            c:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            pObject = ObjectLibrary:CreateNewEffect(pMovie)
            pObject:ElementBillboard('burst.msh')
            EffectSave('Hit')
            local own = CDrwParticleMovie:new()
            local ownlight = ObjectLibrary:CreateNewEffect(own)
            ownlight:ElementLight():SetSphericalLight(0, 1, 1, 1, 1, 0, 0, 0)
            pObject = ObjectLibrary:CreateNewEffect(pMovie)
            pObject:ElementBillboard('burst.msh')
            pObject:ElementSubObject(ownlight)
            EffectSave('LitHit')"
        );
        let lib = lib(script.as_bytes());
        let hit = lib.named("Hit").unwrap();
        let mut inst = instance(hit, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
        inst.kind = 3;
        let mut out = Emitted::default();
        evaluate(&lib, &inst, 0.3, &|_, _| 0.0, &mut out);
        assert_eq!(out.lights.len(), 1, "{out:?}");
        // O2-9: a hit on one target borrows the data's standard light (reach 3, grey 0.5), not
        // the area hit's reach 15 at full colour.
        let light = out.lights[0];
        assert!(
            (light.range - STANDARD_LIGHT_REACH).abs() < 1e-3,
            "{light:?}"
        );
        for (got, want) in light.colour.iter().zip([0.5, 0.25, 0.0]) {
            assert!((got - want).abs() < 1e-3, "{light:?}");
        }
        // Only the hit's own billboard draws: the template's glow is not the hit's.
        assert_eq!(out.draws.len(), 1, "{:?}", out.draws);

        // The area hit (the world) keeps the template's reach and colour.
        inst.kind = 2;
        let mut out = Emitted::default();
        evaluate(&lib, &inst, 0.3, &|_, _| 0.0, &mut out);
        assert_eq!(out.lights.len(), 1, "{out:?}");
        assert!((out.lights[0].range - AREA_HIT_REACH).abs() < 1e-3);
        assert!((out.lights[0].colour[0] - 1.0).abs() < 1e-3);
        inst.kind = 3;

        // Not an impact (the resolve): no borrowed light.
        inst.kind = 6;
        let mut out = Emitted::default();
        evaluate(&lib, &inst, 0.3, &|_, _| 0.0, &mut out);
        assert!(out.lights.is_empty(), "{:?}", out.lights);

        // A hit that ships a light keeps only its own.
        let mut lit = instance(lib.named("LitHit").unwrap(), inst.target.clone());
        lit.kind = 3;
        let mut out = Emitted::default();
        evaluate(&lib, &lit, 0.3, &|_, _| 0.0, &mut out);
        assert_eq!(out.lights.len(), 1, "{:?}", out.lights);
        assert!((out.lights[0].range - 1.0).abs() < 1e-3, "{:?}", out.lights);
    }

    /// O2-9: the borrowed light lives as long as its shape says - 0.7 s for a hit on one target
    /// (the standard light's fade), and an area hit's never past its cue's own window - where the
    /// template's own shrink takes 2 s.
    #[test]
    fn a_borrowed_impact_light_does_not_outlive_its_cue() {
        let script = format!(
            "{PRELUDE}
            local lm = CDrwParticleMovie:new()
            local s = lm:AddScale()
            s:SetStart(1, 1, 1)
            s:SetEnd(0, 0, 0)
            s:SetRangeAndModes(0, 2, kDrwPlayClamped, kDrwPathLinear, kDrwDimTime)
            local light = ObjectLibrary:CreateNewEffect(lm)
            light:ElementLight():SetSphericalLight(0, 15, 1, 1, 1, 0, 0, 0)
            pObject = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            pObject:ElementSubObject(light)
            ObjectLibrary:AddObject(pObject, kGtCategoryEffect, 0, kGdEffectSpellHitWorld)
            pMovie = CDrwParticleMovie:new()
            local c = pMovie:EffectColor()
            c:SetRange(VEC_Color_RGBA_F32:new(1, 0.5, 0, 1), VEC_Color_RGBA_F32:new(1, 0.5, 0, 1))
            c:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            pObject = ObjectLibrary:CreateNewEffect(pMovie)
            pObject:ElementBillboard('burst.msh')
            EffectSave('Hit')"
        );
        let lib = lib(script.as_bytes());
        let hit = lib.named("Hit").unwrap();
        let at = |kind: u16, begin: f32, end: f32, now: f32| {
            let mut inst = instance(hit, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
            inst.kind = kind;
            inst.begin = begin;
            inst.end = end;
            let mut out = Emitted::default();
            evaluate(&lib, &inst, now, &|_, _| 0.0, &mut out);
            out.lights.first().map(|l| l.range)
        };
        // One target: lit at 0.3 s, gone by 0.8 s (the base held it for 2 s).
        assert!(at(3, 0.0, 0.0, 0.3).is_some_and(|r| r > 0.0));
        assert_eq!(at(3, 0.0, 0.0, 0.8), None);
        // An area hit whose cue window is 0.5 s: gone after it; with no window the shrink's own 2 s.
        assert!(at(2, 0.0, 0.5, 0.3).is_some());
        assert_eq!(at(2, 0.0, 0.5, 0.6), None);
        assert!(at(2, 0.0, 0.0, 0.6).is_some());
    }

    /// audit r63 C #2 (0x008A8910): the stamp's height is over the terrain vertex of the light's
    /// cell (`int(x / 1.4)`), not the interpolated ground, and the gate allows `FLT_EPSILON`
    /// below it. On a slope rising 0.5 per unit, a light at x 2.0, z 0.9 hangs 0.2 over its
    /// vertex (x 1.4, ground 0.7) - the base read the ground 1.0 under it and stamped nothing.
    #[test]
    fn the_ground_stamp_reads_the_cells_vertex_with_the_engines_tolerance() {
        let slope = |x: f32, _: f32| x * 0.5;
        let a = stamped_alpha([2.0, 0.0, 0.9], 1.0, &slope);
        assert!(a > POOL_LIGHT, "{a}");
        let want = (1.0f32 - 0.2 * 0.2).sqrt();
        assert!((a - POOL_LIGHT - 0.5 * want).abs() < 1e-3, "{a}");
        // A hair under the vertex (float noise) still stamps; a clear miss does not.
        let flat = |_: f32, _: f32| 1.0;
        assert!(stamped_alpha([3.0, 3.0, 1.0 - 6e-8], 1.0, &flat) > POOL_LIGHT);
        assert_eq!(stamped_alpha([3.0, 3.0, 0.9], 1.0, &flat), 1.0);
    }

    /// render-r64 item 5 (0x00871CD0): a spell cue's light (kind != 0) carries its data's reach
    /// and colour - the base drew it at 2.5x the colour and 4x the reach (light-r45, ours).
    #[test]
    fn a_spell_cue_light_keeps_its_data_reach_and_colour() {
        let script = format!(
            "{PRELUDE}
            pMovie = CDrwParticleMovie:new()
            local c = pMovie:EffectColor()
            c:SetRange(VEC_Color_RGBA_F32:new(0.3, 0.5, 0.9, 1), VEC_Color_RGBA_F32:new(0.3, 0.5, 0.9, 1))
            c:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            local s = pMovie:AddScale()
            s:SetStart(1.5, 1.5, 1.5)
            s:SetEnd(1.5, 1.5, 1.5)
            s:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            local light = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            light:ElementLight():SetSphericalLight(0, 1, 1, 1, 1, 0, 0, 0)
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            pObject:ElementSubObject(light)
            EffectSave('Cue')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Cue").unwrap();
        let mut inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
        inst.kind = 7;
        let mut out = Emitted::default();
        evaluate(&lib, &inst, 0.3, &|_, _| 0.0, &mut out);
        let light = out.lights.first().expect("the cue's light is drawn");
        assert!((light.range - 1.5).abs() < 1e-3, "{light:?}");
        for (got, want) in light.colour.iter().zip([0.3, 0.5, 0.9]) {
            assert!((got - want).abs() < 1e-3, "{light:?}");
        }
    }

    /// Round 41 (the owner's "purple disco"): a light takes a steady frame — the movie's spin
    /// and its hundredth-step random translation (the bindstone's `Rotation{range=0.5}` and
    /// `Translation{..., kDrwPathRandom, range=10}`) do not orbit or teleport it. Two moments
    /// of the effect clock give the same light position, the translation's midpoint.
    #[test]
    fn a_light_takes_a_steady_frame() {
        let script = format!(
            "{PRELUDE}
            pMovie = CDrwParticleMovie:new()
            local r = pMovie:AddRotation()
            r:SetAxisAndAngles(0, 0, 1, 0, 628 / 100, -1)
            r:SetRangeAndModes(0, 0.5, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            local t = pMovie:AddTranslation()
            t:SetStart(-2, 0, 4)
            t:SetEnd(2, 0, 4)
            t:SetRangeAndModes(0, 10, kDrwPlayLooped, kDrwPathRandom, kDrwDimTime)
            local s = pMovie:AddScale()
            s:SetStart(4, 4, 4)
            s:SetEnd(4, 4, 4)
            s:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            local light = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            light:ElementLight():SetSphericalLight(1, 1, 1, 1, 1, 0, 0, 0)
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            pObject:ElementSubObject(light)
            EffectSave('Bindstone')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Bindstone").unwrap();
        let at = |now: f32| {
            let inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
            let mut out = Emitted::default();
            evaluate(&lib, &inst, now, &|_, _| 0.0, &mut out);
            out.lights.first().map(|l| l.pos)
        };
        let a = at(0.05);
        let b = at(0.42);
        let (Some(a), Some(b)) = (a, b) else {
            panic!("the light must be drawn at both moments");
        };
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < 1e-4, "{a:?} vs {b:?}");
        }
        // The translation's midpoint (0, 0, 4), over the target at (10, 20, 1).
        assert!(
            (a[0] - 10.0).abs() < 1e-4 && (a[1] - 20.0).abs() < 1e-4,
            "{a:?}"
        );
        assert!((a[2] - 5.0).abs() < 1e-4, "{a:?}");
    }

    #[test]
    fn a_bone_moves_the_object_and_a_target_colour_tints() {
        let script = format!(
            "{PRELUDE}
            pMovie = CDrwParticleMovie:new()
            local c = pMovie:EffectTargetColor()
            c:SetRange(VEC_Color_RGBA_F32:new(1, 1, 1, 0), VEC_Color_RGBA_F32:new(1, 1, 1, 1))
            c:SetRangeAndModes(0, 2, kDrwPlayClamped, kDrwPathLinear, kDrwDimTime)
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            pObject:SetBone(kDrwBoneHead)
            pObject:ElementMesh('effect_spell_sphere_materialize.msh')
            EffectSave('Fade')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Fade").unwrap();
        let anchor = Anchor::standing(Frame::turned([5.0, 5.0, 2.0], 1.0), 2.0);
        let inst = instance(o, Placement::Figure(Box::new(anchor)));
        let mut out = Emitted::default();
        evaluate(&lib, &inst, 1.0, &|_, _| 0.0, &mut out);
        assert!((out.tint.unwrap()[3] - 0.5).abs() < 1e-5);
        let Draw::Mesh { frame, .. } = &out.draws[0] else {
            panic!("a mesh");
        };
        assert!(
            (frame.pos[2] - (2.0 + 2.0 * 0.88)).abs() < 1e-4,
            "{frame:?}"
        );
    }

    /// lights21: a bone the data names by text (`bone="tail04"`, the orc titan's fire) sits on
    /// that bone of the figure's own skeleton (0x008B69D0 finds the kept name); a figure whose
    /// skeleton lacks it puts the object at its origin, the engine's lookup miss.
    #[test]
    fn a_skeleton_bone_the_figure_lacks_is_its_origin() {
        let script = format!(
            "{PRELUDE}
            pMovie = CDrwParticleMovie:new()
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            pObject:SetBone('tail04')
            pObject:ElementMesh('effect_spell_sphere_materialize.msh')
            EffectSave('Tail')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Tail").unwrap();
        assert_eq!(lib.objects[o].bone, SKELETON_BONE_BASE);
        assert_eq!(lib.skeleton_bone_names(), ["tail04".to_string()]);
        let place = |named: Vec<Option<[f32; 3]>>| {
            let mut anchor = Anchor::standing(Frame::turned([5.0, 5.0, 2.0], 0.0), 2.0);
            anchor.named = named;
            let mut out = Emitted::default();
            evaluate(
                &lib,
                &instance(o, Placement::Figure(Box::new(anchor))),
                1.0,
                &|_, _| 0.0,
                &mut out,
            );
            match &out.draws[0] {
                Draw::Mesh { frame, .. } => frame.pos,
                other => panic!("a mesh, not {other:?}"),
            }
        };
        let on_tail = place(vec![Some([0.0, -1.5, 0.8])]);
        assert!(
            (on_tail[1] - 3.5).abs() < 1e-4 && (on_tail[2] - 2.8).abs() < 1e-4,
            "{on_tail:?}"
        );
        let missing = place(Vec::new());
        assert!(
            (missing[0] - 5.0).abs() < 1e-4
                && (missing[1] - 5.0).abs() < 1e-4
                && (missing[2] - 2.0).abs() < 1e-4,
            "{missing:?}"
        );
    }

    #[test]
    fn a_projectile_flies_from_the_source_to_the_target() {
        let f = flight(
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            restriction::PROJECTILE,
            0.25,
            1.0,
        );
        assert!((f.pos[0] - 2.5).abs() < 1e-5);
        // The y axis points along the line.
        assert!((f.axis(1)[0] - 1.0).abs() < 1e-5);
    }

    /// A projectile's global trail puts its copies on the flight behind the head. The *offset*
    /// of particle `i` is the trail track's own value **wrapped by the play mode** - the engine's
    /// value function for a Looped/Linear/Time track with a trail constant
    /// (0x00CFC1D8's table, slot `frac`-family 0x00815DB0, picked by `SetRangeAndModes`
    /// 0x0086B7D0) returns `frac((clock - begin)/range + trail * index / count)`, and
    /// 0x008AD1F0 subtracts `SetGlobalTrailTime * value` from the clock. So the copies stand on
    /// the buffer's ladder `0.5 * {0, 1/4, 2/4, 3/4}` in **that** per-index order, not on the
    /// unwrapped `0.5 * i / 4` of an older build (the engine's wrap disproves it: with
    /// four particles the ladder's per-index order rotates as the clock advances, the set does
    /// not).
    #[test]
    fn a_flying_object_with_a_global_trail_leaves_its_copies_behind() {
        // The arrow's movie: 4 particles, a global trail of range 0.5 s with the trail -1.
        let script = format!(
            "{PRELUDE}
            pMovie = CDrwParticleMovie:new()
            pMovie:SetNumberOfParticles(4)
            pMovie:SetGlobalTrailTime(0.5)
            local g = pMovie:EffectGlobalTrail()
            g:SetRangeAndModes(0, 0.5, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            g:SetTrailConstant(-1)
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsProjectile, 1)
            pObject:ElementMesh('equipment_weapon_elf_arrow.msh')
            EffectSave('Arrow')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Arrow").unwrap();
        // 5 s long, from x = 0 to x = 50: 10 cells a second.
        let mut inst = instance(o, Placement::Point(Frame::at([50.0, 0.0, 0.0])));
        inst.source = Some(Placement::Point(Frame::at([0.0, 0.0, 0.0])));
        let at = |now: f32| -> Vec<f32> {
            let mut out = Emitted::default();
            evaluate(&lib, &inst, now, &|_, _| 0.0, &mut out);
            out.draws
                .iter()
                .map(|d| match d {
                    Draw::Mesh { frame, .. } => frame.pos[0],
                    _ => panic!("a mesh"),
                })
                .collect()
        };
        // At 2 s the head is at x = 20 and the clock's position in the buffer is `u = 4`;
        // value_i = frac(4 - i/4) = {0, 3/4, 1/2, 1/4}, so the copy i sits 10 * 0.5 * value_i
        // cells behind: exactly the engine's (0x00815DB0) values for the four indices.
        let at2 = at(2.0);
        assert_eq!(at2.len(), 4);
        for (i, x) in at2.iter().enumerate() {
            let value = (4.0 - 0.25 * i as f32).fract();
            assert!((x - (20.0 - 5.0 * value)).abs() < 1e-3, "{at2:?}");
        }
        // The set of copies is the buffer's ladder however far the clock has run: with four
        // particles the values are the quarter steps, so the copies snap to the 1.25-cell grid
        // behind the flight (the streak re-uses the same four cells as the clock ticks on).
        let sorted = |v: &[f32]| {
            let mut v = v.to_vec();
            v.sort_by(f32::total_cmp);
            v
        };
        assert_eq!(sorted(&at2), vec![16.25, 17.5, 18.75, 20.0], "{at2:?}");
        let at21 = at(2.1);
        assert_eq!(sorted(&at21), vec![16.25, 17.5, 18.75, 20.0], "{at21:?}");
        // No copy runs ahead of the flight's head (x = 10 * now), and each is at most the
        // trail's own seconds (0.5 s = 5 cells) behind it.
        assert!(at21.iter().all(|x| *x <= 21.0 + 1e-3), "{at21:?}");
        assert!(at21.iter().all(|x| *x >= 21.0 - 5.0 - 1e-3), "{at21:?}");
    }

    /// r63c: two distinct lights at one spot both draw. The `same_spot` dedup r63 put under
    /// the light push dropped the second of them — it compared only the position and the
    /// reach, never the colour. Repeated lights at one spot (a power pick walked at every
    /// particle) are the engine's own; the ground stamp's clamp holds them (0x008A8910).
    #[test]
    fn two_lights_at_one_spot_both_draw() {
        let script = format!(
            "{PRELUDE}
            local red = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            red:ElementLight():SetSphericalLight(0, 4, 1, 0, 0, 0, 0, 0)
            local blue = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            blue:ElementLight():SetSphericalLight(0, 4, 0, 0, 1, 0, 0, 0)
            pMovie = CDrwParticleMovie:new()
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            pObject:ElementSubObject(red)
            pObject:ElementSubObject(blue)
            EffectSave('TwinLights')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("TwinLights").unwrap();
        let inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
        let mut out = Emitted::default();
        evaluate(&lib, &inst, 0.5, &|_, _| 0.0, &mut out);
        assert_eq!(out.lights.len(), 2, "{:?}", out.lights);
        assert!(out.lights[0].colour[0] > 0.0 && out.lights[0].colour[2] < 0.01);
        assert!(out.lights[1].colour[2] > 0.0 && out.lights[1].colour[0] < 0.01);
    }

    /// A `Choose` movie walks its pick at every particle (0x008AD1F0 -> 0x008AD8B0, EFFECT-01-05),
    /// and the pick's own movie draws every particle of it: 2 outer particles x 4 inner = 8.
    /// (r63c pinned 4 here, the once-per-movie walk audit r63 C #1 found to be a regression.)
    #[test]
    fn a_choose_movie_draws_its_pick_at_every_particle() {
        let script = format!(
            "{PRELUDE}
            pMovie = CDrwParticleMovie:new()
            pMovie:SetNumberOfParticles(2)
            local ch = pMovie:EffectChoose()
            ch:SetRangeAndModes(0, 1, kDrwPlayClamped, kDrwPathLinear, kDrwDimPower)
            subMovie = CDrwParticleMovie:new()
            subMovie:SetNumberOfParticles(4)
            local t = subMovie:AddTranslation()
            t:SetStart(2, 0, 0)
            t:SetEnd(2, 0, 0)
            t:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimParticle)
            local sub = ObjectLibrary:CreateNewEffect(subMovie)
            sub:ElementBillboard('effect_spell_flare.msh')
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            pObject:ElementSubObject(sub)
            EffectSave('Chooser')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Chooser").unwrap();
        let inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
        let mut out = Emitted::default();
        evaluate(&lib, &inst, 0.5, &|_, _| 0.0, &mut out);
        assert_eq!(out.draws.len(), 8, "{:?}", out.draws);
    }

    /// Audit r63 C #1: a `Choose{dim=kDrwDimParticle}` movie over N particles draws N elements,
    /// each particle its own pick (the shipped Hypnotize, Forget, AreaEffect, StoneHit ...
    /// clouds). The once-per-movie walk drew 1.
    #[test]
    fn a_per_particle_choose_draws_one_pick_per_particle() {
        let script = format!(
            "{PRELUDE}
            local a = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            a:ElementBillboard('effect_spell_flare.msh')
            local b = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            b:ElementBillboard('effect_spell_glow.msh')
            pMovie = CDrwParticleMovie:new()
            pMovie:SetNumberOfParticles(6)
            local ch = pMovie:EffectChoose()
            ch:SetRangeAndModes(0, 1, kDrwPlayLooped, kDrwPathLinear, kDrwDimParticle)
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            pObject:ElementSubObject(a)
            pObject:ElementSubObject(b)
            EffectSave('Cloud')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Cloud").unwrap();
        let inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
        let mut out = Emitted::default();
        evaluate(&lib, &inst, 0.5, &|_, _| 0.0, &mut out);
        assert_eq!(out.draws.len(), 6, "{:?}", out.draws);
        let meshes: std::collections::BTreeSet<String> = out
            .draws
            .iter()
            .map(|d| match d {
                Draw::Billboard { mesh, .. } => format!("{mesh:?}"),
                _ => panic!("a billboard"),
            })
            .collect();
        assert_eq!(
            meshes.len(),
            2,
            "each particle picks by its index: {meshes:?}"
        );
    }

    /// EFFECT-01-14 (RND-01): a movie with a global trail draws each particle where the object
    /// was `SetGlobalTrailTime * value` seconds ago (0x008AD1F0's trail branch, the history
    /// 0x0086BC80/0x0086BDA0), not at the object's current position. A blade that travels +x
    /// leaves its particles behind it; calm before the first move has none to trail yet.
    #[test]
    fn a_global_trail_leaves_the_particles_behind_a_moving_object() {
        let script = format!(
            "{PRELUDE}
            pMovie = CDrwParticleMovie:new()
            pMovie:SetNumberOfParticles(4)
            pMovie:SetGlobalTrailTime(0.5)
            local g = pMovie:EffectGlobalTrail()
            g:SetRangeAndModes(0, 0.5, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            g:SetTrailConstant(-1)
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            pObject:ElementBillboard('effect_spell_flare.msh')
            EffectSave('Wake')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Wake").unwrap();
        let mut trails = Trails::default();
        // The object walks +x a tenth of a unit a frame for a second.
        let mut last = Vec::new();
        for step in 0..=10u16 {
            let now = f32::from(step) * 0.1;
            let inst = instance(o, Placement::Point(Frame::at([now, 0.0, 0.0])));
            let mut out = Emitted::default();
            evaluate_with(
                &lib,
                &inst,
                now,
                &|_, _| 0.0,
                None,
                Some(&mut trails),
                &mut out,
            );
            last = out
                .draws
                .iter()
                .map(|d| match d {
                    Draw::Billboard { centre, .. } => centre[0],
                    _ => f32::NAN,
                })
                .collect();
        }
        assert_eq!(last.len(), 4);
        let here = 1.0_f32;
        assert!(
            last.iter().all(|x| x.is_finite() && *x <= here + 1e-3),
            "no particle runs ahead of the object: {last:?}"
        );
        let behind = last.iter().filter(|x| here - **x > 0.1).count();
        assert!(
            behind >= 1,
            "the trail leaves particles behind the blade: {last:?}"
        );
        assert!(
            trails.len((1, o as u32, 1)) >= 2,
            "the movie keeps its position history"
        );
        // The history is trimmed to the movie's own seconds: a sample is never older than the
        // buffer plus the one the interpolation needs.
        assert!(trails.len((1, o as u32, 1)) < 32);
    }

    /// render-r64 item 3: the fall's smoke is the data's `Destroy` (`object_effect_tests.lua`,
    /// "Building Build/Destroy"): 40 `Smoke` particles whose helper turns each one by a random
    /// angle round z (`Rotation{axis="z", dim=kDrwDimParticle, path=kDrwPathRandom}`, 0..360) before
    /// its `velocity={6,0,1}` - so they fly out on every side and move over the window (emitted
    /// particles, not one standing texture). Corpus; skipped without `SPELLFORCE_CORPUS`.
    #[test]
    fn the_shipped_destroy_smoke_flies_out_on_every_side() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let read = |p: &str| std::fs::read(root.join(p)).ok();
        let lib = EffectLibrary::load(&read).unwrap();
        let o = lib.named("Destroy").expect("the data ships Destroy");
        let at = |now: f32| {
            let mut inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, 1.0])));
            // The host's key for a fall (`effects_view`: 7 000 000 + 0x1_0000 + the building).
            inst.key = 7_000_000 + 0x1_0000 + 12;
            inst.begin = 1000.0;
            inst.end = 1006.0;
            let now = now + 1000.0;
            let mut out = Emitted::default();
            evaluate(&lib, &inst, now, &|_, _| 0.0, &mut out);
            out.draws
                .iter()
                .map(|d| match d {
                    Draw::Billboard { centre, .. } => *centre,
                    Draw::Mesh { frame, .. } | Draw::Decal { frame, .. } => frame.pos,
                })
                .collect::<Vec<_>>()
        };
        let mid = at(2.0);
        eprintln!("Destroy at 2 s: {} particles", mid.len());
        assert!(mid.len() >= 20, "{}", mid.len());
        let east = mid.iter().filter(|p| p[0] > 10.5).count();
        let west = mid.iter().filter(|p| p[0] < 9.5).count();
        let north = mid.iter().filter(|p| p[1] > 20.5).count();
        let south = mid.iter().filter(|p| p[1] < 19.5).count();
        eprintln!("east {east} west {west} north {north} south {south}");
        assert!(east > 0 && west > 0 && north > 0 && south > 0, "{mid:?}");
        let later = at(3.0);
        let moved: f32 = mid
            .iter()
            .zip(&later)
            .map(|(a, b)| (a[0] - b[0]).abs() + (a[1] - b[1]).abs())
            .sum();
        assert!(moved > 1.0, "the smoke stands still: {moved}");
    }

    /// r63c: the ground pool rides the light colour's alpha per light, read at the light's own
    /// cell (0x008A8910: the stamp samples the terrain there once, and skips unless
    /// `0 <= height <= reach`): a falloff light within reach above the ground carries
    /// `POOL_LIGHT..+0.5`, one at its reach or under the ground carries 1.0 (no stamp) - the
    /// first r63 cut computed the height per pixel under the light instead.
    #[test]
    fn the_ground_pool_encodes_the_light_own_cell_height() {
        let script = format!(
            "{PRELUDE}
            pMovie = CDrwParticleMovie:new()
            local light = ObjectLibrary:CreateNewEffect(CDrwParticleMovie:new())
            light:ElementLight():SetSphericalLight(0, 4, 1, 0.8, 0.4, 0, 0, 0)
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsParent, 1)
            pObject:ElementSubObject(light)
            EffectSave('Lamp')"
        );
        let lib = lib(script.as_bytes());
        let o = lib.named("Lamp").unwrap();
        let alpha_at = |z: f32, ground: f32| {
            let inst = instance(o, Placement::Point(Frame::at([10.0, 20.0, z])));
            let mut out = Emitted::default();
            evaluate(&lib, &inst, 0.5, &move |_, _| ground, &mut out);
            let l = out.lights.first().expect("the lamp adds a light");
            l.colour[3]
        };
        // 1 unit up with a reach of 4: pool sqrt(16-1)=3.87, share 0.97.
        let a = alpha_at(1.0, 0.0);
        assert!(
            (a - (POOL_LIGHT + 0.5 * 3.873_f32 / 4.0)).abs() < 0.01,
            "{a}"
        );
        // Just inside the reach: a small pool. At its reach the pool's radius is 0 - the
        // sprite would be nothing - and above it the stamp is skipped: no pool, alpha 1.
        let a = alpha_at(3.0, 0.0);
        assert!(
            (a - (POOL_LIGHT + 0.5 * 2.646_f32 / 4.0)).abs() < 0.01,
            "{a}"
        );
        assert!((alpha_at(4.0, 0.0) - 1.0).abs() < 1e-4);
        assert!((alpha_at(6.0, 0.0) - 1.0).abs() < 1e-4);
        // Under the ground: no pool (the first cut stamped a full one here).
        assert!((alpha_at(1.0, 4.0) - 1.0).abs() < 1e-4);
    }
}
