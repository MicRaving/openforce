// SPDX-License-Identifier: GPL-3.0-or-later
//! The visual effects of the running game (EFFECT-01): the effect library built from the
//! install's scripts, and per frame the effect instances of what the sim and the scripts publish.
//!
//! * the sim's effect records (`World::visual_effects`: casts, resolves, hits, damage ticks,
//!   resists) are looked up by type and spell line;
//! * the scripts' effects (`SetEffect`) by their number, on figures, on objects by script id
//!   (the start monument) and on map positions.
//!
//! The clock is the sim tick plus the frame's fraction, in seconds, so an effect plays the same
//! on every machine. The figures are placed where they are drawn and their bones taken from the
//! pose they are drawn in.

use sf_game::effects::EffectAt;
use sf_game::figure::figure_flags;
use sf_game::{Cell, World};
use sf_render::effects::eval::{BONE_CROWN, BONE_HEAD, BONE_LOOKUPS};
use sf_render::effects::library::PLAYER_BIND;
use sf_render::effects::movie::Frame;
use sf_render::effects::{
    Anchor, EffectArt, EffectBatch, EffectInstance, EffectLibrary, Emitted, Placement,
};
use sf_render::monument::{claimed_record, monument_clip, working_effect, MonumentClip};
use sf_render::std_camera::{HeightGrid, CELL_SIZE, HEIGHT_UNIT};
use sf_render::{Art, BoneLookup, Camera, ClipKind, FigureModel};
use sf_scriptapi::cutscene::{Cutscene, FigureEffect};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The first random-seed key of the loot shimmers (clear of the sim's records and the scripts').
const LOOT_KEY: u32 = 2_000_000;
/// The loot shimmer's brightness (ours, the owner's round-35 finding): its alpha scales the
/// billboard and the light the effect casts, so a value under 1 dims both.
const LOOT_ALPHA: f32 = 0.45;
/// The first random-seed key of the map objects' own effects (`RegisterObjectEffect`).
const OBJECT_EFFECT_KEY: u32 = 3_000_000;
/// The first random-seed key of the scripts' own effects (`SetEffect`, the map's state
/// machines): the start monument's glow rides here, on objects and map positions.
const SCRIPT_EFFECT_KEY: u32 = 1_000_000;
/// The first random-seed key of the monuments' own effects (RENDER-01-26).
const MONUMENT_KEY: u32 = 4_000_000;
/// The keys of the specials' own object effects (the bindstone's `Bindstone` light, H5).
const SPECIAL_EFFECT_KEY: u32 = 5_000_000;
/// The first random-seed key of the buildings' burn and fall effects (the
/// `kGdEffectBuilding` family; worldfx-r47).
const BURN_KEY: u32 = 7_000_000;

/// The held bindstone's open-ended `MonumentBind` (the stone-to-stone `kGdEffectPlayerBind`
/// record of 0x006BAFB0; distinct from the stone's purple `Bindstone` at `SPECIAL_EFFECT_KEY`
/// and from the bind's own burst at `BIND_KEY`).
const BIND_HELD_KEY: u32 = 6_500_000;
/// The first random-seed key of a held monument's open-ended claim record
/// (`kGdEffectMonumentClaimed`, EFFECT-02-07).
const CLAIMED_KEY: u32 = 6_700_000;
/// The first random-seed key of a bindstone bind's `MonumentBind` burst (the
/// `kGdEffectPlayerBind` registration's own effect; worldfx-r47).
const BIND_KEY: u32 = 6_000_000;
/// How long the bind burst plays: 0x006BAFB0's figure-to-stone `kGdEffectPlayerBind` record
/// lasts 0x14 = 20 ticks, 2 s (worldfx-r47 took the bind sound's 2.746 s, rounded to 3).
const MONUMENT_BIND_SECONDS: f32 = 2.0;
/// The first random-seed key of the scene's own effects (`FrameInput::scene_effects`).
const SCENE_EFFECT_KEY: u32 = 8_000_000;
/// The first random-seed key of a building's own sub-object effects (`AttachEffect`,
/// `object_building_init.lua`; RENDER-01-40): one instance per placement and effect, open
/// ended (they run while the building stands).
const BUILDING_SUB_KEY: u32 = 12_000_000;
/// The first random-seed key of a blow's blood spray (EFFECT-02-09).
const BLOOD_KEY: u32 = 9_000_000;
/// The lake waves' keys (RENDER-01-67): one per vertex record.
const LAKE_WAVE_KEY: u32 = 13_000_000;

/// Whether the lakes play their own surface effect (RENDER-01-67, render158): a restored
/// effect, so it shows at Lighting Extreme only and the lower tiers keep their picture
/// (round 26's rule for new effects).
fn lake_waves_on() -> bool {
    sf_render::quality::extreme_lights()
}

/// How long a blow's blood instance plays: 0x007D9660 spawns the effect object with a 1 s window
/// (0x00883BD0).
const BLOOD_SECONDS: f32 = 1.0;
/// The first random-seed key of the dialog and merchant marks over NPCs' heads.
const TALK_MARK_KEY: u32 = 5_000_000;

/// Whether `OPENFORCE_FX_DEBUG` is set (read once, perf2-r45: the frame asked per effect
/// instance): print what each effect instance evaluated to, for the effect probes.
static FX_DEBUG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Whether the effect instances evaluate on the pose pool (`OPENFORCE_FX_PAR=0` turns it off).
static FX_PAR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// One instance's evaluation, with what it reads (appcpu-r61).
struct EvalJob<'a> {
    lib: &'a EffectLibrary,
    inst: &'a EffectInstance,
    now: f32,
    floor: &'a (dyn Fn(f32, f32) -> f32 + Sync),
    /// A world light: its `Radiosity` halo adds as a screen value (RENDER-02-18).
    world_light: bool,
    /// An elf or dark elf building lantern's Modern brightness (FX-01-R33-elflight33-1).
    lantern_boost: Option<f32>,
    /// The owner's colour a `kDrwDimPlayer` colour track reads (the `Aura2` ring, lights21).
    player: Option<[f32; 3]>,
    /// How Lighting Extreme treats the instance's lights (ours, RENDER-01-R34-xlight34-2/-3).
    light_class: sf_render::effects::LightClass,
}

/// The effects whose light is a fire's or a torch's and may cast shadows at Lighting Extreme
/// (ours, owner 2026-12-08): the shipped campfire and torches, the burning building and the
/// weapons that burn.
const FIRE_EFFECTS: [&str; 14] = [
    "GateTorch",
    "SmallGateTorch",
    "Campfire",
    "Torch",
    "Torch2",
    "Torch3",
    BURNING_EFFECT,
    "WeaponFire",
    "WeaponFireSword",
    "WeaponFireSword2",
    "WeaponFireBlade",
    "WeaponFireBladeLong",
    "WeaponFireStaff",
    "WeaponFireHammer",
];

/// The fires whose light hangs at the top of their flame at Lighting Extreme.
const FLAME_EFFECTS: [&str; 5] = ["Campfire", "Torch", "Torch2", "Torch3", BURNING_EFFECT];

/// The fires that take our own flame at Lighting Extreme (RENDER-01-R36-xlight36-3). A burning
/// building keeps its own: its many dense flames wash out to white under ours.
const OUR_FLAMES: [&str; 6] = [
    "Campfire",
    "Torch",
    "Torch2",
    "Torch3",
    "GateTorch",
    "SmallGateTorch",
];

/// The burning building's effect: a passing light, not a standing one.
const BURNING_EFFECT: &str = "BuildingFire";

fn eval_job<'a>(job: &EvalJob<'a>) -> Emitted<'a> {
    eval_job_with(job, None)
}

/// [`eval_job`] with the effect objects' trail histories (EFFECT-01-14).
fn eval_job_with<'a>(
    job: &EvalJob<'a>,
    trails: Option<&mut sf_render::effects::Trails>,
) -> Emitted<'a> {
    let mut out = Emitted {
        world_light: job.world_light,
        lantern_boost: job.lantern_boost,
        light_class: job.light_class,
        ..Emitted::default()
    };
    sf_render::effects::evaluate_with(
        job.lib, job.inst, job.now, job.floor, job.player, trails, &mut out,
    );
    out
}

/// The last frame's effect counts (qa-reveal-r48's probe): the effect instances evaluated, the
/// draw runs and the vertices the built batch holds. The engine draws effects in the scene's own
/// passes; this is the number a scenario's `print render.effects` reports, so an absent effect
/// (the eye-pass culls it, the record never fired) shows as a zero.
static LAST_FX_INSTANCES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LAST_FX_RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LAST_FX_VERTICES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The last frame's effect lights as the shaders receive them (render-r64: the probe's
/// `render.effects.lights`): `(position, reach, colour, draws)`, the colour one draw's (its alpha
/// the ground-stamp code) and `draws` how many identical draws the slot stands for.
type LightRow = ([f32; 3], f32, [f32; 4], u32);
static LAST_FX_LIGHTS: std::sync::Mutex<Vec<LightRow>> = std::sync::Mutex::new(Vec::new());

/// The objects of the last frame's instances that put anything in the world (a draw or a
/// light), and the saved names of the library's objects (render-r65: the probe's
/// `render.effects.named`, so a scenario names the effect it expects instead of counting).
static LAST_FX_OBJECTS: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

/// Where the loot shimmer (LOOT-01-10) hung last frame, one row per corpse that still held loot:
/// the anchor's root (the drawn feet), the chest bone `kDrwBoneChest` the effect hangs on, the
/// size it scales by and the rest transform the anchor took from the **drawn** pose. The probe's
/// `render.effects.loot`; a scenario proves the shimmer sits on the body the scene drew (the
/// owner's 2026-12-02 "loot lights are not aligned with the corpses anymore") instead of judging
/// a picture, and `rest_roll`/`rest_slide` say which rest the anchor copied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LootAnchor {
    pub slot: u16,
    pub root: [f32; 3],
    pub chest: [f32; 3],
    pub size: f32,
    pub rest_roll: f32,
    pub rest_slide: [f32; 2],
}
static LAST_FX_LOOT: std::sync::Mutex<Vec<LootAnchor>> = std::sync::Mutex::new(Vec::new());

/// The `kGdEffect*` types the last frame's sim effect records drew (the probe's
/// `render.effects.kinds`): a register row may be an object no `EffectSave` name points at (the
/// produced figure's appearance, kind 8), so the type is what a scenario can prove.
static LAST_FX_KINDS: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());

/// One effect instance of the last frame as the classification census lists it (the probe's
/// `render.effects.classes`; the plight57 audit): which effect, where, how Lighting Extreme
/// classes it (standing -> the world light grid, else the moving list), the light its data
/// carries, the light derived from what it adds, and the facts the class is decided from.
#[derive(Clone, Debug, PartialEq)]
pub struct ClassRow {
    pub name: String,
    pub cell: [i32; 2],
    pub fixed: bool,
    /// Light draws of the instance's own (data and our flame).
    pub data: usize,
    /// The range of the light derived from what it adds, when the rule makes one.
    pub derived: Option<f32>,
    /// The emission's power, the derived light's source.
    pub power: f32,
    pub target: &'static str,
    pub source: bool,
    pub window: bool,
    pub spell: bool,
    pub world: bool,
    pub figure: bool,
    pub fire: bool,
    pub flame: bool,
    pub haze: bool,
}
static LAST_FX_CLASSES: std::sync::Mutex<Vec<ClassRow>> = std::sync::Mutex::new(Vec::new());

/// Whether the classification census is collected (`OPENFORCE_FX_CENSUS`, read once): a tool
/// of the audit, off in every ordinary run (listing the emission costs a pass over every draw).
fn census_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OPENFORCE_FX_CENSUS").is_some())
}

/// Whether the probe-only statics below are rebuilt each frame (auditshell76,
/// REPORT.md:555): in ordinary play nobody reads them, so the rebuilds (nine Mutex
/// statics, a second walk over the instances, a fresh figures map, a String per
/// subpart row) are pure cost in exactly the large battles that can least spare it.
/// Armed at scenario/probe initialization, before the first captured frame: a scenario
/// run's pins (`scenario::apply_run_pins`, which sets `OPENFORCE_NOVSYNC`) and the
/// harness's `OPENFORCE_SCENARIOS` both precede the first frame, and the census env
/// implies it. The probe readers also arm it (the in-process tests that read a probe
/// without scenario pins get the rebuilt statics from the next frame on).
static FX_PROBE_ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn fx_probe_active() -> bool {
    FX_PROBE_ARMED.load(std::sync::atomic::Ordering::Relaxed) || fx_probe_env()
}

fn fx_probe_env() -> bool {
    // Re-checked until one is seen: a process that runs ordinary frames first and a
    // scenario later (the in-process tests) must still arm when the scenario's pins
    // land, not cache the earlier absence for good.
    static SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SEEN.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    let on = census_on()
        || std::env::var_os("OPENFORCE_SCENARIOS").is_some_and(|v| !v.is_empty())
        || std::env::var_os("OPENFORCE_NOVSYNC").is_some();
    if on {
        SEEN.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    on
}

/// Arm the probe statics for the rest of the process (a probe reader was called).
fn arm_fx_probe() {
    FX_PROBE_ARMED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The last frame's effect classes (see [`ClassRow`]), in instance order.
pub fn classes_json() -> serde_json::Value {
    arm_fx_probe();
    let rows = LAST_FX_CLASSES
        .lock()
        .map(|r| r.clone())
        .unwrap_or_default();
    let round = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
    serde_json::json!(rows
        .into_iter()
        .map(|r| serde_json::json!({
            "name": r.name,
            "cell": r.cell,
            "fixed": r.fixed,
            "data": r.data,
            "derived": r.derived.map(round),
            "power": round(r.power),
            "target": r.target,
            "source": r.source,
            "window": r.window,
            "spell": r.spell,
            "world": r.world,
            "figure": r.figure,
            "fire": r.fire,
            "flame": r.flame,
            "haze": r.haze,
        }))
        .collect::<Vec<_>>())
}

static FX_SAVED_NAMES: std::sync::Mutex<BTreeMap<usize, String>> =
    std::sync::Mutex::new(BTreeMap::new());

/// One building sub-object effect the last frame drew (RENDER-01-47): the building kind, its
/// cell, the effect's saved name, the centroid of what it drew in the world (the crystal's own
/// box, the fog's particles) and the turn about the vertical it drew at (the crystals'
/// `Rotation{}` is the phase a save and a load must keep).
#[derive(Clone, Debug, PartialEq)]
pub struct SubpartPlacement {
    pub kind: u8,
    pub cell: Cell,
    pub name: String,
    pub pos: [f32; 3],
    /// The drawn direction in degrees, `0..360` about the vertical: the first draw's x axis
    /// (a mesh or a decal), else a billboard's heading. `None` when the effect drew nothing.
    pub turn: Option<f32>,
}

/// The turn about the vertical of what one instance draws, in degrees `0..360` (a probe reads
/// the crystals' `Rotation{}` phase; RENDER-01-47): the first draw's x axis, or a billboard's
/// heading. The frames are game space (x east, y north, z up).
fn drawn_turn(out: &Emitted<'_>) -> Option<f32> {
    use sf_render::effects::eval::Draw;
    let turn = match out.draws.first()? {
        Draw::Mesh { frame, .. } | Draw::Decal { frame, .. } => {
            let x_axis = frame.rows.first()?;
            let x = *x_axis.first()?;
            let y = *x_axis.get(1)?;
            y.atan2(x).to_degrees()
        }
        Draw::Billboard { heading, .. } => heading.to_degrees(),
    };
    Some(turn.rem_euclid(360.0))
}

/// The last frame's building sub-object effects (the probe's `render.effects.subparts`): what
/// each drawn building of a kind with `AttachEffect` rows carries, and where.
static LAST_FX_SUBPARTS: std::sync::Mutex<Vec<SubpartPlacement>> =
    std::sync::Mutex::new(Vec::new());

/// The last frame's highest tower shot start over its shooter's feet, in units (effects-r68:
/// the probe's `render.effects.tower_shot_lift`; 0 with no tower shot or a shot from the feet).
/// A cue with `bonesource="Shoot"` leaves from the tower's `Shoot` bone (RENDER-02-17).
static LAST_TOWER_SHOT_LIFT: std::sync::Mutex<f32> = std::sync::Mutex::new(0.0);

/// The last frame's mindbreaker orb height over its cell's ground, in units (EFFECT-02-10; the
/// probe's `render.effects.orb_lift`). The orb hangs on the tower's `Shoot` bone, 7.79 over its
/// foot; 0 with no kind-32 record in view.
static LAST_ORB_LIFT: std::sync::Mutex<f32> = std::sync::Mutex::new(0.0);

/// One talk mark the last frame drew (RENDER-02-17, the probe's `render.effects.talk_mark`): the
/// figure's slot, the effect's saved name, and the heights its anchor reads over the figure's
/// feet - the `crown` height the anchor uses, the crown bone's own, the `Head` bone's and the
/// model box's the anchor falls back to. `kDrwBoneCrown` is the bone **after** `Head` in the
/// figure's own skeleton (0x008B6930); a height share of the box (0 of 400 sampled `.bor`s name a
/// `Crown` bone) puts `crown` at `fallback`, which the probe tells apart from a resolved bone.
#[derive(Clone, Debug, PartialEq)]
pub struct TalkMarkPlacement {
    pub slot: u16,
    pub name: &'static str,
    /// The height the anchor puts the mark at: the crown bone's, else `fallback`, in units.
    pub crown: f32,
    /// The crown bone's own height (`None`: the skeleton has no bone after `Head`).
    pub bone: Option<f32>,
    /// The `Head` bone's height (`None`: the skeleton has no `Head`).
    pub head: Option<f32>,
    /// The height share the anchor falls back to: the model's own box, in units.
    pub fallback: f32,
}
static LAST_TALK_MARKS: std::sync::Mutex<Vec<TalkMarkPlacement>> =
    std::sync::Mutex::new(Vec::new());

/// The last frame's world-light halo billboards, added as screen values (liannonfx-r69, the
/// probe's `render.effects.world_halos`; RENDER-02-18). 0 when no world light is in view.
static LAST_WORLD_HALOS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The last falling building's `Destroy` distance from its anchor cell's centre, in hundredths of
/// a unit (liannonfx-r69, the probe's `render.effects.fall_smoke_offset`; DESTRUCT-01 12): the
/// smoke stands at the body's box centre. 0 before any fall.
static LAST_FALL_SMOKE_OFFSET: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// The clock the last effect frame was evaluated at, in sim ticks (`f64` bits; portalfx20, the
/// probe's `render.effects.clock`): the sim tick plus the frame's fraction outside a cloak freeze.
/// A clock that lags the sim tick draws every record the sim stamped since as "not begun yet".
static LAST_FX_CLOCK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The objects of the last effect frame that put anything in the world (a draw or a light).
static LAST_FX_DRAWING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Where the last frame's drawing instances put their draws, relative to their own anchor (the
/// placement's position): per effect object, the summed offset of each instance's draw centroid
/// from its anchor, the summed length of that offset and the instance count (portalfx20, the
/// probe's `render.effects.places`). An effect evaluated before its begin drops its transform
/// tracks (`sf_render::effects::eval`: a track applies from parameter 0) and stands untransformed
/// on its anchor - the dislocated gate leaf, the torch flame on the torch's foot.
type PlaceRow = ([f32; 3], f32, usize);
static LAST_FX_PLACES: std::sync::Mutex<BTreeMap<usize, PlaceRow>> =
    std::sync::Mutex::new(BTreeMap::new());

/// The placement of the last frame's effects by saved name: the mean draw offset from the anchor
/// (`dx`, `dy`, `dz`, world units, z up), its mean length (`d`) and the instance count (`n`),
/// rounded to hundredths. Objects without a saved name are left out.
pub fn places_json() -> serde_json::Value {
    arm_fx_probe();
    let places = LAST_FX_PLACES.lock().map(|p| p.clone()).unwrap_or_default();
    let names = FX_SAVED_NAMES.lock().map(|n| n.clone()).unwrap_or_default();
    let mut by_name: BTreeMap<String, PlaceRow> = BTreeMap::new();
    for (object, (sum, len, n)) in places {
        let Some(name) = names.get(&object) else {
            continue;
        };
        let row = by_name.entry(name.clone()).or_insert(([0.0; 3], 0.0, 0));
        for (a, b) in row.0.iter_mut().zip(sum) {
            *a += b;
        }
        row.1 += len;
        row.2 += n;
    }
    let round = |v: f32| (f64::from(v) * 100.0).round() / 100.0;
    let mut out = serde_json::Map::new();
    for (name, (sum, len, n)) in by_name {
        let k = n.max(1) as f32;
        out.insert(
            name,
            serde_json::json!({
                "dx": round(sum[0] / k),
                "dy": round(sum[1] / k),
                "dz": round(sum[2] / k),
                "d": round(len / k),
                "n": n,
            }),
        );
    }
    serde_json::Value::Object(out)
}

/// What every drawing instance of the last frame is, where: `name@x,y` (the saved name, else
/// `#object`, at its anchor's cell), plus the record's `kGdEffect` kind and line when it has one
/// (portalfx20, the probe's `render.effects.identity`). Sorted, so two frames of the same map state
/// compare equal whatever order the instances were built in.
/// One identity row: the effect object, its anchor cell, the record's kind and line, and whether
/// it is anchored on a figure.
type IdentityRow = (usize, [i32; 2], u16, u16, bool);
static LAST_FX_IDENTITY: std::sync::Mutex<Vec<IdentityRow>> = std::sync::Mutex::new(Vec::new());

/// See [`LAST_FX_IDENTITY`]; `world_only` leaves out the instances anchored on a figure (a figure
/// is drawn only while the player sees it, which a map being left - its avatar gone - does not).
pub fn identity_json(world_only: bool) -> serde_json::Value {
    arm_fx_probe();
    let rows = LAST_FX_IDENTITY
        .lock()
        .map(|r| r.clone())
        .unwrap_or_default();
    let names = FX_SAVED_NAMES.lock().map(|n| n.clone()).unwrap_or_default();
    let mut out: Vec<String> = rows
        .into_iter()
        .filter(|row| !(world_only && row.4))
        .map(|(object, cell, kind, line, _)| {
            let name = names
                .get(&object)
                .cloned()
                .unwrap_or_else(|| format!("#{object}"));
            if kind == 0 {
                format!("{name}@{},{}", cell[0], cell[1])
            } else {
                format!("{name}@{},{} k{kind}/{line}", cell[0], cell[1])
            }
        })
        .collect();
    out.sort();
    serde_json::json!(out)
}

/// The centroid of what one instance put into the world (its draws, else its lights).
fn emitted_centroid(out: &Emitted<'_>) -> Option<[f32; 3]> {
    use sf_render::effects::eval::Draw;
    let mut sum = [0.0_f32; 3];
    let mut n = 0usize;
    for d in &out.draws {
        let p = match d {
            Draw::Billboard { centre, .. } => *centre,
            Draw::Mesh { frame, .. } | Draw::Decal { frame, .. } => frame.pos,
        };
        for (s, v) in sum.iter_mut().zip(p) {
            *s += v;
        }
        n += 1;
    }
    if n == 0 {
        for l in &out.lights {
            for (s, v) in sum.iter_mut().zip(l.pos) {
                *s += v;
            }
            n += 1;
        }
    }
    (n > 0).then(|| sum.map(|s| s / n as f32))
}

/// See [`LAST_FX_CLOCK`].
pub fn last_frame_clock() -> f64 {
    f64::from_bits(LAST_FX_CLOCK.load(std::sync::atomic::Ordering::Relaxed))
}

/// See [`LAST_FX_DRAWING`].
pub fn last_frame_drawing() -> usize {
    LAST_FX_DRAWING.load(std::sync::atomic::Ordering::Relaxed)
}

/// See [`LAST_FALL_SMOKE_OFFSET`], in units.
pub fn last_fall_smoke_offset() -> f32 {
    LAST_FALL_SMOKE_OFFSET.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.0
}

/// See [`LAST_WORLD_HALOS`].
pub fn last_frame_world_halos() -> usize {
    LAST_WORLD_HALOS.load(std::sync::atomic::Ordering::Relaxed)
}

/// See [`LAST_TOWER_SHOT_LIFT`].
pub fn last_frame_tower_shot_lift() -> f32 {
    arm_fx_probe();
    LAST_TOWER_SHOT_LIFT.lock().map(|l| *l).unwrap_or(0.0)
}

/// See [`LAST_ORB_LIFT`].
pub fn last_frame_orb_lift() -> f32 {
    arm_fx_probe();
    LAST_ORB_LIFT.lock().map(|l| *l).unwrap_or(0.0)
}

/// See [`LAST_TALK_MARKS`], in slot order.
pub fn last_frame_talk_marks() -> Vec<TalkMarkPlacement> {
    arm_fx_probe();
    LAST_TALK_MARKS
        .lock()
        .map(|m| m.clone())
        .unwrap_or_default()
}

/// The saved names of the effects the last frame drew, sorted, each once (an unnamed object -
/// a registry-only one - is left out).
pub fn last_frame_effect_names() -> Vec<String> {
    arm_fx_probe();
    let objects = LAST_FX_OBJECTS
        .lock()
        .map(|o| o.clone())
        .unwrap_or_default();
    let Ok(names) = FX_SAVED_NAMES.lock() else {
        return Vec::new();
    };
    let mut out: Vec<String> = objects
        .iter()
        .filter_map(|o| names.get(o).cloned())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The `kGdEffect*` types the last frame's sim records drew, sorted, each once (the probe's
/// `render.effects.kinds`; a register row without a saved name shows up here and not in
/// [`last_frame_effect_names`]).
pub fn last_frame_effect_kinds() -> Vec<u16> {
    arm_fx_probe();
    let mut out = LAST_FX_KINDS.lock().map(|k| k.clone()).unwrap_or_default();
    out.sort_unstable();
    out.dedup();
    out
}

/// The building sub-object effects the last frame drew (the probe's `render.effects.subparts`,
/// RENDER-01-47), in cell and effect order.
pub fn last_frame_subparts() -> Vec<SubpartPlacement> {
    arm_fx_probe();
    LAST_FX_SUBPARTS
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default()
}

/// The last effect frame's lights (see [`LAST_FX_LIGHTS`]).
pub fn last_frame_lights() -> Vec<LightRow> {
    arm_fx_probe();
    LAST_FX_LIGHTS.lock().map(|l| l.clone()).unwrap_or_default()
}

/// The last frame's loot shimmers (see [`LootAnchor`]): the probe's `render.effects.loot`.
pub fn last_frame_loot() -> Vec<LootAnchor> {
    arm_fx_probe();
    LAST_FX_LOOT.lock().map(|l| l.clone()).unwrap_or_default()
}

/// `(count, shortest reach, longest reach, brightest colour channel)` of the last effect frame's
/// lights (the probe's `render.effects.light_summary`; zeros when there is none).
pub fn last_frame_light_summary() -> (usize, f32, f32, f32) {
    let lights = last_frame_lights();
    if lights.is_empty() {
        return (0, 0.0, 0.0, 0.0);
    }
    let min = lights.iter().map(|l| l.1).fold(f32::INFINITY, f32::min);
    let max = lights.iter().map(|l| l.1).fold(0.0, f32::max);
    let bright = lights
        .iter()
        .flat_map(|l| [l.2[0], l.2[1], l.2[2]])
        .fold(0.0, f32::max);
    (lights.len(), min, max, bright)
}

/// [`last_frame_light_summary`] as the probe's JSON object.
pub fn light_summary_json() -> serde_json::Value {
    let (count, min_range, max_range, max_channel) = last_frame_light_summary();
    serde_json::json!({
        "count": count,
        "min_range": min_range,
        "max_range": max_range,
        "max_channel": max_channel,
        "max_draws": last_frame_lights().iter().map(|l| l.3).max().unwrap_or(0),
    })
}

/// The floor ring a figure of the last effect frame draws (`Aura2`/`Aura2Titan`,
/// EFFECT-02-14): the test-effect row it came from (2013 the hero's, 2017 the avatar's, 2016
/// the titans') and the scale the data draws it at (the evaluated ring's axis: 0.45 for
/// `Aura2`, 0.9 for `Aura2Titan`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AuraFx {
    pub row: u32,
    pub scale: f32,
}

/// A figure the last effect frame faded or gave effects of its own (the probe's
/// `render.effects.figures` and `figure.N.fade`/`.fx`): the alpha its own effects take (the
/// product of the `TargetColor` tints that played on it, the value its node fades by), how many
/// attached, worn and talk-mark instances it carried, how many of those put something in the
/// world after the fade took them (EFFECT-02-14), and the floor ring it draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FigureFx {
    pub slot: u16,
    pub alpha: f32,
    pub own: u32,
    pub drawn: u32,
    pub aura: Option<AuraFx>,
}

/// See [`FigureFx`].
static LAST_FX_FIGURES: std::sync::Mutex<Vec<FigureFx>> = std::sync::Mutex::new(Vec::new());

/// See [`LAST_FX_FIGURES`]: the fade and own effects of one figure in the last effect frame,
/// `None` when that frame neither faded it nor drew an effect of its own on it.
pub fn figure_fx(slot: u16) -> Option<FigureFx> {
    arm_fx_probe();
    LAST_FX_FIGURES
        .lock()
        .ok()?
        .iter()
        .find(|f| f.slot == slot)
        .copied()
}

/// The last effect frame's faded figures and their own effects, by slot (the probe's
/// `render.effects.figures`).
pub fn figures_json() -> serde_json::Value {
    arm_fx_probe();
    let rows = LAST_FX_FIGURES
        .lock()
        .map(|r| r.clone())
        .unwrap_or_default();
    let round = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
    serde_json::json!(rows
        .into_iter()
        .map(|f| serde_json::json!({
            "slot": f.slot,
            "alpha": round(f.alpha),
            "own": f.own,
            "drawn": f.drawn,
            "aura": f.aura.map(|a| serde_json::json!({
                "row": a.row,
                "scale": round(a.scale),
            })),
        }))
        .collect::<Vec<_>>())
}

/// The scale the figure's floor ring is drawn at: the x axis of the ring's frame (the movie's
/// `Scale{min}` over the `fadein` mesh, 0.45 for `Aura2` and 0.9 for `Aura2Titan`); `None` when
/// the instance drew nothing (a faded-out figure).
fn ring_scale(out: &Emitted<'_>) -> Option<f32> {
    use sf_render::effects::eval::Draw;
    out.draws.iter().find_map(|draw| match draw {
        Draw::Mesh { frame, .. } | Draw::Decal { frame, .. } => Some(frame.axis_length(0)),
        Draw::Billboard { .. } => None,
    })
}

/// `(instances, draw runs, vertices)` of the last effect frame (the probe's `render.effects`).
pub fn last_frame_counts() -> (usize, usize, usize) {
    (
        LAST_FX_INSTANCES.load(std::sync::atomic::Ordering::Relaxed),
        LAST_FX_RUNS.load(std::sync::atomic::Ordering::Relaxed),
        LAST_FX_VERTICES.load(std::sync::atomic::Ordering::Relaxed),
    )
}
/// How close the avatar is to an NPC for its dialog/merchant mark to show, in steps (draft: the
/// scripts set no distance; the same "near enough to talk" order of magnitude as a dialog's
/// walk-up, about a screen's height).
const TALK_MARK_RANGE: u16 = 26;

/// Whether an effect record at `cell` draws through the fog: a script's `SetEffect` on a map
/// object or a position is a world effect record (0x007579A0, 0x006DDB80), and the scene's draw
/// list and the sun's shadow map take a record only on a cell lit from `0x40` up, unlike the map
/// object it stands on (0x00891E10, 0x0088AFC0; RENDER-01-79). `None` shows everything.
fn record_shows(fog_level: Option<&dyn Fn(Cell) -> u8>, cell: Cell) -> bool {
    fog_level.is_none_or(|level| level(cell) >= sf_game::fog::LIGHT_SHOWS_UNITS)
}

/// The map objects that carry an effect of their own, by the object's first mesh.
fn object_effects(art: &Art, lib: &EffectLibrary, doc: &sf_map::MapDocument) -> Vec<ObjectEffect> {
    let shapes = sf_render::objects::ObjectLibrary::load(art);
    // A first mesh may carry several effects (the SpawnObject's `GroundWave` and `Lightning`),
    // so every matching row draws.
    let find = |kind: u16| -> Vec<(usize, [f32; 3])> {
        let Some(mesh) = shapes.object(kind).and_then(|o| o.meshes.first()) else {
            return Vec::new();
        };
        OBJECT_EFFECTS
            .iter()
            .filter(|(m, _, _)| m == mesh)
            .filter_map(|(_, name, offset)| Some((lib.named(name)?, *offset)))
            .collect()
    };
    let mut out = Vec::new();
    for o in &doc.views.world_objects {
        for (object, offset) in find(o.object_type) {
            out.push(ObjectEffect {
                cell: Cell::new(o.id_low, o.id_high),
                angle: o.pos,
                object,
                offset,
                on_water: false,
                deposit: false,
            });
        }
        // The deposits: the resource script registers an effect per kind range
        // (`object_resource_init.lua`'s `effectname=` - the fish that swim and jump at the
        // anchor, the Aria spring's fountain, the Lenya herb's glow; the ranges' rows are
        // `RESOURCE_LOOKS`). A range with no mesh (the fish, the Aria springs) never reached
        // the mesh table above, so its water stayed empty (r63 item 8). The anchor draws it;
        // a kind whose first mesh the table above already carries draws nothing extra here.
        let Some(look) = sf_render::objects::resource_look(o.object_type) else {
            continue;
        };
        let Some(name) = look.effect else {
            continue;
        };
        let carried = shapes
            .object(o.object_type)
            .and_then(|a| a.meshes.first())
            .is_some_and(|mesh| OBJECT_EFFECTS.iter().any(|(m, _, _)| m == mesh));
        if carried {
            continue;
        }
        if let Some(object) = lib.named(name) {
            out.push(ObjectEffect {
                cell: Cell::new(o.id_low, o.id_high),
                angle: o.pos,
                object,
                offset: [0.0; 3],
                on_water: FISH_KINDS.contains(&o.object_type),
                deposit: true,
            });
        }
    }
    // Chunk `0x23` portals are object `0x30A` (778, `worlditem_portal`) with the record's angle.
    for p in &doc.views.portals {
        for (object, offset) in find(sf_game::objects::PORTAL_OBJECT) {
            out.push(ObjectEffect {
                cell: Cell::new(p.cell.x(), p.cell.y()),
                angle: p.x,
                object,
                offset,
                on_water: false,
                deposit: false,
            });
        }
    }
    out
}

/// The instance keys of the figures' attached effects: `ATTACHMENT_KEY + slot *
/// ATTACHMENTS_PER_FIGURE + k`, the unit's own from 0 and the worn items' from half way.
const ATTACHMENT_KEY: u32 = 10_000_000;
const ATTACHMENTS_PER_FIGURE: usize = 16;

fn attachment_key(slot: u16, k: usize) -> u32 {
    let k = u32::try_from(k.min(ATTACHMENTS_PER_FIGURE - 1)).unwrap_or(0);
    ATTACHMENT_KEY + u32::from(slot) * ATTACHMENTS_PER_FIGURE as u32 + k
}

/// The instance key of a building's sub-object effect: stable for the placement (particles
/// keep their own shapes across frames) and different per kind, cell and effect, so two
/// fountains' crystals do not stir their fog alike (`key`'s low 16 bits seed the random
/// picks, EFFECT-01-05).
fn building_sub_key(kind: u8, cell: Cell, k: usize) -> u32 {
    BUILDING_SUB_KEY
        + u32::from(kind) * 0x4000
        + (u32::from(cell.x) * 0x100 + u32::from(cell.y)) * 2
        + u32::try_from(k).unwrap_or(0)
}

/// The test-registry effects the figure draw (0x008AAF50) plays on every figure of a unit
/// whatever it does, beyond the script's attachment map (`TEST_EFFECT` numbers of
/// `object_effect_register.lua` 523-539, compared against the figure's unit at 0x008AB8B5..):
/// the orc titan (0x417) burns with `Titan` (2004), the unholy energy (0x580) crackles with
/// `Blitzwesen` (2015), the fire angel (0x6E6) carries `Wing` (2018).
const UNIT_EFFECTS: [(u16, u32); 3] = [(0x417, 2004), (0x580, 2015), (0x6E6, 2018)];

/// The forest spirit's wisp (0x008AB984..0x008AB9B7): a figure with flag 0x0800_0000 carries
/// `Wisp` (2011), the units 0x4D7, 0x4D8 and 0x59B `WispGreen` (2014).
const WISP: u32 = 2011;
const WISP_GREEN: u32 = 2014;

/// The colour a `kDrwDimPlayer` track takes on a figure of `owner` (0x008AD8B0, UI-01-300,
/// UI-01-310): the engine tints from the script's table (`DrwSetPlayerColor`) by the
/// player record's class word +0x185. Only 1, 2 and 5 read the twelve-entry list; every writer
/// we have read gives another value (a load 3, a local description 0), so every owner takes
/// entry 0. The one other writer is the network join's copy of the peer's word, and our session
/// has no such word. Our own palette stands in only where the script's table is missing.
fn player_colour(lib: &EffectLibrary, owner: u16) -> [f32; 3] {
    lib.player_colour(0).unwrap_or_else(|| {
        let [r, g, b, _] = sf_render::live::owner_colour(owner);
        [r, g, b]
    })
}

/// The `Aura2` floor ring a figure takes: vt14's tail (0x008AAF50, EFFECT-02-14) pushes one
/// test effect by the figure's job task byte, read at 0x006C4DD0, in this order:
///
/// * task 9, a hero (0x008ABA56): 2013 `Aura2`;
/// * task 10, the avatar (0x008ABAC0): 2017, which `object_effect_register.lua` 536 registers
///   with that same `Aura2` object, so the avatar's ring is the hero's;
/// * else a unit id of the titan family (0x008ABAF2 through 0x006B3590): 2016 `Aura2Titan`.
///
/// The task wins over the unit: a titan whose task is 10 takes the avatar's row, as the engine's
/// branch order does. The three rows are one `fadein` ring on the ground in the owner's colour
/// (`Color{dim=kDrwDimPlayer}`) at their object's `Scale{min}`: 0.45 for `Aura2`, 0.9 for
/// `Aura2Titan` (`object_effect_tests.lua` 1683-1702). `LevelD` (2012) is the tail's other row
/// and stays out (EFFECT-02-13: its gate reads the effect test map's harness byte).
fn aura_row(figure: &sf_game::Figure) -> Option<u32> {
    match figure.job.task {
        sf_game::heroes::KIND_HERO => Some(2013),
        sf_game::figure::KIND_AVATAR => Some(2017),
        // `0x006B3590`, the unit set the kill rule reads as `race::kills::kill_level_excluded`:
        // 0x417, 0x437, 0x44A..=0x44D and 0x8E9..=0x8EE.
        _ if sf_game::race::kills::kill_level_excluded(figure.unit_id) => Some(2016),
        _ => None,
    }
}

/// The effects a figure carries on itself every frame (0x008AAF50, lights21): its unit type's
/// `DrwUnitAttachmentsAdd` list (0x008AC060's map, read at 0x008AB811), the engine's fixed unit
/// effects ([`UNIT_EFFECTS`]), its floor ring ([`aura_row`]) and the forest spirit's wisp. The
/// `LevelD` mark (2012) is drawn by the same pass but is no light source; its gate stays unread
/// (EFFECT-02-13) and it stays out.
fn figure_attachments(lib: &EffectLibrary, figure: &sf_game::Figure) -> Vec<usize> {
    let mut out: Vec<usize> = lib.unit_attachments(figure.unit_id).to_vec();
    out.extend(
        UNIT_EFFECTS
            .iter()
            .filter(|(unit, _)| *unit == figure.unit_id)
            .filter_map(|(_, number)| lib.script_effect(*number)),
    );
    out.extend(aura_row(figure).and_then(|row| lib.script_effect(row)));
    if figure.has_flag(figure_flags::FOREST_SPIRIT) {
        let green = matches!(figure.unit_id, 0x4D7 | 0x4D8 | 0x59B);
        out.extend(lib.script_effect(if green { WISP_GREEN } else { WISP }));
    }
    out
}

/// The specials' kinds (`0x301` the bindstone, `0x303..=0x309` the monuments, CAMPAIGN-01) whose
/// first mesh `object/object_nature_init.lua` registers an effect for. The script hangs the
/// effect on the object itself (`object:ElementSubObject`), so it draws with the special whatever
/// its state.
fn special_effects(art: &Art, lib: &EffectLibrary) -> BTreeMap<u16, (usize, [f32; 3])> {
    let shapes = sf_render::objects::ObjectLibrary::load(art);
    let mut out = BTreeMap::new();
    for kind in std::iter::once(0x301u16).chain(0x303..=0x309) {
        let Some(mesh) = shapes.object(kind).and_then(|o| o.meshes.first().cloned()) else {
            continue;
        };
        let Some((_, name, offset)) = OBJECT_EFFECTS.iter().find(|(m, _, _)| *m == mesh) else {
            continue;
        };
        if let Some(object) = lib.named(name) {
            out.insert(kind, (object, *offset));
        }
    }
    out
}

/// A figure as it is drawn this frame.
pub struct FigureView<'a> {
    pub slot: u16,
    /// The scene node that draws it.
    pub node: usize,
    /// Its feet, game space.
    pub at: [f32; 3],
    /// The turn of its mesh about the vertical (radians).
    pub turn: f32,
    pub model: Option<&'a FigureModel>,
    /// The clip and time it is posed in.
    pub clip: Option<(ClipKind, f32)>,
    /// Which variant of that clip.
    pub variant: u8,
    /// What is laid on the drawn clip (a corpse's rest, a figure's own size): the effect anchors
    /// apply it so a bone sits on the body as drawn (FIG-JOB-14).
    pub rest: sf_render::RestPose,
}

/// What a frame's effects need from the game.
pub struct FrameInput<'a> {
    pub world: &'a World,
    /// The avatar: the dialog and merchant marks show only near it.
    pub hero: u16,
    pub cutscene: Option<&'a Cutscene>,
    /// The sim tick plus the frame's fraction.
    pub clock: f64,
    pub figures: Vec<FigureView<'a>>,
    /// The cells of the chests that still hold something.
    pub chests: Vec<Cell>,
    pub heights: &'a HeightGrid,
    pub camera: &'a Camera,
    /// The viewport's width / height: the light pass's view test culls by the camera's frustum,
    /// whose horizontal reach is the vertical one times this.
    pub aspect: f32,
    /// The day as a fraction (`0..1` from midnight). Read by nothing since render-r64 took the
    /// standing flames' night pool out; the caller (`play/figures.rs`, another lane's file) still
    /// sets it.
    #[allow(dead_code)]
    pub day: f32,
    /// The fog's lit level of a cell while the fog cloaks (FOG-01): an effect at a cell shows
    /// from `0x40` up (`0x007A7020`), a map object's own effect wherever the cell is explored.
    /// `None` shows everything (no fog, or a camera that does not draw it).
    pub fog_level: Option<&'a dyn Fn(Cell) -> u8>,
    /// Whether the loot shimmer draws at all: the `Graphic.ShowLoot` option (`+0x375` of the
    /// settings object `0x007B1770` builds, default 1). Both the figure draw `0x008AAF50` and
    /// the object draw `0x008B7A80` test it before adding their loot effect (LOOT-01-10).
    pub show_loot: bool,
    /// The bindstone binds still playing their burst: the monument's object id and the age of
    /// the bind in seconds (the sim ticks since it, / 10). The engine plays
    /// `kGdEffectPlayerBind` on the stone (`object_effect_register.lua` 131: the
    /// `MonumentBind` effect, object id 0); the burst runs from `now - age` so a pinned
    /// capture clock still lands inside the window.
    pub binds: &'a [(u16, f32)],
    /// The scene's own effects (`sf_render::live::SceneEffect`): the buildings' effect slots
    /// (RENDER-01-38) and the rally click's `RallyFade` (RTS-01-43).
    pub scene_effects: &'a [sf_render::live::SceneEffect],
    /// The building kinds' effect bones (`sf_render::live::LiveScene::building_bones`): a
    /// tower's `Shoot` bone, where its shooter's shots leave from (RENDER-02-17).
    pub building_bones: Option<&'a BTreeMap<u8, sf_render::building_effects::Bones>>,
    /// The leaf effect each gate object kind draws (ScriptApi::gate_leaf_names).
    pub gate_leaf_names: &'a BTreeMap<u16, String>,
    /// The blows that hurt a figure this second (EFFECT-02-09): each victim's slot and the sim tick
    /// the blow landed at. The engine's figure-event gate 0x007A7020 sprays the victim's race
    /// blood for a blow (events 5/0x19/0x1F, the sim's `FigureHurt` from 0x006F4A57); this is
    /// client-side, so none of it enters the sim or its hash.
    pub hits: &'a [(u16, u64)],
    /// What the game's `ShowBlood` setting allows of it (EFFECT-02-09).
    pub blood: crate::play::Blood,
}

/// What a frame's effects draw.
#[derive(Default)]
pub struct FrameEffects {
    pub batch: EffectBatch,
    /// `(scene node, fade)` of the figures an effect fades.
    pub fades: Vec<(usize, f32)>,
    /// Figures an effect makes fully transparent (not drawn).
    pub hidden: Vec<u16>,
    /// The sound cues of the frame's effects, for the sound pass (read-only facts).
    pub sounds: Vec<FrameSound>,
}

/// The alpha under which a figure the fade has hidden is not drawn at all (the threshold the
/// node's own hiding uses).
const HIDDEN_ALPHA: f32 = 0.001;

/// The alpha a figure's own effects take from its tint, the same value its node fades by: the
/// product of every `TargetColor` that played on it (`0..=1`), `0` once that product hides it,
/// and `1` for a figure no tint reached (EFFECT-02-14: vt7 0x008AC1A0 routes a figure whose
/// alpha is not exactly 1 into the transparent pass, and vt14 0x008AAF50 draws its attachments
/// with the state's alpha).
fn figure_alpha(tint: Option<[f32; 4]>) -> f32 {
    match tint {
        Some(t) if t[3] <= HIDDEN_ALPHA => 0.0,
        Some(t) => t[3].clamp(0.0, 1.0),
        None => 1.0,
    }
}

/// A figure's own effect follows its figure (EFFECT-02-14, vt14 0x008AAF50): what the instance
/// draws takes the figure's alpha, and a figure the fade hides keeps none of it. A light's colour
/// alpha is its ground-stamp band, not a fade, so its rgb carries the alpha instead.
fn follow_figure(out: &mut Emitted<'_>, alpha: f32) {
    if alpha >= 0.999 {
        return;
    }
    if alpha <= 0.0 {
        out.draws.clear();
        out.lights.clear();
        out.world_halos.clear();
        return;
    }
    use sf_render::effects::eval::Draw;
    for draw in &mut out.draws {
        match draw {
            Draw::Billboard { colour, .. }
            | Draw::Mesh { colour, .. }
            | Draw::Decal { colour, .. } => colour[3] *= alpha,
        }
    }
    for light in &mut out.lights {
        for channel in &mut light.colour[..3] {
            *channel *= alpha;
        }
    }
}

/// One sound an effect of this frame plays: its instance key (stable while the effect lives),
/// the `DrwSound.lua` cue, whether it loops, and the place it sounds at (game space, z up).
#[derive(Clone, Debug, PartialEq)]
pub struct FrameSound {
    pub key: u32,
    pub cue: String,
    pub looped: bool,
    pub at: [f32; 3],
}

/// The effect library and its art.
pub struct EffectsView {
    lib: EffectLibrary,
    /// Each flame effect's height ([`FLAME_EFFECTS`]), measured once ([`sf_render::effects::flame_top`]).
    flame_tops: std::collections::BTreeMap<sf_render::effects::ObjectId, f32>,
    /// Each effect object's glow and flame profile at Lighting Extreme, measured on first use
    /// ([`sf_render::effects::glow::profile`]).
    glow_profiles: std::cell::RefCell<
        std::collections::BTreeMap<
            sf_render::effects::ObjectId,
            std::sync::Arc<sf_render::effects::glow::Profile>,
        >,
    >,
    art: Arc<EffectArt>,
    /// Map objects by script id: cell and angle (degrees).
    objects: BTreeMap<u32, (Cell, u16)>,
    /// The effects the map's own objects carry (`RegisterObjectEffect` in
    /// `object/object_nature_init.lua`): portals, torches, campfires, the obelisk, the shrine.
    object_effects: Vec<ObjectEffect>,
    /// The effect a special's kind carries by its first mesh (H5): the bindstone `0x301` draws
    /// `worlditem_player_monument_main`, which `RegisterObjectEffect` gives the `Bindstone`
    /// light. Specials are chunk `0x1E` records, not world objects, so they are looked up by kind.
    special_effects: BTreeMap<u16, (usize, [f32; 3])>,
    /// The buildings' own sub-object effects (`object_building_init.lua`'s `AttachEffect` rows,
    /// RENDER-01-40): the temple of light's turning crystal, the Soulforger's crystals, the
    /// undead spawns' fog, by building kind.
    building_effects: BTreeMap<u8, Vec<sf_render::building_effects::SubObjectEffect>>,
    /// The map's water sources (chunk `0x28`), for the lakes' levels.
    water_sources: Vec<sf_map::RegionSeed>,
    /// The water level (world units) under each lake cell, built from the world on the first
    /// frame (the fish deposits' anchor, [`fish_anchor_height`]).
    water_levels: std::sync::OnceLock<BTreeMap<Cell, f32>>,
    /// The lakes' vertex records of `LakeWave` and its kin (RENDER-01-67), seeded on first use.
    lake_waves: std::cell::RefCell<Option<sf_render::lake_wave::LakeWaves>>,
    /// The position histories of the movies' global trails (EFFECT-01-14): the objects whose
    /// particles trail behind a blade or a figure. They outlive a frame, so the weapon effects'
    /// particles see where the blade *was*.
    trails: std::cell::RefCell<sf_render::effects::Trails>,
    /// The shock-wave records a blast was already fired for (RENDER-04 §4): `(start tick, spell,
    /// cell x, cell y)`. The record lives 25 ticks, the blast fires once.
    gusted: std::cell::RefCell<std::collections::BTreeSet<(u64, u16, u16, u16)>>,
}

/// One map object that carries an effect: where it stands, the effect's object and the offset the
/// script puts it at (in the object's own frame, game axes).
struct ObjectEffect {
    cell: Cell,
    angle: u16,
    object: usize,
    offset: [f32; 3],
    /// A fish deposit (`0x700..0x77F`): anchored at the water's surface, not the ground.
    on_water: bool,
    /// A resource deposit's effect (the Aria fountain, the fish, the Lenya glow): its power is the
    /// deposit's amount fraction (`GetPower`, 0x007D1C60), read from the world every frame.
    deposit: bool,
}

/// Whether the placed object a `RegisterObjectEffect` effect hangs on still stands on `cell`
/// (render158, 0x00870440: the effect is a sub-object element of the object's drawable). A world
/// without its object table (a bare view) keeps the map's list.
fn carrier_stands(world: &World, cell: Cell) -> bool {
    world.map_objects.is_empty() || world.map_objects.at(cell).is_some()
}

/// The power of the effect a deposit on `cell` carries (`GetPower` 0x007D1C60: its amount
/// fraction, 0x007E1020), `None` when the world holds no deposit there.
fn deposit_effect_power(world: &World, cell: Cell) -> Option<f32> {
    let (_, o) = world.rts.objects.deposit_at(cell)?;
    Some(sf_render::objects::resource_power(o.kind, o.amount, o.size))
}

/// A scripted gate's door leaf as the scene draws it (O2-11).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GateLeaf {
    pub script: u32,
    pub cell: Cell,
    pub angle: u16,
    /// The leaf effect of the gate's present type: CloseFx for the closed kind, OpenFx for the open.
    pub name: String,
    /// The tick the leaf's movie began when a live script effect of that name started it (the open
    /// or close swing plays from there); None = settled long ago (the clamped end pose).
    pub since: Option<u64>,
}

/// A begin time far enough back that a leaf's clamped movie stands at its end pose.
const GATE_LEAF_SETTLED: f32 = -1000.0;

/// The door leaf of every scripted gate object of the world, derived from the object's own kind
/// (O2-11, the recurring gate drawn open but still locked): the leaf is the gate's whole picture
/// (its mesh is the pylons only, SCRIPT-02-12), so it is a function of the object's state and is
/// re-established whenever it is missing - after a load, a travel, a long session, whatever dropped
/// the effect a script started once. A live script effect of the right name keeps its start (the
/// swing is played once); one of another name (a closed leaf left over an opened gate) is not
/// drawn.
pub(crate) fn gate_leaf_plan(
    world: &World,
    cutscene: Option<&Cutscene>,
    names: &BTreeMap<u16, String>,
) -> Vec<GateLeaf> {
    let mut out = Vec::new();
    for o in world.map_objects.iter() {
        if o.script_id == 0 {
            continue;
        }
        let Some(name) = names.get(&o.kind) else {
            continue;
        };
        let since = cutscene
            .and_then(|c| c.object_effects.get(&o.script_id))
            .and_then(|list| {
                list.iter()
                    .find(|e| e.stopped.is_none() && &e.name == name)
                    .map(|e| e.since)
            });
        out.push(GateLeaf {
            script: o.script_id,
            cell: o.cell,
            angle: o.angle,
            name: name.clone(),
            since,
        });
    }
    out
}

/// The fish deposits' kind range (`0x700..0x77F`, the thing draw's fish branch).
const FISH_KINDS: std::ops::Range<u16> = 0x700..0x780;

/// The height a fish deposit's draw stands at (RENDER-01, render-r66): the thing draw's fish
/// branch (0x008B7A80) replaces the node's z with the value the water's cell map holds for the
/// deposit's cell - the lake's own level, which the lake-vertex builder (0x0088DE60) stores
/// there for every cell it builds a surface vertex on. A cell no lake built keeps the map's
/// default, 0. So the `Fish` effect swims under and jumps out of the surface it was made for.
fn fish_anchor_height(levels: &BTreeMap<Cell, f32>, cell: Cell) -> f32 {
    levels.get(&cell).copied().unwrap_or(0.0)
}

/// Every lake cell's water level in world units (the lake's raw level x the height unit).
fn water_levels(world: &World, sources: &[sf_map::RegionSeed]) -> BTreeMap<Cell, f32> {
    let mut out = BTreeMap::new();
    for lake in sf_render::water::lakes(world, sources) {
        let level = lake.level as f32 * HEIGHT_UNIT;
        for cell in lake.cells {
            out.entry(cell).or_insert(level);
        }
    }
    out
}

/// The meshes `object/object_nature_init.lua` hangs an effect on, with its offset (the script's
/// `RegisterObjectEffect` lines in order; the first mesh of a `sql_object` row is the key). Only
/// the script's own rows: round 43 dropped the hero monument's `Bindstone` row (round 33's, ours;
/// the script registers the effect for `worlditem_player_monument_main` alone).
pub const OBJECT_EFFECTS: [(&str, &str, [f32; 3]); 22] = [
    (
        "building_human_wall_towngate_open",
        "GateTorch",
        [-5.6, 4.2, 0.0],
    ),
    (
        "building_human_wall_towngate_closed",
        "GateTorch",
        [-5.6, 4.2, 0.0],
    ),
    (
        "building_human_wall_towngate_portalkeep_closed",
        "SmallGateTorch",
        [-2.8, 2.8, 0.0],
    ),
    (
        "building_human_wall_towngate_portalkeep_open",
        "SmallGateTorch",
        [-2.8, 2.8, 0.0],
    ),
    ("nature_prop_torch1_lit", "Torch", [0.0; 3]),
    ("nature_prop_torch2_lit", "Torch", [0.0; 3]),
    ("nature_prop_torch3_lit", "Torch", [0.0; 3]),
    ("nature_prop_torch4_lit", "Torch", [0.0; 3]),
    ("nature_prop_fireplace_lit", "Campfire", [0.0; 3]),
    ("worlditem_forest_shrine", "MiniFog", [0.0; 3]),
    ("worlditem_portal", "Portal", [0.0; 3]),
    ("worlditem_portal_time", "PortalTime", [0.0; 3]),
    (
        "worlditem_player_monument_main",
        "Bindstone",
        [0.5, 0.0, 0.0],
    ),
    // The SpawnObject (2541, `system_element_invis`), the coop maps' spawn points: the script
    // gives it two effects (`object_nature_init.lua` "fx auf coop spawnobject") — the white
    // smoke fountain (`SpawnPointActive` rides inside the composite `GroundWave`,
    // `object_effect_register.lua` 551) and the `Lightning` ring — the spawn point's pillar the
    // owner found missing (worldfx-r47).
    ("system_element_invis", "GroundWave", [0.0; 3]),
    ("system_element_invis", "Lightning", [0.0; 3]),
    ("worlditem_icemonolith_on", "DragonStone", [-0.4, 0.0, 0.0]),
    // The `RegisterObjectEffect(sql_objects, id, ...)` rows: the lava streams 831..834, the
    // obelisk 919 and the fire elemental's spawn 2882 (the script names ids, not meshes).
    ("worlditem_obelisk", "Obelisk", [0.0; 3]),
    (
        "nature_prop_lava_stream_01",
        "PlasmaSmoke",
        [0.0, 0.0, -0.3],
    ),
    (
        "nature_prop_lava_stream_02",
        "PlasmaSmoke",
        [0.0, 0.0, -0.3],
    ),
    (
        "nature_prop_lava_stream_03",
        "PlasmaSmoke",
        [0.0, 0.0, -0.3],
    ),
    (
        "nature_prop_lava_stream_04",
        "PlasmaSmoke",
        [0.0, 0.0, -0.3],
    ),
    ("worlditem_spawn_elemental_fire", "BuildingFire", [0.0; 3]),
];

/// The mark over a talkable figure's head, as the effect script names it: `DialogImportant` for
/// a main-quest NPC (HAS_DIALOG and IMPORTANT_DIALOG), `Dialog` for any other NPC with a dialog,
/// `Merchant` for a merchant. `None` when the figure is not talkable or the avatar is farther
/// than [`TALK_MARK_RANGE`] steps (DIALOG-01-07; object_effect_tests.lua's three effects).
/// Whether `rec` is a tower shooter's cast cue, which the engine never makes: the PreCast handler
/// (0x006EC750) adds the type-1 record only for a figure without flag 0x20000 (TOWER). The line
/// of the arrow tower has no cast row of its own, so the lookup would fall back to the default
/// cast, `Lightning` (r44 figanim, RENDER-06-F6).
pub fn is_tower_cast(world: &World, rec: &sf_game::effects::VisualEffect) -> bool {
    rec.kind == sf_game::effects::kind::SPELL_CAST
        && matches!(rec.source, EffectAt::Figure(s)
            if world.figure(s).is_some_and(|f| f.has_flag(figure_flags::TOWER)))
}

pub fn talk_mark_kind(world: &World, slot: u16, hero: u16) -> Option<&'static str> {
    let f = world.figure(slot)?;
    if f.is_free() || f.has_flag(figure_flags::DEAD) {
        return None;
    }
    let near = world.figure(hero).is_some_and(|h| {
        sf_game::handlers::chebyshev(h.cell, f.cell) <= u32::from(TALK_MARK_RANGE)
    });
    if !near {
        return None;
    }
    if f.has_flag(figure_flags::HAS_DIALOG) && f.npc_id != 0 {
        Some(if f.has_flag(figure_flags::IMPORTANT_DIALOG) {
            "DialogImportant"
        } else {
            "Dialog"
        })
    } else if world.merchant_of_figure(slot).is_some() {
        Some("Merchant")
    } else {
        None
    }
}

/// The heights a talk mark's anchor reads over the figure's feet (RENDER-02-17, the probe's
/// `render.effects.talk_mark`): the crown bone - the bone after `Head` (0x008B6930) - beside the
/// `Head` bone's own and the model box's height the anchor falls back to. Rounded to hundredths,
/// the numbers a scenario compares.
fn talk_mark_placement(slot: u16, name: &'static str, anchor: &Anchor) -> TalkMarkPlacement {
    let height = |bone: u8| {
        anchor
            .bones
            .get(usize::from(bone))
            .copied()
            .flatten()
            .map(|p| round_hundredths(p[2]))
    };
    TalkMarkPlacement {
        slot,
        name,
        crown: round_hundredths(anchor.bone_local(BONE_CROWN)[2]),
        bone: height(BONE_CROWN),
        head: height(BONE_HEAD),
        fallback: round_hundredths(anchor.height),
    }
}

/// A height rounded to hundredths (a probe reads numbers a scenario compares).
fn round_hundredths(v: f32) -> f32 {
    (f64::from(v) * 100.0).round() as f32 / 100.0
}

impl EffectsView {
    /// The blast of a shock wave (RENDER-04 §4): an `AreaStrike::Shock` hit (SPELL-01-09, the
    /// Shockwave line) pushes the plants and the rain outward around the caster, over the spell's
    /// own `Params[4]` cells - the radius the sim strikes within. Fired once per record, at the
    /// record's start tick; the gush lives [`sf_render::wind`]'s linger and fades.
    fn gust_shock_waves(&self, input: &FrameInput<'_>) {
        let world = input.world;
        let mut gusted = self.gusted.borrow_mut();
        if gusted.len() > 64 {
            gusted.clear();
        }
        for (_, rec) in world.visual_effects.iter() {
            if !matches!(
                rec.kind,
                sf_game::effects::kind::SPELL_HIT_TARGET | sf_game::effects::kind::SPELL_HIT_WORLD
            ) {
                continue;
            }
            let radius = match sf_game::spells::handler_kind(sf_game::spells::spell_job(rec.line)) {
                Some(sf_game::spells::Kind::AreaStrike(
                    sf_game::spells::kinds::AreaStrike::Shock,
                )) => world
                    .handlers
                    .spells
                    .row(rec.spell)
                    .map_or(0, |r| r.param16(4)),
                _ => continue,
            };
            if radius == 0 {
                continue;
            }
            let centre = match rec.source {
                EffectAt::Figure(slot) => world.figure(slot).map(|f| f.cell),
                _ => None,
            }
            .or(match rec.target {
                EffectAt::Cell(cell) => Some(cell),
                _ => None,
            });
            let Some(cell) = centre else {
                continue;
            };
            if !gusted.insert((rec.start, rec.spell, cell.x, cell.y)) {
                continue;
            }
            // The gush's strength: a full push at the strike (the shader caps it at 4).
            // No birth clock: the renderer stamps it at the first frame that reads the field
            // (wind::gushes_active), so the gush lives in the renderer's own clock - the
            // scenario's pinned one included - not in the sim's seconds.
            sf_render::wind::gush_cell(
                f32::from(cell.x),
                f32::from(cell.y),
                f32::from(radius),
                1.0,
                None,
            );
        }
    }

    /// The cell and angle a script effect on map object `npc` is drawn at.
    pub fn object_anchor(&self, npc: u32) -> Option<(Cell, u16)> {
        self.objects.get(&npc).copied()
    }

    /// Build the library from the install's effect scripts and load its meshes.
    pub fn load(art: &Art, doc: Option<&sf_map::MapDocument>) -> Result<EffectsView, String> {
        let began = std::time::Instant::now();
        let mut laps: Vec<(&str, f64)> = Vec::new();
        let lap = |name: &'static str, laps: &mut Vec<(&str, f64)>| {
            laps.push((name, began.elapsed().as_secs_f64() * 1000.0));
        };
        let lib = EffectLibrary::load(&|p: &str| art.read(p))?;
        lap("library", &mut laps);
        for note in lib
            .notes
            .iter()
            .filter(|n| n.starts_with("object_effect") || n.starts_with("script/"))
        {
            eprintln!("spellforce: effects: {note}");
        }
        eprintln!(
            "spellforce: effects: {} sound cues named by DrwSound.lua",
            lib.sound_ids().len()
        );
        let fx = EffectArt::load(art, &lib);
        lap("art", &mut laps);
        let objects = doc
            .map(|d| {
                d.views
                    .world_objects
                    .iter()
                    .filter_map(|o| {
                        let id = o.v17.filter(|v| *v != 0)?;
                        Some((id, (Cell::new(o.id_low, o.id_high), o.pos)))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let object_effects = doc.map_or_else(Vec::new, |d| object_effects(art, &lib, d));
        lap("object effects", &mut laps);
        let special_effects = special_effects(art, &lib);
        lap("special effects", &mut laps);
        let building_effects = sf_render::building_effects::sub_object_effects(&lib);
        lap("building effects", &mut laps);
        if crate::perf_probe::profiling() {
            eprintln!("profile: effects view load laps (ms since its start): {laps:?}");
        }
        if let Ok(mut names) = FX_SAVED_NAMES.lock() {
            *names = lib.saved_names();
        }
        Ok(EffectsView {
            glow_profiles: Default::default(),
            flame_tops: FLAME_EFFECTS
                .iter()
                .filter_map(|name| lib.named(name))
                .map(|object| (object, sf_render::effects::flame_top(&lib, object)))
                .collect(),
            lib,
            art: Arc::new(fx),
            objects,
            object_effects,
            special_effects,
            building_effects,
            water_sources: doc
                .map(|d| d.views.region_seeds.clone())
                .unwrap_or_default(),
            water_levels: std::sync::OnceLock::new(),
            lake_waves: std::cell::RefCell::new(None),
            trails: std::cell::RefCell::new(sf_render::effects::Trails::default()),
            gusted: std::cell::RefCell::new(std::collections::BTreeSet::new()),
        })
    }

    pub fn art(&self) -> Arc<EffectArt> {
        Arc::clone(&self.art)
    }

    /// The effects of one frame.
    pub fn frame(&self, input: &FrameInput<'_>) -> FrameEffects {
        let now = (input.clock / 10.0) as f32;
        let mut instances: Vec<(Option<u16>, EffectInstance)> = Vec::new();
        // The instances whose picture the figure owns: its unit attachments, its worn items'
        // effects and its talk mark. They take the figure's own fade and vanish with it
        // (EFFECT-02-14: vt14, 0x008AAF50, draws them in the figure's state alpha).
        let mut figure_own: std::collections::BTreeSet<usize> = Default::default();
        // The building sub-object instances of this frame: `(instance index, kind, cell, name)`,
        // positioned from what they drew once the pass has evaluated them.
        let mut subpart_rows: Vec<(usize, u8, Cell, &'static str)> = Vec::new();
        // The figures' floor rings of this frame: `(instance index, slot, test-effect row)`, so
        // the probe can name the row and the scale the ring is drawn at (EFFECT-02-14).
        let mut auras: Vec<(usize, u16, u32)> = Vec::new();
        // The mindbreaker orb's height over its cell's ground (EFFECT-02-10, the probe's
        // `orb_lift`), taken where the record's placement is built.
        let mut orb_lift = 0.0_f32;
        // The talk marks this frame draws and the heights their anchors read (RENDER-02-17, the
        // probe's `talk_mark`).
        let mut talk_marks: Vec<TalkMarkPlacement> = Vec::new();
        // The instances drawn under the water (the fish deposits), by index.
        let mut under_water: std::collections::BTreeSet<usize> = Default::default();
        // The world's lights, by index: the chests', the map objects' and the buildings' effects
        // draw their `Radiosity` halo as the original adds it, a screen value (RENDER-02-18,
        // liannonfx-r69; r68 had left the halo out and the light read as a bare ground pool).
        let mut world_lights: std::collections::BTreeSet<usize> = Default::default();
        // The building lanterns the Modern light brightens (FX-01-R33-elflight33-1).
        let mut lantern_boosts: std::collections::BTreeMap<usize, _> = Default::default();
        // Each figure's bones once per frame, however many effects it carries.
        let anchors: std::cell::RefCell<BTreeMap<u16, Option<Anchor>>> = Default::default();
        let anchor = |slot: u16| {
            anchors
                .borrow_mut()
                .entry(slot)
                .or_insert_with(|| self.anchor(input, slot))
                .clone()
        };
        let point = |c: sf_game::Cell| {
            record_shows(input.fog_level, c)
                .then(|| Placement::Point(cell_frame(input.heights, c, 0)))
        };
        let place = |at: EffectAt| -> Option<Placement> {
            match at {
                EffectAt::Figure(s) => anchor(s).map(|a| Placement::Figure(Box::new(a))),
                EffectAt::Cell(c) => point(c),
                EffectAt::Object(_) => input.world.effect_cell(at).and_then(point),
                EffectAt::Nothing => None,
            }
        };
        // A shock wave's blast pushes the plants and the rain (RENDER-04 §4): the spell's own
        // blast radius is `Params[4]` cells (SPELL-01-09, area strike `Shock`: Shockwave, line 92
        // -> job 92) around the caster, so the gush is the strike's own size, fired once per
        // record.
        self.gust_shock_waves(input);
        for (key, rec) in input.world.visual_effects.iter() {
            // The held bindstone record (kGdEffectPlayerBind, 26) is drawn once per owned stone
            // from the monument list below, so the record itself is skipped here.
            if rec.kind == sf_game::effects::kind::PLAYER_BIND {
                continue;
            }
            // A tower's shooter shows no cast cue: the engine's PreCast handler (0x006EC750)
            // adds the type-1 effect record only for a figure without flag 0x20000 (TOWER).
            // Without the test the spell lines with no cast row of their own (the arrow tower,
            // `object_effect_register.lua`) fall back to the default cast, `Lightning`, and a
            // lightning flashed at the tower with every shot (r44 figanim, RENDER-06-F6).
            if is_tower_cast(input.world, rec) {
                continue;
            }
            // A hit record whose target is not a figure (an area spell's position) shows the
            // line's world hit (0x007E0AA0: type 3 -> kGdEffectSpellHitWorld 2).
            let kind = match (rec.kind, rec.target) {
                (sf_game::effects::kind::SPELL_HIT_TARGET, EffectAt::Figure(_)) => rec.kind,
                (sf_game::effects::kind::SPELL_HIT_TARGET, _) => {
                    sf_game::effects::kind::SPELL_HIT_WORLD
                }
                _ => rec.kind,
            };
            // A weapon's shot is drawn by its shooter (0x007E0AA0): stones, hammers, burning
            // arrows; all else by its spell's line.
            let line = input.world.drawn_line(rec);
            let Some(object) = self.lib.lookup(u32::from(kind), u32::from(line)) else {
                continue;
            };
            let Some(target) = place(rec.target).map(|p| {
                // An effect object that names a bone sits on that bone of the object the record
                // is on (the engine's `SetBone` text path 0x007CD710 -> 0x008AACB0, the name
                // looked up in the parent's skeleton: a figure's 0x008B6930, a building's
                // 0x0086E050 kind 2 -> 0x0089DE40 -> 0x008BEE80). On a building record the
                // object's `bone="Shoot"` names the building's `Bip Bone Shoot`: the
                // mindbreaker's standing orb hangs at the tower's top, not at the cell's ground
                // (EFFECT-02-10).
                match (&p, rec.target) {
                    (Placement::Point(_), EffectAt::Cell(c)) => {
                        let bone = self.lib.objects.get(object).map_or(0, |o| o.bone);
                        building_bone_placement(input, c, bone).unwrap_or(p)
                    }
                    _ => p,
                }
            }) else {
                continue;
            };
            if rec.kind == sf_game::effects::kind::TOWER_MENTAL_IDLE {
                if let (Placement::Point(at), EffectAt::Cell(c)) = (&target, rec.target) {
                    let ground = cell_frame(input.heights, c, 0).pos[2];
                    orb_lift = orb_lift.max(at.pos[2] - ground);
                }
            }
            let power = input
                .world
                .handlers
                .spells
                .row(rec.spell)
                .map_or(1.0, |r| (f32::from(r.effect_power) / 100.0).clamp(0.0, 1.0));
            let on = match rec.target {
                EffectAt::Figure(s) => Some(s),
                _ => None,
            };
            // The record rides its own window like every record's. The summoning's fountain
            // repeats over it by the data's own loop: `Summon` (`object_effect_init.lua`)
            // throws its 33 particles on `Throw`/`Burst` translations of range 5 whose play
            // mode is the helper's default `kDrwPlayLooped` (`SetEffectParams`), so the movie
            // re-fires the burst every 5 s for as long as the record runs (r63c: the per-5 s
            // record re-fire was ours and is out; the engine's pump 0x006BEC60 registers the
            // record and the movie loops).
            instances.push((
                on,
                EffectInstance {
                    object,
                    key,
                    begin: rec.start as f32 / 10.0,
                    end: rec.end() as f32 / 10.0,
                    power,
                    alpha: rec.alpha(input.clock),
                    kind,
                    line,
                    target,
                    source: place(rec.source),
                },
            ));
        }
        // A figure that takes a blow sprays its race's blood (EFFECT-02-09). The engine's figure
        // event gate 0x007A7020 (the sim's events 5/0x19/0x1F - our `FigureHurt`, posted by
        // 0x006F4A57 for a blade, a shot or a spell alike) calls 0x007D9660, which picks the
        // effect object by the victim's race `Flags` bit 6 (0x0066DA70): set -> 2002 `BloodRed`,
        // clear -> 2006 `BloodBlack`, and spawns it at the figure for a 1 s window (0x00883BD0).
        // The setting byte the same path reads (+0x376, `Graphic.ShowBlood`, fallback 2 in
        // 0x007B0D10) picks the content mode: 2 = the race's own colour, 1 = black for every
        // victim, else none. Nothing of it is in the sim.
        for &(slot, landed) in input.hits {
            let begin = landed as f32 / 10.0;
            let age = now - begin;
            if !(0.0..BLOOD_SECONDS).contains(&age) {
                continue;
            }
            let Some(figure) = input.world.figure(slot).filter(|f| !f.is_free()) else {
                continue;
            };
            // The fog gate: the anchored figure is one the player sees (FOG-01, 0x007A7020).
            let Some(target) = anchor(slot) else {
                continue;
            };
            let flags = input.world.handlers.spells.race_flags(figure.race);
            let Some(red) = input.blood.red(flags) else {
                continue;
            };
            let Some(object) = self.lib.named(if red { "BloodRed" } else { "BloodBlack" }) else {
                continue;
            };
            instances.push((
                Some(slot),
                EffectInstance {
                    object,
                    // Distinct per blow and stable while it plays: only blows of the last
                    // `BLOOD_SECONDS` are instances at once, so the tick byte tells them apart.
                    key: BLOOD_KEY + (landed as u32 & 0xFF) * 0x100 + u32::from(slot),
                    begin,
                    end: begin + BLOOD_SECONDS,
                    power: 1.0,
                    alpha: 1.0,
                    kind: 0,
                    line: 0,
                    target: Placement::Figure(Box::new(target)),
                    source: None,
                },
            ));
        }
        // The scripted gates' door leaves are derived from the objects' own kinds (O2-11), not read
        // from the effects a script started once: the cutscene's list for such an object is skipped.
        let gates = gate_leaf_plan(input.world, input.cutscene, input.gate_leaf_names);
        let managed: std::collections::BTreeSet<u32> = gates.iter().map(|g| g.script).collect();
        if let Some(cut) = input.cutscene {
            let mut key = SCRIPT_EFFECT_KEY;
            let mut push = |list: &[FigureEffect], target: Placement, on: Option<u16>| {
                for e in list {
                    // A stopped script effect is gone (0xFD9 removes it); the sim's records fade,
                    // the scripts' effects do not.
                    if e.stopped.is_some() {
                        continue;
                    }
                    let Some(object) = self.lib.script_effect(e.number) else {
                        continue;
                    };
                    key += 1;
                    let begin = e.since as f32 / 10.0;
                    instances.push((
                        on,
                        EffectInstance {
                            object,
                            key,
                            begin,
                            end: e.until.map_or(begin, |u| u as f32 / 10.0),
                            power: 1.0,
                            alpha: 1.0,
                            kind: 0,
                            line: 0,
                            target: target.clone(),
                            source: None,
                        },
                    ));
                }
            };
            for (slot, list) in &cut.effects {
                if let Some(a) = anchor(*slot) {
                    push(list, Placement::Figure(Box::new(a)), Some(*slot));
                }
            }
            for (npc, list) in &cut.object_effects {
                if managed.contains(npc) {
                    continue;
                }
                let at = self.objects.get(npc);
                if let Some((cell, angle)) = at.filter(|(c, _)| record_shows(input.fog_level, *c)) {
                    push(
                        list,
                        Placement::Point(cell_frame(input.heights, *cell, *angle)),
                        None,
                    );
                }
            }
            for ((x, y), list) in &cut.world_effects {
                if !record_shows(input.fog_level, Cell::new(*x, *y)) {
                    continue;
                }
                push(
                    list,
                    Placement::Point(cell_frame(input.heights, Cell::new(*x, *y), 0)),
                    None,
                );
            }
        }
        for (k, gate) in gates.iter().enumerate() {
            if input.fog_level.is_some_and(|level| level(gate.cell) == 0) {
                continue;
            }
            let Some(object) = self.lib.script_effect_named(&gate.name) else {
                continue;
            };
            let begin = gate.since.map_or(GATE_LEAF_SETTLED, |s| s as f32 / 10.0);
            instances.push((
                None,
                EffectInstance {
                    object,
                    key: OBJECT_EFFECT_KEY + 0x4000 + k as u32,
                    begin,
                    end: begin,
                    power: 1.0,
                    alpha: 1.0,
                    kind: 0,
                    line: 0,
                    target: Placement::Point(cell_frame(input.heights, gate.cell, gate.angle)),
                    source: None,
                },
            ));
        }
        let mut loot_rows: Vec<crate::effects_view::LootAnchor> = Vec::new();
        // The shimmer of loot (LOOT-01-10): every drawn corpse that still has its HAS_LOOT flag
        // carries the "Loot" effect, a chest with items "LootTreasure", until the flag is gone -
        // and neither draws while the ShowLoot option is off (0x008AAF50, 0x008B7A80).
        if let Some(object) = self.lib.named("Loot").filter(|_| input.show_loot) {
            for view in &input.figures {
                let loot = input
                    .world
                    .figure(view.slot)
                    .is_some_and(|f| f.has_flag(figure_flags::HAS_LOOT));
                let Some(target) = loot.then(|| anchor(view.slot)).flatten() else {
                    continue;
                };
                // The probe's `render.effects.loot` (LOOT-01-10, the owner's 2026-12-02
                // "not aligned" report): the shimmer's anchor frame as the effect draws it - the
                // root, the chest bone it hangs on and the size it scales by - so a scenario
                // proves the light sits on the body the scene drew instead of judging a picture.
                loot_rows.push(crate::effects_view::LootAnchor {
                    slot: view.slot,
                    root: target.root.pos,
                    chest: target.bone_world(2), // kDrwBoneChest (consts.rs: 2, "Spine1")
                    size: target.size,
                    rest_roll: view.rest.roll,
                    rest_slide: view.rest.slide,
                });
                instances.push((
                    Some(view.slot),
                    EffectInstance {
                        object,
                        key: LOOT_KEY + u32::from(view.slot),
                        begin: 0.0,
                        end: 0.0,
                        power: 1.0,
                        // The owner's round-35 finding: the shimmer's light read far too bright.
                        // Its alpha scales both the billboard and the light it casts
                        // (`eval.rs`'s `Element::Light`), so it is held at LOOT_ALPHA.
                        alpha: LOOT_ALPHA,
                        kind: 0,
                        line: 0,
                        target: Placement::Figure(Box::new(target)),
                        source: None,
                    },
                ));
            }
        }
        if let Some(object) = self.lib.named("LootTreasure").filter(|_| input.show_loot) {
            for cell in &input.chests {
                world_lights.insert(instances.len());
                instances.push((
                    None,
                    EffectInstance {
                        object,
                        key: LOOT_KEY + 0x10000 + u32::from(cell.x) * 1024 + u32::from(cell.y),
                        begin: 0.0,
                        end: 0.0,
                        power: 1.0,
                        alpha: 1.0,
                        kind: 0,
                        line: 0,
                        target: Placement::Point(cell_frame(input.heights, *cell, 0)),
                        source: None,
                    },
                ));
            }
        }
        // The mark over a talkable NPC's head (DIALOG-01-07: HAS_DIALOG marks a figure the
        // avatar can talk to, IMPORTANT_DIALOG picks the main-quest icon; a merchant gets the
        // coin). `object_effect_tests.lua` builds them at the crown bone: "Dialog" (question),
        // "DialogImportant" (attention), "Merchant". They show while the avatar is near.
        for view in &input.figures {
            let Some(name) = talk_mark_kind(input.world, view.slot, input.hero) else {
                continue;
            };
            let Some(object) = self.lib.named(name) else {
                continue;
            };
            let Some(target) = anchor(view.slot) else {
                continue;
            };
            talk_marks.push(talk_mark_placement(view.slot, name, &target));
            figure_own.insert(instances.len());
            instances.push((
                Some(view.slot),
                EffectInstance {
                    object,
                    key: TALK_MARK_KEY + u32::from(view.slot),
                    begin: 0.0,
                    end: 0.0,
                    power: 1.0,
                    alpha: 1.0,
                    kind: 0,
                    line: 0,
                    target: Placement::Figure(Box::new(target)),
                    source: None,
                },
            ));
        }
        // The figures' own attached effects (lights21, EFFECT-02 "figure attachments"): what the
        // figure draw 0x008AAF50 plays on a figure every frame - its unit type's
        // `DrwUnitAttachmentsAdd` effects, the engine's fixed unit effects and the forest
        // spirit's wisp - and what its worn equipment objects carry (`AttachEffect`). They are
        // standing light sources like a lantern's (`Radiosity`), so they light as world lights.
        for view in &input.figures {
            let Some(figure) = input.world.figure(view.slot).filter(|f| !f.is_free()) else {
                continue;
            };
            let attached = figure_attachments(&self.lib, figure);
            // The floor ring among them, so the probe can name its row and drawn scale.
            let aura =
                aura_row(figure).and_then(|row| self.lib.script_effect(row).map(|o| (row, o)));
            if !attached.is_empty() {
                if let Some(target) = anchor(view.slot) {
                    for (k, object) in attached.into_iter().enumerate() {
                        let index = instances.len();
                        world_lights.insert(index);
                        figure_own.insert(index);
                        instances.push((
                            Some(view.slot),
                            EffectInstance {
                                object,
                                key: attachment_key(view.slot, k),
                                begin: 0.0,
                                end: 0.0,
                                power: 1.0,
                                alpha: 1.0,
                                kind: 0,
                                line: 0,
                                target: Placement::Figure(Box::new(target.clone())),
                                source: None,
                            },
                        ));
                        if let Some((row, ring)) = aura {
                            if ring == object {
                                auras.push((index, view.slot, row));
                            }
                        }
                    }
                }
            }
            let Some(model) = view.model.filter(|m| !m.held().is_empty()) else {
                continue;
            };
            let female = figure.has_flag(figure_flags::FEMALE);
            if !model
                .held()
                .iter()
                .any(|h| !self.lib.equipment_effects(h.item, female).is_empty())
            {
                continue;
            }
            let (movie, time) = view
                .clip
                .map_or((None, 0.0), |(k, t)| (Some((k, view.variant)), t));
            let root = Frame::turned(view.at, view.turn);
            let yaw = view.turn + sf_render::figure_model::MESH_FORWARD_YAW;
            let mut k = 0;
            for (item, origin, rows) in model.held_frames_variant(movie, time) {
                let slot_frame = Frame {
                    pos: sf_render::rest_point(origin, yaw, view.rest),
                    rows,
                };
                let frame = root.then(&slot_frame);
                for &object in self.lib.equipment_effects(item, female) {
                    world_lights.insert(instances.len());
                    figure_own.insert(instances.len());
                    instances.push((
                        Some(view.slot),
                        EffectInstance {
                            object,
                            key: attachment_key(view.slot, ATTACHMENTS_PER_FIGURE / 2 + k),
                            begin: 0.0,
                            end: 0.0,
                            power: 1.0,
                            alpha: 1.0,
                            kind: 0,
                            line: 0,
                            target: Placement::Point(frame),
                            source: None,
                        },
                    ));
                    k += 1;
                }
            }
        }
        // The effects the map's own objects carry: every placed object, portal included, whose
        // first mesh `RegisterObjectEffect` names (the portal's `Portal` is the one the owner
        // misses on Greyfell).
        if !self.object_effects.is_empty() {
            for (k, e) in self.object_effects.iter().enumerate() {
                if input.fog_level.is_some_and(|level| level(e.cell) == 0) {
                    continue;
                }
                // `RegisterObjectEffect` hangs the effect on the object's own drawable
                // (`ElementSubObject`, drawn in the parent's frame by 0x00870440): a removed
                // object takes its torch or portal light with it (render158). A world without
                // its object table (a bare view) keeps the map's list.
                if !e.deposit && !carrier_stands(input.world, e.cell) {
                    continue;
                }
                let power = if e.deposit {
                    // The deposit's amount fraction (0x007D1C60 -> 0x007E1020); a deposit the
                    // world no longer holds carries no effect.
                    match deposit_effect_power(input.world, e.cell) {
                        Some(power) => power,
                        None => continue,
                    }
                } else {
                    1.0
                };
                let mut frame = cell_frame(input.heights, e.cell, e.angle);
                if e.on_water {
                    let levels = self
                        .water_levels
                        .get_or_init(|| water_levels(input.world, &self.water_sources));
                    frame.pos[2] = fish_anchor_height(levels, e.cell);
                    under_water.insert(instances.len());
                }
                let at = frame.point(e.offset);
                frame.pos = at;
                world_lights.insert(instances.len());
                instances.push((
                    None,
                    EffectInstance {
                        object: e.object,
                        key: OBJECT_EFFECT_KEY + k as u32,
                        begin: 0.0,
                        end: 0.0,
                        power,
                        alpha: 1.0,
                        kind: 0,
                        line: 0,
                        target: Placement::Point(frame),
                        source: None,
                    },
                ));
            }
        }
        // The lakes' own surface effect (RENDER-01-67, render158): `LakeWave` on a water lake,
        // `SwampBlubb` on a swamp and `LavaFire` on lava, at the lake's vertices inside their
        // windows (`sf_render::lake_wave`, 0x0088E250), where the vertex's cell is visible
        // (0x0089913F: the fog's lit level 0x40 or more).
        if lake_waves_on() {
            let mut held = self.lake_waves.borrow_mut();
            let waves = held.get_or_insert_with(|| {
                let lakes = sf_render::water::lakes(input.world, &self.water_sources);
                sf_render::lake_wave::LakeWaves::new(
                    &lakes,
                    |x, y| {
                        let cell = Cell::new(x, y);
                        input
                            .world
                            .grid
                            .cell(cell)
                            .map(|_| input.world.grid.height(cell))
                    },
                    now,
                )
            });
            waves.advance(now);
            let mut objects: BTreeMap<&'static str, Option<usize>> = BTreeMap::new();
            for (slot, record, name) in waves.drawn(now) {
                if input
                    .fog_level
                    .is_some_and(|level| level(record.cell) < 0x40)
                {
                    continue;
                }
                let Some(object) = *objects.entry(name).or_insert_with(|| self.lib.named(name))
                else {
                    continue;
                };
                instances.push((
                    None,
                    EffectInstance {
                        object,
                        key: LAKE_WAVE_KEY + (slot as u32 % 1_000_000),
                        begin: record.start,
                        end: record.end,
                        power: 1.0,
                        alpha: 1.0,
                        kind: 0,
                        line: 0,
                        target: Placement::Point(Frame::at(record.at)),
                        source: None,
                    },
                ));
            }
        }
        // The buildings' own sub-object effects (`object_building_init.lua`'s `AttachEffect`
        // rows, RENDER-01-40): the temple of light's turning crystal (17), the Soulforger's
        // black and green crystals (166/165) and the undead spawns' fog (153/148). The engine
        // hangs the effect on the building's draw object (`ElementSubObject`), so it stands
        // for the building's whole life at its own frame and its movie's own clock: the
        // crystals' `Rotation{}` (one turn a second, `kDrwPlayLooped`) turns with it. A
        // building under construction keeps its body without them (the drawn body is the
        // scaffold's), and one falling (health 0) or fallen loses them with the draw.
        // `begin` is 0, as the engine's element ctor 0x0086FBD0 leaves it: the movie's phase
        // is the effect clock itself - the sim tick saved in chunk 0x09 - so a load at tick T
        // draws the turn of T with no extra saved state (RENDER-01-47, moving23).
        if !self.building_effects.is_empty() {
            for rec in input.world.rts.records.values() {
                let Some(list) = self.building_effects.get(&rec.kind) else {
                    continue;
                };
                if !sf_render::building_effects::plays_slots(rec) {
                    continue;
                }
                // A building's own effect shows wherever the cell is explored, like a map
                // object's (0x007A7020's gate for the effects at a cell).
                if input.fog_level.is_some_and(|level| level(rec.cell) == 0) {
                    continue;
                }
                let base = sf_render::building_effects::building_effect_frame(
                    input.world,
                    rec.kind,
                    rec.cell,
                    rec.angle,
                );
                for (k, e) in list.iter().enumerate() {
                    let mut frame = base;
                    frame.pos = base.point(e.offset);
                    world_lights.insert(instances.len());
                    subpart_rows.push((instances.len(), rec.kind, rec.cell, e.name));
                    instances.push((
                        None,
                        EffectInstance {
                            object: e.effect,
                            key: building_sub_key(rec.kind, rec.cell, k),
                            begin: 0.0,
                            end: 0.0,
                            power: 1.0,
                            alpha: 1.0,
                            kind: 0,
                            line: 0,
                            target: Placement::Point(frame),
                            source: None,
                        },
                    ));
                }
            }
        }
        // The specials' own object effects (H5): the bindstone's `Bindstone` light. A held
        // bindstone adds the engine's bind record (RENDER-02-LIGHTING 10.4): 0x006BAFB0 gives
        // a stone the player holds a `kGdEffectPlayerBind` record from the stone to itself with
        // no length - it lasts until the slot is reset - and keeps its id in the slot (+0x10).
        // The register hangs `MonumentBind` on that kind (line 0): four pale-yellow diamonds
        // with star halos turning round the stone at 1.4 up, no light atom. The claim's own
        // `kGdEffectMonumentClaimed` (0x006B9D30) has no row for 0x301 nor a default, so it
        // draws nothing on a bindstone; the r62 composed white plate light was ours and is out.
        let bind = self.lib.lookup(PLAYER_BIND, 0);
        for (object, monument) in input.world.rts.monuments.iter() {
            let Some((effect, offset)) = self.special_effects.get(&monument.kind) else {
                continue;
            };
            let mut frame = cell_frame(input.heights, monument.cell, monument.angle);
            frame.pos = frame.point(*offset);
            // A map object's own effect (`RegisterObjectEffect`), so its light is a world light
            // like the other map objects' (FX-01-4: the Modern reach).
            world_lights.insert(instances.len());
            instances.push((
                None,
                EffectInstance {
                    object: *effect,
                    key: SPECIAL_EFFECT_KEY + u32::from(*object),
                    begin: 0.0,
                    end: 0.0,
                    power: 1.0,
                    alpha: 1.0,
                    kind: 0,
                    line: 0,
                    target: Placement::Point(frame),
                    source: None,
                },
            ));
            if let Some(bind) = bind.filter(|_| monument.is_bindstone() && monument.owner != 0) {
                // The record's source and target are the stone itself (special kind 3): the
                // effect stands at the stone's own position and turn, open-ended.
                instances.push((
                    None,
                    EffectInstance {
                        object: bind,
                        key: BIND_HELD_KEY + u32::from(*object),
                        begin: 0.0,
                        end: 0.0,
                        power: 1.0,
                        alpha: 1.0,
                        kind: 0,
                        line: 0,
                        target: Placement::Point(cell_frame(
                            input.heights,
                            monument.cell,
                            monument.angle,
                        )),
                        source: None,
                    },
                ));
            }
        }
        // A held monument's claim record (EFFECT-02-07): 0x006B9D30 fires the open-ended
        // `kGdEffectMonumentClaimed` at the claim, and the register's row for the monument's
        // object id draws the statues' eye StarBursts and, on the hero monument, the six
        // brazier fires (`HeroMonumentClaimed`). The banners in the same effect are skins, the
        // scene's own nodes; the bindstone's kind 21 has no row and draws nothing.
        for (object, monument) in input.world.rts.monuments.iter() {
            let Some(effect) =
                claimed_record(monument).and_then(|(kind, line)| self.lib.lookup(kind, line))
            else {
                continue;
            };
            instances.push((
                None,
                EffectInstance {
                    object: effect,
                    key: CLAIMED_KEY + u32::from(*object),
                    begin: 0.0,
                    end: 0.0,
                    power: 1.0,
                    alpha: 1.0,
                    kind: 0,
                    line: 0,
                    target: Placement::Point(cell_frame(
                        input.heights,
                        monument.cell,
                        monument.angle,
                    )),
                    source: None,
                },
            ));
        }
        // A monument at work (RENDER-01-26): while a production runs, the engine's
        // `MonumentActive` beam, smoke and fountain. A hero's summoning is a production like
        // any other: 0x006BEC60 fires the open-ended `kGdEffectMonumentWorking` record (22) at
        // every production start while the slot holds none and drops it at the end
        // (0x006DCAA0), so the hero monument shows its `HeroMonumentActive` for the summoning.
        // Its own `kGdEffectSummonHero` record (9) has no register row and draws nothing; the
        // hero's appearing takes `MaterializeInMonument` on the figure (the sim's
        // `kGdEffectHeroAppears`, 10). The banners themselves are the scene's
        // (LiveScene::banners).
        for (object, monument) in input.world.rts.monuments.iter() {
            let name = match monument_clip(monument) {
                MonumentClip::Idle => continue,
                MonumentClip::Working | MonumentClip::Summoning => {
                    working_effect(input.world.engine_monument(monument.kind))
                }
            };
            let Some(effect) = self.lib.named(name) else {
                continue;
            };
            instances.push((
                None,
                EffectInstance {
                    object: effect,
                    key: MONUMENT_KEY + u32::from(*object),
                    begin: 0.0,
                    end: 0.0,
                    power: 1.0,
                    alpha: 1.0,
                    kind: 0,
                    line: 0,
                    target: Placement::Point(cell_frame(
                        input.heights,
                        monument.cell,
                        monument.angle,
                    )),
                    source: None,
                },
            ));
        }
        // A burning or falling building (worldfx-r47): the engine's `kGdEffectBuilding` family
        // plays `BuildingFire` and `PlasmaSmoke` on a damaged building and `Destroy` in the
        // fall (`object_building_init.lua` 6..11, the slots kDrwBuildingEffectFlame/Smoke/
        // Destroy). The rules (0x0089DA20 with 0x0089D5D0's tail): the damage percent is
        // `100 - health * 100 / max` (the flame and its sound burn over 25 %, slots 0 and 1;
        // a site under construction raises the `Build` dust, slot 2, both in
        // `building_effects::scene_effects`); the fall's `Destroy` power is the window's ticks
        // left over 60 (1 at the fall, 0 at the teardown). The fall rides the combat
        // contract's own `rts.falling` window; the combat rules are combat-r47's, this only
        // reads their state.
        // (fx-r60: the flame of a damaged building is no longer played here: the pass 0x0089DA20
        // burns `BuildingFire` at the building's `destroy` bones with the damage percent as its
        // power - `building_effects::scene_effects`; only the fall's smoke stays.)
        for (id, record) in input.world.rts.records.iter() {
            let Some(teardown) = input.world.rts.falling.get(id) else {
                continue;
            };
            // The fall's smoke is the data's `Destroy` in both collapse settings (render-r64
            // item 3, the owner's 11-14 report: emitted particles from the data's effect, not a
            // steady texture): 40 `Smoke` particles the helper turns by a random angle round z,
            // so they fly out on every side (`the_shipped_destroy_smoke_flies_out_on_every_side`).
            // The effect starts at the fall and ends at the teardown, so its particles run from
            // their first frame; the r62 open-ended draw ran the clock from 0 and showed the
            // particles frozen at their last frame, and the composed `CollapseDust` (ours) is out.
            // Power: the engine's rule, the window's ticks left over 60.
            const FALL_WINDOW_TICKS: u64 = 60;
            let Some(effect) = self.lib.named("Destroy") else {
                continue;
            };
            // Placed at the centre of the drawn body's box (0x0089D5D0's fall branch, DESTRUCT-01
            // 12), not the anchor cell: a body offset from its anchor (Liannon's huts) had its
            // smoke spread off to one side.
            let frame = match input.building_bones {
                Some(bones) => sf_render::building_effects::fall_frame(
                    input.world,
                    record.kind,
                    record.cell,
                    record.angle,
                    bones.get(&record.kind),
                ),
                None => cell_frame(input.heights, record.cell, record.angle),
            };
            LAST_FALL_SMOKE_OFFSET.store(
                {
                    let anchor = cell_frame(input.heights, record.cell, record.angle).pos;
                    let d = ((frame.pos[0] - anchor[0]).powi(2)
                        + (frame.pos[1] - anchor[1]).powi(2))
                    .sqrt();
                    (d * 100.0) as usize
                },
                std::sync::atomic::Ordering::Relaxed,
            );
            let fall_tick = teardown.saturating_sub(FALL_WINDOW_TICKS);
            let (begin, end, key) = (
                fall_tick as f64 / 10.0,
                *teardown as f64 / 10.0,
                BURN_KEY + u32::from(*id) + 0x1_0000,
            );
            let power = teardown
                .saturating_sub(input.world.tick)
                .min(FALL_WINDOW_TICKS) as f32
                / FALL_WINDOW_TICKS as f32;
            instances.push((
                None,
                EffectInstance {
                    object: effect,
                    key,
                    begin: begin as f32,
                    end: end as f32,
                    power,
                    alpha: 1.0,
                    kind: 0,
                    line: 0,
                    target: Placement::Point(frame),
                    source: None,
                },
            ));
        }
        // A bindstone the player took flashes the engine's `MonumentBind` burst once: the
        // pale-yellow stars and the diamond over the stone (`object_effect_monument.lua` 213,
        // the `kGdEffectPlayerBind` registration on object id 0), then nothing — the stone
        // goes back to its one `Bindstone` light, which the data hangs on every stone whatever
        // its state (RENDER-02-LIGHTING 10.3). No claimed-state glow of our own: the data
        // ships none (the round-43 draft glow is gone).
        for (object, age) in input.binds {
            let Some((_, monument)) = input.world.rts.monuments.get_key_value(object) else {
                continue;
            };
            let Some(effect) = self.lib.named("MonumentBind") else {
                continue;
            };
            let begin = now - *age;
            instances.push((
                None,
                EffectInstance {
                    object: effect,
                    key: BIND_KEY + u32::from(*object),
                    begin,
                    end: begin + MONUMENT_BIND_SECONDS,
                    power: 1.0,
                    alpha: 1.0,
                    kind: 0,
                    line: 0,
                    target: Placement::Point(cell_frame(
                        input.heights,
                        monument.cell,
                        monument.angle,
                    )),
                    source: None,
                },
            ));
        }
        // The scene's own effects: a building's effect slots (its lanterns, its chimney smoke;
        // RENDER-01-38) and the rally click's `RallyFade` (RTS-01-43), each by its saved name at
        // the frame the scene gives.
        for e in input.scene_effects {
            if input.fog_level.is_some_and(|level| level(e.cell) == 0) {
                continue;
            }
            let Some(effect) = self.lib.named(e.effect) else {
                continue;
            };
            let (begin, end) = match e.window {
                Some((age, span)) => (now - age, now - age + span),
                None => (0.0, 0.0),
            };
            world_lights.insert(instances.len());
            if let Some(boost) = sf_render::building_effects::modern_lantern_boost(e.effect) {
                lantern_boosts.insert(instances.len(), boost);
            }
            instances.push((
                None,
                EffectInstance {
                    object: effect,
                    key: SCENE_EFFECT_KEY + e.key,
                    begin,
                    end,
                    power: e.power,
                    alpha: 1.0,
                    kind: 0,
                    line: 0,
                    target: Placement::Point(e.frame),
                    source: None,
                },
            ));
        }
        let floor = |x: f32, y: f32| input.heights.world_height(x, y);
        crate::perf_probe::lap("effects_instances");
        let mut emitted: Vec<Emitted<'_>> = Vec::with_capacity(instances.len());
        // Each instance evaluates on its own (it reads the library and the ground only), so
        // the pose pool shares them out and returns the results in the instances' order
        // (appcpu-r61); the batch is assembled from that order exactly as before.
        // `OPENFORCE_FX_PAR=0` evaluates them one after another.
        let fires: Vec<_> = FIRE_EFFECTS
            .iter()
            .filter_map(|name| self.lib.named(name))
            .collect();
        let burning = self.lib.named(BURNING_EFFECT);
        // Lighting Extreme's effect lights and flames (ours, RENDER-01-R36-xlight36-1/-3):
        // per instance whether a light is derived, where it hangs and how the flame flickers.
        let extreme = sf_render::effects::glow::active();
        let haze: Vec<_> = sf_render::effects::glow::HAZE
            .iter()
            .filter_map(|name| self.lib.named(name))
            .collect();
        let our_flames: Vec<_> = OUR_FLAMES
            .iter()
            .filter_map(|name| self.lib.named(name))
            .collect();
        let profile = |object| {
            std::sync::Arc::clone(
                self.glow_profiles
                    .borrow_mut()
                    .entry(object)
                    .or_insert_with(|| {
                        std::sync::Arc::new(sf_render::effects::glow::profile(
                            &self.lib, &self.art, object,
                        ))
                    }),
            )
        };
        let jobs: Vec<EvalJob<'_>> = instances
            .iter()
            .enumerate()
            .map(|(k, (on, inst))| EvalJob {
                lib: &self.lib,
                inst,
                now,
                floor: &floor,
                world_light: world_lights.contains(&k),
                lantern_boost: lantern_boosts.get(&k).copied(),
                light_class: {
                    // A spell's own effect record (a cast's, a hit's, a tick's, a resolve's,
                    // a projectile's): at Lighting Extreme its small data light is raised
                    // (RENDER-02-19a, ours). It is never a standing light: a spell's light
                    // passes with its stage, however short the record lives.
                    let spell = matches!(
                        inst.kind,
                        sf_game::effects::kind::SPELL_CAST
                            | sf_game::effects::kind::SPELL_HIT_WORLD
                            | sf_game::effects::kind::SPELL_HIT_TARGET
                            | sf_game::effects::kind::SPELL_DOT_HIT_TARGET
                            | sf_game::effects::kind::SPELL_MISS_TARGET
                            | sf_game::effects::kind::SPELL_RESOLVE
                            | sf_game::effects::kind::SPELL_TARGET_RESISTED
                            | sf_game::effects::kind::SPELL_RESOLVE_SELF
                            | sf_game::effects::kind::AURA_RESOLVE
                            | sf_game::effects::kind::PROJECTILE
                            | sf_game::effects::kind::METEOR_FALL
                            | sf_game::effects::kind::METEOR_HIT
                            | sf_game::effects::kind::BLIZZARD_FALL
                            | sf_game::effects::kind::BLIZZARD_HIT
                            | sf_game::effects::kind::STONE_FALL
                            | sf_game::effects::kind::STONE_HIT
                    );
                    // A standing effect: at a place (a map object's, a building's, a script's
                    // campfire), not a figure's, from no source and without a window.
                    let fixed = matches!(inst.target, Placement::Point(_))
                        && inst.source.is_none()
                        && !figure_own.contains(&k)
                        && inst.end <= inst.begin
                        && Some(inst.object) != burning
                        && !spell;
                    let fire = fires.contains(&inst.object);
                    let flame = extreme && our_flames.contains(&inst.object);
                    let derive = extreme && !self.lib.tree_has_light(inst.object, 0);

                    let anchor = match inst.target {
                        Placement::Point(at) if derive && (fixed || fire) => {
                            Some(at.point(profile(inst.object).centre))
                        }
                        _ => None,
                    };
                    sf_render::effects::LightClass {
                        derive,
                        haze: haze.contains(&inst.object),
                        flame,
                        flicker: (extreme && fire)
                            .then(|| sf_render::effects::glow::flicker(inst.key, now)),
                        anchor,
                        hang: match (&inst.target, anchor) {
                            (Placement::Point(at), Some(anchor)) => anchor[2] - at.pos[2],
                            _ => 0.0,
                        },
                        fixed,
                        fire,
                        spell,
                        flame_top: self.flame_tops.get(&inst.object).and_then(|top| {
                            match inst.target {
                                Placement::Point(at) => Some(at.pos[2] + top),
                                _ => None,
                            }
                        }),
                    }
                },
                // The figure an effect hangs on names the player whose colour a `kDrwDimPlayer`
                // track draws (lights21).
                player: on
                    .and_then(|slot| input.world.figure(slot))
                    .map(|f| player_colour(&self.lib, f.owner)),
            })
            .collect();
        let parallel =
            *FX_PAR.get_or_init(|| std::env::var_os("OPENFORCE_FX_PAR").is_none_or(|v| v != "0"));
        // An effect with a global trail reads its position history, which the evaluation pushes
        // into: those instances run here, one after another, in the store's own order
        // (EFFECT-01-14). Every other instance is independent and takes the pose pool.
        let trails: Vec<bool> = jobs
            .iter()
            .map(|job| job.lib.object_has_global_trail(job.inst.object))
            .collect();
        let mut trails_out: BTreeMap<usize, Emitted<'_>> = BTreeMap::new();
        if trails.iter().any(|t| *t) {
            let mut store = self.trails.borrow_mut();
            for (k, job) in jobs.iter().enumerate() {
                if !trails.get(k).copied().unwrap_or(false) {
                    continue;
                }
                let out = eval_job_with(job, Some(&mut store));
                trails_out.insert(k, out);
            }
        }
        let plain: Vec<usize> = (0..jobs.len())
            .filter(|k| !trails.get(*k).copied().unwrap_or(false))
            .collect();
        let plain_jobs: Vec<&EvalJob<'_>> = plain.iter().filter_map(|k| jobs.get(*k)).collect();
        let plain_results: Vec<Emitted<'_>> = if parallel && plain.len() > 1 {
            crate::play::pool::map_ordered(&plain_jobs, |job| eval_job(job))
        } else {
            plain_jobs.iter().map(|job| eval_job(job)).collect()
        };
        let mut results: Vec<Emitted<'_>> = Vec::with_capacity(jobs.len());
        let mut rest = plain_results.into_iter();
        for k in 0..jobs.len() {
            match trails_out.remove(&k) {
                Some(out) => results.push(out),
                None => {
                    if let Some(out) = rest.next() {
                        results.push(out);
                    }
                }
            }
        }
        drop(plain_jobs);
        drop(jobs);
        crate::perf_probe::lap("effects_eval_par");
        // The figures' tints first: a figure's own effects take the same effective alpha its
        // node fades by, so the product must be known before they are handed to the batch. It
        // is the product of every `TargetColor` that played on the figure (vt14 recomputes its
        // state alpha as the slot-6 alpha times the figure's target-colour alpha, EFFECT-02-14).
        let mut tints: BTreeMap<u16, [f32; 4]> = BTreeMap::new();
        for ((on, _), out) in instances.iter().zip(&results) {
            if let (Some(slot), Some(tint)) = (on, out.tint) {
                let t = tints.entry(*slot).or_insert([1.0; 4]);
                for (t, c) in t.iter_mut().zip(tint) {
                    *t *= c.clamp(0.0, 1.0);
                }
            }
        }
        // A figure's own effects follow it (EFFECT-02-14: vt14 draws the attachments, the worn
        // items' effects and the talk mark with the state alpha, and none of them once the fade
        // hides the figure). The record effects that play *on* a figure keep their own alpha.
        for (k, (on, _)) in instances.iter().enumerate() {
            if !figure_own.contains(&k) {
                continue;
            }
            let alpha = figure_alpha(on.and_then(|slot| tints.get(&slot)).copied());
            if let Some(out) = results.get_mut(k) {
                follow_figure(out, alpha);
            }
        }
        LAST_WORLD_HALOS.store(
            results
                .iter()
                .flat_map(|o| o.world_halos.iter().map(|r| r.len()))
                .sum(),
            std::sync::atomic::Ordering::Relaxed,
        );
        // The probe-only statics below are rebuilt only while a probe can read them
        // (auditshell76, REPORT.md:555; see `fx_probe_active`). The drawn batch is
        // built either way.
        let fx_probe = fx_probe_active();
        if fx_probe {
            if let Ok(mut drawn) = LAST_FX_OBJECTS.lock() {
                drawn.clear();
                drawn.extend(
                    instances
                        .iter()
                        .zip(&results)
                        .filter(|(_, out)| !out.draws.is_empty() || !out.lights.is_empty())
                        .map(|((_, inst), _)| inst.object),
                );
                LAST_FX_DRAWING.store(drawn.len(), std::sync::atomic::Ordering::Relaxed);
            }
        }
        if fx_probe {
            if let Ok(mut ids) = LAST_FX_IDENTITY.lock() {
                ids.clear();
                for ((_, inst), out) in instances.iter().zip(&results) {
                    if out.draws.is_empty() && out.lights.is_empty() {
                        continue;
                    }
                    let anchor = match &inst.target {
                        Placement::Point(f) => f.pos,
                        Placement::Figure(a) => a.root.pos,
                    };
                    let cell = [
                        (anchor[0] / CELL_SIZE).floor() as i32,
                        (anchor[1] / CELL_SIZE).floor() as i32,
                    ];
                    let on_figure = matches!(inst.target, Placement::Figure(_));
                    ids.push((inst.object, cell, inst.kind, inst.line, on_figure));
                }
            }
        }
        if fx_probe {
            if let Ok(mut places) = LAST_FX_PLACES.lock() {
                places.clear();
                for ((_, inst), out) in instances.iter().zip(&results) {
                    let Some(c) = emitted_centroid(out) else {
                        continue;
                    };
                    let anchor = match &inst.target {
                        Placement::Point(f) => f.pos,
                        Placement::Figure(a) => a.root.pos,
                    };
                    let d = [c[0] - anchor[0], c[1] - anchor[1], c[2] - anchor[2]];
                    let row = places.entry(inst.object).or_insert(([0.0; 3], 0.0, 0));
                    for (s, v) in row.0.iter_mut().zip(d) {
                        *s += v;
                    }
                    row.1 += (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                    row.2 += 1;
                }
            }
        }
        LAST_FX_CLOCK.store(input.clock.to_bits(), std::sync::atomic::Ordering::Relaxed);
        if fx_probe {
            if let Ok(mut subparts) = LAST_FX_SUBPARTS.lock() {
                subparts.clear();
                for (index, kind, cell, name) in &subpart_rows {
                    let Some(out) = results.get(*index) else {
                        continue;
                    };
                    let Some(pos) = emitted_centroid(out) else {
                        continue;
                    };
                    subparts.push(SubpartPlacement {
                        kind: *kind,
                        cell: *cell,
                        name: (*name).to_string(),
                        pos,
                        turn: drawn_turn(out).map(round_hundredths),
                    });
                }
            }
        }
        if fx_probe {
            if let Ok(mut kinds) = LAST_FX_KINDS.lock() {
                kinds.clear();
                kinds.extend(
                    instances
                        .iter()
                        .zip(&results)
                        .filter(|(_, out)| !out.draws.is_empty() || !out.lights.is_empty())
                        .map(|((_, inst), _)| inst.kind)
                        .filter(|k| *k != 0),
                );
            }
        }
        // The classification census (a tool of the audit): off unless OPENFORCE_FX_CENSUS.
        let census = census_on();
        let mut rows: Vec<ClassRow> = Vec::new();
        let saved = if census {
            FX_SAVED_NAMES.lock().map(|n| n.clone()).unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        for (k, ((on, inst), mut out)) in instances.iter().zip(results).enumerate() {
            // Our flame over a fire's own quads (RENDER-01-R36-xlight36-3).
            if out.light_class.flame && !out.draws.is_empty() {
                let root = match &inst.target {
                    Placement::Point(f) => *f,
                    Placement::Figure(a) => a.root,
                };
                let body = profile(inst.object);
                // A fire with no light in the data: one a flame (a gate's torches), not one in
                // their middle.
                if out.light_class.derive {
                    let emission = self.art.emission(&out.draws);
                    out.lights.extend(sf_render::effects::glow::flame_lights(
                        &emission, &body, &root,
                    ));
                    out.light_class.derive = false;
                }
                out.draws.extend(sf_render::effects::glow::flame_draws(
                    &body, &root, inst.key, now, inst.power, inst.alpha,
                ));
            }
            // The fish deposits draw under the water surface (render-r66).
            out.under_water = under_water.contains(&k);
            // No standing-flame pool: round 33 lit the ground under every map fire that ships no
            // light atom (GateTorch: fire billboards only) with a light of its own palette, range
            // 6 (ours, b06e1762). The data gives those fires no light, and the engine stamps only
            // the light draws it is handed (0x007B4FA0 -> 0x008A8430); render-r64 took it out.
            let debug = FX_DEBUG.get_or_init(|| std::env::var_os("OPENFORCE_FX_DEBUG").is_some());
            if *debug {
                // The per-instance diagnostic line, stderr only (the r63 file writer
                // `OPENFORCE_FX_LOG` is out: a debug logger of our own on a normal path).
                eprintln!(
                    "fx: object {} on {:?} t {:.2} ({:.2}..{:.2}) draws {} first {:?} lights {:?}",
                    inst.object,
                    on,
                    now,
                    inst.begin,
                    inst.end,
                    out.draws.len(),
                    out.draws.first(),
                    out.lights
                        .iter()
                        .map(|l| (l.pos, l.range, l.colour))
                        .collect::<Vec<_>>()
                );
            }
            // The classification census (OPENFORCE_FX_CENSUS, a tool of the audit): what this
            // instance is, how Extreme classes it and what light it gives.
            if census {
                let emission = self.art.emission(&out.draws);
                let at = out.light_class.anchor.unwrap_or(emission.centre);
                let derived = extreme
                    .then(|| {
                        sf_render::effects::glow::derived_light(&emission, &out.light_class, at)
                    })
                    .flatten()
                    .map(|l| l.range);
                let anchor = match &inst.target {
                    Placement::Point(f) => f.pos,
                    Placement::Figure(a) => a.root.pos,
                };
                rows.push(ClassRow {
                    name: saved
                        .get(&inst.object)
                        .cloned()
                        .unwrap_or_else(|| format!("#{}", inst.object)),
                    cell: [
                        (anchor[0] / CELL_SIZE).floor() as i32,
                        (anchor[1] / CELL_SIZE).floor() as i32,
                    ],
                    fixed: out.light_class.fixed,
                    data: out.lights.len(),
                    derived,
                    power: emission.power(),
                    target: match inst.target {
                        Placement::Point(_) => "point",
                        Placement::Figure(_) => "figure",
                    },
                    source: inst.source.is_some(),
                    window: inst.end > inst.begin,
                    spell: out.light_class.spell,
                    world: out.world_light,
                    figure: figure_own.contains(&k),
                    fire: out.light_class.fire,
                    flame: out.light_class.flame,
                    haze: out.light_class.haze,
                });
            }
            emitted.push(out);
        }
        if census {
            if let Ok(mut last) = LAST_FX_CLASSES.lock() {
                *last = rows;
            }
        }
        // The decals lie on the drawn ground (EFFECT-02-17).
        let ground = |x: f32, z: f32| sf_render::objects::grid_height_at(input.heights, x, z);
        let batch = EffectBatch::build_on(
            &self.art,
            &emitted,
            input.camera,
            input.aspect,
            Some(&ground),
        );
        if fx_probe {
            let lift = instances
                .iter()
                .filter_map(|(_, i)| match &i.source {
                    Some(Placement::Figure(a)) if a.shoot.is_some() => {
                        Some(a.bone_world(sf_render::effects::BONE_SHOOT)[2] - a.root.pos[2])
                    }
                    _ => None,
                })
                .fold(0.0, f32::max);
            if let Ok(mut l) = LAST_TOWER_SHOT_LIFT.lock() {
                *l = lift;
            }
            if let Ok(mut l) = LAST_ORB_LIFT.lock() {
                *l = orb_lift;
            }
            if let Ok(mut marks) = LAST_TALK_MARKS.lock() {
                talk_marks.sort_by_key(|m| m.slot);
                *marks = talk_marks;
            }
        }
        LAST_FX_INSTANCES.store(instances.len(), std::sync::atomic::Ordering::Relaxed);
        LAST_FX_RUNS.store(batch.runs.len(), std::sync::atomic::Ordering::Relaxed);
        LAST_FX_VERTICES.store(batch.vertices.len(), std::sync::atomic::Ordering::Relaxed);
        if fx_probe {
            if let Ok(mut lights) = LAST_FX_LIGHTS.lock() {
                lights.clear();
                lights.extend(
                    batch
                        .lights
                        .iter()
                        .map(|l| (l.pos, l.range, l.colour, l.draws)),
                );
            }
        }
        if fx_probe {
            if let Ok(mut rows) = LAST_FX_LOOT.lock() {
                *rows = loot_rows;
            }
        }
        crate::perf_probe::lap("effects_batch");
        // The probe's `render.effects.figures`: every figure a tint reached or that carries
        // effects of its own, with the alpha the figure gives them (EFFECT-02-14).
        if fx_probe {
            let mut figures: BTreeMap<u16, FigureFx> = BTreeMap::new();
            for (slot, tint) in &tints {
                figures.insert(
                    *slot,
                    FigureFx {
                        slot: *slot,
                        alpha: figure_alpha(Some(*tint)),
                        own: 0,
                        drawn: 0,
                        aura: None,
                    },
                );
            }
            for (k, ((on, _), out)) in instances.iter().zip(&emitted).enumerate() {
                if !figure_own.contains(&k) {
                    continue;
                }
                let Some(slot) = on else { continue };
                let row = figures.entry(*slot).or_insert(FigureFx {
                    slot: *slot,
                    alpha: 1.0,
                    own: 0,
                    drawn: 0,
                    aura: None,
                });
                row.own += 1;
                if !out.draws.is_empty() || !out.lights.is_empty() {
                    row.drawn += 1;
                }
            }
            // Each figure's floor ring: the row its job task or unit took ([`aura_row`]) and the
            // scale the ring is drawn at, read off the evaluated ring (0.45 / 0.9).
            for (index, slot, number) in &auras {
                let Some(scale) = emitted.get(*index).and_then(ring_scale) else {
                    continue;
                };
                let row = figures.entry(*slot).or_insert(FigureFx {
                    slot: *slot,
                    alpha: 1.0,
                    own: 0,
                    drawn: 0,
                    aura: None,
                });
                row.aura = Some(AuraFx {
                    row: *number,
                    scale,
                });
            }
            if let Ok(mut rows) = LAST_FX_FIGURES.lock() {
                rows.clear();
                rows.extend(figures.into_values());
            }
        }
        let mut fades = Vec::new();
        let mut hidden = Vec::new();
        for (slot, tint) in tints {
            let alpha = figure_alpha(Some(tint));
            let coloured = tint[..3].iter().any(|c| *c < 0.97);
            if alpha <= 0.0 {
                hidden.push(slot);
            } else if alpha < 0.999 || coloured {
                if let Some(f) = input.figures.iter().find(|f| f.slot == slot) {
                    let rgb = [tint[0], tint[1], tint[2]];
                    fades.push((f.node, sf_render::effects::pack_fade_tint(1.0 - alpha, rgb)));
                }
            }
        }
        let mut sounds = Vec::new();
        for (_, inst) in &instances {
            let at = match &inst.target {
                Placement::Point(f) => f.pos,
                Placement::Figure(a) => a.root.pos,
            };
            self.collect_sounds(inst.object, inst.key, at, 0, &mut sounds);
        }
        FrameEffects {
            batch,
            fades,
            hidden,
            sounds,
        }
    }

    /// The sound cues an effect object plays (`AddSound`, SOUND-01-16) and those of the objects it
    /// hangs on itself, read off the library only: rendering never writes the sim.
    fn collect_sounds(
        &self,
        object: usize,
        key: u32,
        at: [f32; 3],
        depth: u32,
        out: &mut Vec<FrameSound>,
    ) {
        for cue in self.lib.object_sounds(object) {
            out.push(FrameSound {
                key,
                cue: cue.name.to_string(),
                looped: cue.looped,
                at,
            });
        }
        if depth >= 3 {
            return;
        }
        if let Some(obj) = self.lib.objects.get(object) {
            for element in &obj.elements {
                if let sf_render::effects::library::Element::Sub(sub) = element {
                    self.collect_sounds(*sub, key, at, depth + 1, out);
                }
            }
        }
    }

    fn anchor(&self, input: &FrameInput<'_>, slot: u16) -> Option<Anchor> {
        let view = input.figures.iter().find(|f| f.slot == slot)?;
        let root = Frame::turned(view.at, view.turn);
        let shoot = tower_shoot_point(input, slot);
        let Some(model) = view.model else {
            let mut anchor = Anchor::standing(root, 2.0);
            anchor.shoot = shoot;
            return Some(anchor);
        };
        let (movie, time) = view
            .clip
            .map_or((None, 0.0), |(k, t)| (Some((k, view.variant)), t));
        let points = model.bone_points_variant(movie, time, &BONE_LOOKUPS);
        let mut anchor = Anchor::standing(root, model.height() * model.scale());
        // The corpse's rest transform (roll and slide) is applied to the bones the same way the
        // scene lays it on the drawn mesh, so a bone hangs on the body as drawn (FIG-JOB-14). The
        // roll's axis is the drawn bearing, which `view.turn` carries as the mesh turn.
        let yaw = view.turn + sf_render::figure_model::MESH_FORWARD_YAW;
        for (b, p) in anchor.bones.iter_mut().zip(points) {
            *b = p.map(|p| sf_render::rest_point(p, yaw, view.rest));
        }
        anchor.size = model.size().max(0.1);
        anchor.shoot = shoot;
        // The bones the effect data names by text (the titan's `tail02`, the fire angel's
        // `wing_*`): resolved in this figure's skeleton only for a figure that carries such an
        // effect of its own - the per-frame anchor of every other figure stays as cheap as before.
        let names = self.lib.skeleton_bone_names();
        let carries = !names.is_empty()
            && input
                .world
                .figure(slot)
                .is_some_and(|f| !figure_attachments(&self.lib, f).is_empty());
        if carries {
            let wanted: Vec<BoneLookup<'_>> =
                names.iter().map(|n| BoneLookup::Name(n.as_str())).collect();
            anchor.named = model
                .bone_points_variant(movie, time, &wanted)
                .into_iter()
                .map(|p| p.map(|p| sf_render::rest_point(p, yaw, view.rest)))
                .collect();
        }
        Some(anchor)
    }
}

/// Where a record's effect hangs on a building (EFFECT-02-10): the bone its effect object names
/// by text, in the building's drawn frame. `Shoot` is the only name the shipped gameplay scripts
/// write and the only towers' skeletons carry it (RENDER-02-17); the bone's position comes from
/// the building's `.bor` (`building_effects::Bones::shoot`). `None` when no building stands on
/// the cell or its skeleton lacks the bone - the engine's miss path (0x0086E050 kind 2 ->
/// 0x0089DE40 -> 0x008BEE80, whose 0x007D9510 lookup fails) puts the node's origin, i.e. the
/// cell's ground, which the caller keeps.
fn building_bone_placement(input: &FrameInput<'_>, cell: Cell, bone: u8) -> Option<Placement> {
    if bone != sf_render::effects::BONE_SHOOT {
        return None;
    }
    // The record names the building by its anchor cell (0x006DC880 keeps the building's own x/y
    // and no building id), so the standing building on that cell is the one the orb hangs on.
    let record = input.world.rts.records.values().find(|r| r.cell == cell)?;
    let at = input
        .building_bones?
        .get(&record.kind)?
        .shoot
        .first()
        .copied()?;
    let base = sf_render::building_effects::building_frame(
        input.world,
        record.kind,
        record.cell,
        record.angle,
    );
    let frame = sf_render::building_effects::bone_frame(base, at);
    frame
        .pos
        .iter()
        .all(|v| v.is_finite())
        .then_some(Placement::Point(frame))
}

/// Where a tower's shots leave from (RENDER-02-17): the `Shoot` bone of the tower its shooter
/// belongs to (flag `TOWER`, the figure's building), in the world. The shot cues name it with
/// `bonesource="Shoot"` and the engine finds the name only in the towers' skeletons (0x008B6930);
/// `None` for any other figure, a tower without the bone, or a scene without the bones.
fn tower_shoot_point(input: &FrameInput<'_>, slot: u16) -> Option<[f32; 3]> {
    let figure = input.world.figure(slot)?;
    if !figure.has_flag(figure_flags::TOWER) {
        return None;
    }
    let record = input.world.rts.records.get(&figure.building)?;
    let bone = input
        .building_bones?
        .get(&record.kind)?
        .shoot
        .first()
        .copied()?;
    let base = sf_render::building_effects::building_frame(
        input.world,
        record.kind,
        record.cell,
        record.angle,
    );
    let m = base * bone;
    let at = [m.0[3][0], m.0[3][1], m.0[3][2]];
    at.iter().all(|v| v.is_finite()).then_some(at)
}

/// The frame of a map cell: its centre on the ground, turned by `angle` degrees.
fn cell_frame(heights: &HeightGrid, cell: Cell, angle: u16) -> Frame {
    let (x, y) = (f32::from(cell.x) * CELL_SIZE, f32::from(cell.y) * CELL_SIZE);
    let z = heights.surface_raw(f32::from(cell.x), f32::from(cell.y)) * HEIGHT_UNIT;
    Frame::turned([x, y, z], f32::from(angle).to_radians())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sf_game::effects::{kind, VisualEffect};
    use sf_game::{Figure, JobTable, MapGrid};

    fn cast_by(world: &World, slot: u16, line: u16) -> VisualEffect {
        let _ = world;
        VisualEffect {
            kind: kind::SPELL_CAST,
            line,
            spell: 0,
            slot: 0,
            source: EffectAt::Figure(slot),
            target: EffectAt::Figure(slot),
            start: 0,
            length: 10,
            stopped: None,
        }
    }

    /// auditshell76 (REPORT.md:555): the probe statics are rebuilt only while armed.
    /// A probe reader arms the gate (so a reader in a process without scenario pins
    /// still gets fresh statics from the next frame), and the gate stays off until
    /// then in a plain run.
    #[test]
    fn a_probe_reader_arms_the_probe_gate() {
        FX_PROBE_ARMED.store(false, std::sync::atomic::Ordering::Relaxed);
        let _ = last_frame_lights();
        assert!(
            FX_PROBE_ARMED.load(std::sync::atomic::Ordering::Relaxed),
            "a probe reader did not arm the gate"
        );
        assert!(fx_probe_active(), "the armed gate reads inactive");
    }

    /// render-r66 item 2 (0x008B7A80's fish branch, 0x0088DE60's cell map): a fish deposit
    /// stands at the lake's level, not on the lake bed; a cell no lake covers keeps the map's
    /// default 0. The base anchored the `Fish` effect on the ground (`cell_frame`).
    /// O2-3: an Aria spring's fountain is drawn at the spring's own amount fraction, not always
    /// full: 3000 is 1, 150 is 0.05, and a spring the world no longer holds carries no effect.
    #[test]
    fn an_aria_springs_effect_power_is_its_amount_fraction() {
        let mut w = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let cell = Cell::new(5, 5);
        assert_eq!(deposit_effect_power(&w, cell), None);
        let mut spring = sf_game::rts::objects::ResourceObject::placed(0x500, cell, 0, 3000);
        w.rts.objects.resources.insert(7, spring);
        assert_eq!(deposit_effect_power(&w, cell), Some(1.0));
        spring.amount = 150;
        w.rts.objects.resources.insert(7, spring);
        let low = deposit_effect_power(&w, cell);
        assert!(low.is_some_and(|p| (p - 0.05).abs() < 1e-6), "{low:?}");
    }

    /// O2-11: a scripted gate draws the leaf of its OWN state, whatever a script started once:
    /// no script effect at all -> the closed leaf of a closed gate (a gate drawn open while it
    /// blocks); a live leaf of the right name keeps its start; a closed leaf left over an opened
    /// gate is not drawn - the open leaf is.
    #[test]
    fn a_script_effect_shows_only_on_a_cell_somebody_sees() {
        // RENDER-01-79: unexplored 0 and explored 0x3F hide the record, the rim's 0x40 shows it.
        let level = |c: Cell| match c.x {
            0 => 0u8,
            1 => 0x3F,
            2 => 0x40,
            _ => 0xFF,
        };
        let shown = |x| record_shows(Some(&level), Cell::new(x, 0));
        assert_eq!([0, 1, 2, 3].map(shown), [false, false, true, true]);
        assert!(record_shows(None, Cell::new(0, 0)));
    }

    /// render158 (0x00870440): a `RegisterObjectEffect` effect is part of its object's drawable,
    /// so it stands while an object stands on its cell and goes with it; a bare world without
    /// an object table keeps the map's list.
    #[test]
    fn an_object_effect_goes_with_its_object() {
        let mut w = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let cell = Cell::new(8, 8);
        assert!(
            carrier_stands(&w, cell),
            "a bare world keeps the map's list"
        );
        assert!(w.map_objects.set(cell, 2141, 0, false, false));
        assert!(w.map_objects.set(Cell::new(2, 2), 2141, 0, false, false));
        assert!(carrier_stands(&w, cell));
        let id = w.map_objects.at(cell).map(|o| o.id);
        assert!(id.is_some_and(|id| w.map_objects.remove_row(id).is_some()));
        assert!(!carrier_stands(&w, cell), "the torch goes with its object");
        assert!(carrier_stands(&w, Cell::new(2, 2)));
    }

    #[test]
    fn a_gate_draws_the_leaf_of_its_own_state_whatever_the_script_started() {
        let mut w = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let cell = Cell::new(8, 8);
        assert!(w.map_objects.set(cell, 2141, 0, false, false));
        let id = w.map_objects.at(cell).map(|o| o.id);
        assert!(id.is_some_and(|id| w.map_objects.set_script_id(id, 3308)));
        let names: BTreeMap<u16, String> = [
            (2141, "StoneGateLargeClose".to_string()),
            (2162, "StoneGateLargeOpen".to_string()),
        ]
        .into_iter()
        .collect();
        // The script's effect is gone (a drop, a load, a long session): the leaf is still drawn.
        let plan = gate_leaf_plan(&w, None, &names);
        assert_eq!(plan.len(), 1);
        assert_eq!(
            plan.first().map(|g| g.name.as_str()),
            Some("StoneGateLargeClose")
        );
        assert_eq!(plan.first().and_then(|g| g.since), None);
        // A live leaf of the right name keeps its start.
        let mut cut = Cutscene::default();
        let leaf = |name: &str, since| FigureEffect {
            name: name.to_string(),
            number: 1,
            since,
            until: None,
            stopped: None,
        };
        cut.object_effects
            .insert(3308, vec![leaf("StoneGateLargeClose", 42)]);
        let plan = gate_leaf_plan(&w, Some(&cut), &names);
        assert_eq!(plan.first().and_then(|g| g.since), Some(42));
        // The gate opens, the closed leaf is left behind: the open leaf is the picture.
        assert!(w.map_objects.change(cell, 2162, None));
        let plan = gate_leaf_plan(&w, Some(&cut), &names);
        assert_eq!(plan.len(), 1);
        assert_eq!(
            plan.first().map(|g| g.name.as_str()),
            Some("StoneGateLargeOpen")
        );
        assert_eq!(plan.first().and_then(|g| g.since), None);
        // An object that is no gate, or has no script, draws none.
        assert!(gate_leaf_plan(&w, None, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn a_fish_deposit_stands_at_its_lakes_level() {
        let mut grid = MapGrid::flat(16);
        let water = sf_game::map::cell_flags::WATER;
        for c in [Cell::new(5, 5), Cell::new(6, 5), Cell::new(6, 6)] {
            assert!(grid.set_dynamic(c, water, 0, 0));
        }
        let w = World::new(grid, JobTable::from_millis(&[]));
        let ground = w.grid.height(Cell::new(6, 6));
        let source = sf_map::RegionSeed {
            w0: 5,
            w1: 5,
            w2: 150,
            b0: 0,
        };
        let levels = water_levels(&w, &[source]);
        let level = f32::from(ground + 150) * HEIGHT_UNIT;
        assert_eq!(levels.len(), 3, "{levels:?}");
        assert!((fish_anchor_height(&levels, Cell::new(6, 6)) - level).abs() < 1e-5);
        assert_eq!(fish_anchor_height(&levels, Cell::new(9, 9)), 0.0);
        assert!(FISH_KINDS.contains(&0x700) && FISH_KINDS.contains(&0x77F));
        assert!(!FISH_KINDS.contains(&0x780) && !FISH_KINDS.contains(&0x6FF));
    }

    #[test]
    fn a_tower_shooter_shows_no_cast_cue_and_others_do() {
        let mut w = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        w.insert(
            1,
            Figure {
                flags: figure_flags::TOWER,
                ..Figure::default()
            },
        );
        w.insert(2, Figure::default());
        // The arrow tower's line (143): the shooter's cast is skipped, a unit's is not.
        assert!(is_tower_cast(&w, &cast_by(&w, 1, 143)));
        assert!(!is_tower_cast(&w, &cast_by(&w, 2, 143)));
        // Only the cast cue: the arrow's own hit on the target still shows.
        let mut hit = cast_by(&w, 1, 143);
        hit.kind = kind::SPELL_HIT_TARGET;
        assert!(!is_tower_cast(&w, &hit));
    }

    /// One figure-owned instance's picture: a billboard and a mesh of its own object, and the
    /// world light its halo draws (the ground-stamp band in the light's colour alpha).
    fn own_effect() -> Emitted<'static> {
        use sf_render::effects::eval::{Draw, LightDraw, POOL_LIGHT};
        Emitted {
            draws: vec![
                Draw::Billboard {
                    centre: [1.0, 2.0, 3.0],
                    width: 1.0,
                    height: 1.0,
                    colour: [0.8, 0.6, 0.4, 1.0],
                    mesh: "lens",
                    heading: 0.0,
                },
                Draw::Mesh {
                    frame: Frame::IDENTITY,
                    colour: [0.2, 0.4, 0.6, 0.5],
                    mesh: "dm_hypno",
                },
            ],
            lights: vec![LightDraw {
                pos: [1.0, 2.0, 0.5],
                range: 4.0,
                colour: [0.9, 0.3, 0.1, POOL_LIGHT],
            }],
            ..Emitted::default()
        }
    }

    /// EFFECT-02-14 (vt7 0x008AC1A0, vt14 0x008AAF50): the figure draw plays a figure's attached,
    /// worn and talk-mark effects with the figure's own alpha, so the hero's floor ring fades in
    /// with the summoned hero instead of standing at full strength on a transparent figure.
    #[test]
    fn an_attached_effect_takes_its_figures_fade() {
        // The tint product `tints` accumulates for a figure halfway through its appearance.
        let alpha = figure_alpha(Some([1.0, 1.0, 1.0, 0.5]));
        assert!((alpha - 0.5).abs() < 1e-6, "{alpha}");
        let mut out = own_effect();
        follow_figure(&mut out, alpha);
        use sf_render::effects::eval::{Draw, POOL_LIGHT};
        assert_eq!(out.draws.len(), 2);
        let colour_of = |draw: &Draw<'_>| match draw {
            Draw::Billboard { colour, .. }
            | Draw::Mesh { colour, .. }
            | Draw::Decal { colour, .. } => *colour,
        };
        let first = out.draws.first().map(colour_of);
        let second = out.draws.get(1).map(colour_of);
        // The billboard's own alpha 1 halves; the mesh's own 0.5 halves again.
        assert!(
            first.is_some_and(|c| (c[3] - 0.5).abs() < 1e-6),
            "{first:?}"
        );
        assert!(
            second.is_some_and(|c| (c[3] - 0.25).abs() < 1e-6),
            "{second:?}"
        );
        // The colours themselves are the effect's own.
        assert!(
            first.is_some_and(|c| (c[0] - 0.8).abs() < 1e-6),
            "{first:?}"
        );
        // A light's colour alpha is its ground-stamp band, not a fade: the rgb rides the figure.
        let light = out.lights.first().copied();
        assert!(
            light.is_some_and(|l| (l.colour[0] - 0.45).abs() < 1e-6
                && (l.colour[1] - 0.15).abs() < 1e-6
                && l.colour[3] == POOL_LIGHT),
            "{light:?}"
        );
        // An opaque figure keeps its effects exactly as they are.
        let mut opaque = own_effect();
        follow_figure(&mut opaque, figure_alpha(Some([1.0, 1.0, 1.0, 1.0])));
        assert_eq!(opaque, own_effect());
    }

    /// EFFECT-02-14: `SimpleInvis` (a `TargetColor` of 0) hides the figure, and none of its own
    /// effects may be left standing without it. The same product the node's hiding reads decides
    /// it, so the picture and the effects can never disagree.
    #[test]
    fn a_hidden_figure_draws_none_of_its_effects() {
        assert_eq!(figure_alpha(Some([1.0, 1.0, 1.0, 0.0])), 0.0);
        let mut out = own_effect();
        assert!(!out.draws.is_empty() && !out.lights.is_empty());
        follow_figure(&mut out, figure_alpha(Some([1.0, 1.0, 1.0, 0.0])));
        assert!(out.draws.is_empty(), "{:?}", out.draws);
        assert!(out.lights.is_empty(), "{:?}", out.lights);
        assert!(out.world_halos.is_empty());
        // A tint just above the hiding threshold still draws, faintly.
        let faint = figure_alpha(Some([1.0, 1.0, 1.0, 0.01]));
        assert!(faint > 0.0 && faint < 0.02, "{faint}");
        let mut out = own_effect();
        follow_figure(&mut out, faint);
        assert_eq!(out.draws.len(), 2);
        assert_eq!(out.lights.len(), 1);
    }

    /// EFFECT-02-14: `Aura2` is three rows and the figure draw's tail (0x008AAF50) takes one by
    /// the figure's job task byte (0x006C4DD0). The RTS hero - task 9, the pass's first branch
    /// (0x008ABA56) - takes test effect 2013, which `object_effect_register.lua` 532 registers as
    /// the `Aura2` ring (a `fadein` floor decal at `Scale{min=0.45}`, the owner's colour).
    #[test]
    fn a_hero_takes_the_aura2_row_2013() {
        let mut hero = Figure {
            job: sf_game::JobRecord {
                task: sf_game::heroes::KIND_HERO,
                ..Default::default()
            },
            ..Figure::default()
        };
        assert_eq!(aura_row(&hero), Some(2013));
        // The task decides before the unit: a hero in a titan's body keeps the hero's row.
        hero.unit_id = 0x417;
        assert_eq!(aura_row(&hero), Some(2013));
        // A plain unit has no ring.
        hero.unit_id = 0x4E8;
        hero.job.task = sf_game::figure::KIND_UNIT;
        assert_eq!(aura_row(&hero), None);
    }

    /// The avatar is task 10 (`KIND_AVATAR`): vt14's second branch (0x008ABAC0) pushes test
    /// effect 2017, which `object_effect_register.lua` 536 registers with the **same** `Aura2`
    /// object as the hero's 2013. The avatar therefore draws the hero's floor ring (0.45, the
    /// owner's colour), and before this lane it drew none at all.
    #[test]
    fn the_avatar_takes_the_aura2_row_2017() {
        let mut avatar = Figure {
            job: sf_game::JobRecord {
                task: sf_game::figure::KIND_AVATAR,
                ..Default::default()
            },
            ..Figure::default()
        };
        assert_eq!(aura_row(&avatar), Some(2017));
        // The titan unit check is the branch's else: a titan's body with the avatar's task 10
        // takes the avatar's row, not `Aura2Titan`.
        avatar.unit_id = 0x8ED;
        assert_eq!(aura_row(&avatar), Some(2017));
        // The avatar's body outside the titan set is the ordinary case.
        avatar.unit_id = 0x4E8;
        assert_eq!(aura_row(&avatar), Some(2017));
    }

    /// A figure of neither task whose unit id is of the titan family (0x008ABAF2 through
    /// 0x006B3590) takes test effect 2016 `Aura2Titan`: the same `fadein` floor ring at
    /// `Scale{min=0.9}` - twice the hero's - in the owner's colour. The twelve ids are 0x417,
    /// 0x437, 0x44A..=0x44D and 0x8E9..=0x8EE; **0x449 is no titan** (the compare is
    /// `0x449 < id`).
    #[test]
    fn a_titan_takes_the_aura2titan_row_2016() {
        let mut titan = Figure {
            job: sf_game::JobRecord {
                task: sf_game::figure::KIND_UNIT,
                ..Default::default()
            },
            ..Figure::default()
        };
        for unit in [
            0x417u16, 0x437, 0x44A, 0x44B, 0x44C, 0x44D, 0x8E9, 0x8EA, 0x8EB, 0x8EC, 0x8ED, 0x8EE,
        ] {
            titan.unit_id = unit;
            assert_eq!(aura_row(&titan), Some(2016), "unit {unit:04X} is a titan");
        }
        for unit in [0x449u16, 0x448, 0x44E, 0x8E8, 0x8EF, 0x4E8] {
            titan.unit_id = unit;
            assert_eq!(aura_row(&titan), None, "unit {unit:04X} is no titan");
        }
    }
}
