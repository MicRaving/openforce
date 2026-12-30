// SPDX-License-Identifier: GPL-3.0-or-later
//! The effect library: the shipped effect scripts run against a recording drawing library
//! (EFFECT-01-01, EFFECT-01-02).
//!
//! The engine builds its effects at start-up from `object/object_effect_*.lua` (run by
//! `DrwLibraryInit.lua` in a fixed order). The scripts describe each effect as a tree of
//! *effect objects*: an object has an optional movie (its particles and their animation), a
//! restriction (how it hangs on its parent: a bone, the world axes, the floor, a flight from a
//! source to a target), and elements (billboards, meshes, decals, sub-objects, lights). An
//! object is registered under `(effect type, line)` in the object library; the game looks an
//! effect up by its type (`kGdEffect*`) and the spell line, or for script effects by
//! `kGdEffectTest` and the number `GetScriptEffectList` gives its name.
//!
//! Here the same scripts run in `sf-lua` against host objects that only record what is built.

use super::consts::ENGINE_CONSTANTS;
use super::movie::{
    axis_angle, Dim, Movie, Play, Shape, Spin, Track, TrackId, TrackKind, Tracks, Trail,
};
use sf_lua::{LuaError, LuaFn, State, Table, Tag, UserData, Value, R};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// An index into [`EffectLibrary::objects`].
pub type ObjectId = usize;
/// An index into [`EffectLibrary::movies`].
pub type MovieId = usize;

/// The effect type the test registry and the script effects use (`kGdEffectTest`).
pub const TEST_EFFECT: u32 = 20;

/// The record kinds the drawing side keys a spell line's cue by (`kGdEffect*`, registered at
/// 0x006905C5): the flight (a fired spell's own cue) and the cast (the casting mark).
pub const SPELL_HIT: u32 = 3;
pub const SPELL_RESOLVE: u32 = 6;
pub const SPELL_CAST: u32 = 1;
/// `kGdEffectSpellHitWorld`: a spell's hit on the ground. Its line-0 default is `AreaHit`
/// (`object_effect_register.lua`), the one hit cue the data gives a light of its own.
pub const SPELL_HIT_WORLD: u32 = 2;
/// `kGdEffectPlayerBind`: the bind of a bindstone (0x006BAFB0 makes it, the register hangs
/// `MonumentBind` on line 0).
pub const PLAYER_BIND: u32 = 26;
/// `kGdEffectMonumentClaimed`: the claim of a monument (0x006B9D30 fires it with no length from
/// the special to itself and keeps its id in the special's slot). The register keys it by the
/// monument's object id (`0x303..=0x309`, `object_effect_register.lua` 114-120) and gives it no
/// line-0 default, so a bindstone's (0x301) draws nothing.
pub const MONUMENT_CLAIMED: u32 = 21;

/// What an effect object draws.
#[derive(Clone, Debug, PartialEq)]
pub enum Element {
    /// A camera-facing mesh (`<name>.msh`), self-lit.
    Billboard(String),
    /// A mesh laid on the ground.
    Decal(String),
    /// A mesh in the particle's frame.
    Mesh(String),
    /// An animated skin (not drawn here).
    Skin(String),
    /// Another object in the particle's frame.
    Sub(ObjectId),
    /// A light (`SetSphericalLight`): its colour and its reach.
    Light(LightElement),
}

/// A spherical light an effect element emits (`CDrwObjectElementLight::SetSphericalLight`,
/// 0x008721C0): `near..far` is its reach in world units, and the two colours are the light's
/// ambient and directed terms (the engine scales them by the frame's own ambient and directed
/// light, 0x00871CD0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightElement {
    pub near: f32,
    pub far: f32,
    pub ambient: [f32; 3],
    pub directed: [f32; 3],
}

impl Default for LightElement {
    fn default() -> Self {
        LightElement {
            near: 0.0,
            far: 4.0,
            ambient: [0.0; 3],
            directed: [1.0; 3],
        }
    }
}

impl Element {
    /// The mesh the element draws, if any.
    pub fn mesh(&self) -> Option<&str> {
        match self {
            Element::Billboard(m) | Element::Decal(m) | Element::Mesh(m) => Some(m),
            _ => None,
        }
    }
}

/// Restriction bits (`kDrwCs*`).
pub mod restriction {
    pub const WORLD: u32 = 1;
    pub const BONE: u32 = 2;
    pub const FLOOR: u32 = 4;
    pub const OBJECT: u32 = 8;
    pub const RESET_ROTATION: u32 = 16;
    pub const AIM: u32 = 32;
    pub const PROJECTILE: u32 = 64;
    pub const SPAN: u32 = 128;
    pub const SWAP: u32 = 256;
    pub const TINT_TARGET: u32 = 512;
}

/// One effect object (`CDrwEffectObject`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EffectObject {
    pub movie: Option<MovieId>,
    /// [`restriction`] bits.
    pub restriction: u32,
    pub radius: f32,
    /// The bone the object hangs on (`kDrwBone*`; 0 = the figure's root).
    pub bone: u8,
    /// The bone a flight starts from on the source figure.
    pub bone_source: u8,
    /// `CastShadow` (0x008A9F50, the +0x54 word): the object is drawn into the sun's shadow
    /// map (0x008AA310; RENDER-01-79). `NewObject` sets it from `shadow=1`.
    pub casts_shadow: bool,
    pub elements: Vec<Element>,
}

/// The cues `script/DrwSound.lua` names and the numbers it gives them: the script tags its
/// `Data` table's keys in sorted order (`DrwSoundId[t[i]] = i`), so a cue's number is the file's
/// own. An effect's `Sound("spell_hit")` looks the name up in that table and gives the number to
/// `AddSound`; [`EffectLibrary::sound_name`] maps it back for the sound pass.
#[derive(Clone, Debug, Default)]
pub struct SoundIds {
    by_name: BTreeMap<String, u32>,
    by_id: BTreeMap<u32, String>,
}

impl SoundIds {
    /// The number of a cue name (the script's `DrwSoundId[name]`).
    pub fn number(&self, name: &str) -> Option<u32> {
        self.by_name.get(name).copied()
    }

    /// A cue's name from its number.
    pub fn name(&self, id: u32) -> Option<&str> {
        self.by_id.get(&id).map(String::as_str)
    }

    /// How many cues the script names.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}

/// One sound an effect plays: a read-only fact the sound pass turns into a played cue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectCue<'a> {
    /// The `DrwSound.lua` cue name.
    pub name: &'a str,
    /// Plays for the effect's whole life (`kDrwPlayLooped`).
    pub looped: bool,
    /// The effect-clock second the cue starts at.
    pub start: f32,
}

/// The per-line palette memo, shareable between threads (appcpu-r61: the library is read by
/// the parallel effect evaluation; a cached palette is the same value whichever thread
/// computed it first).
#[derive(Debug, Default)]
struct PaletteCache(std::sync::RwLock<BTreeMap<u32, [f32; 3]>>);

impl PaletteCache {
    fn get(&self, line: u32) -> Option<[f32; 3]> {
        self.0.read().ok().and_then(|c| c.get(&line).copied())
    }

    fn put(&self, line: u32, pool: [f32; 3]) {
        if let Ok(mut c) = self.0.write() {
            c.insert(line, pool);
        }
    }
}

impl Clone for PaletteCache {
    fn clone(&self) -> Self {
        Self(std::sync::RwLock::new(
            self.0.read().map(|c| c.clone()).unwrap_or_default(),
        ))
    }
}

/// The effects the shipped scripts build.
#[derive(Clone, Debug, Default)]
pub struct EffectLibrary {
    pub tracks: Vec<Track>,
    pub movies: Vec<Movie>,
    pub objects: Vec<EffectObject>,
    /// `script/DrwSound.lua`'s cue names and numbers (SOUND-01-16).
    sound_ids: SoundIds,
    /// `(effect type, line)` -> object (`ObjectLibrary:AddObject`, category effect).
    registry: BTreeMap<(u32, u32), ObjectId>,
    /// A line's cue palette (`line_palette`), computed on demand and kept.
    line_palette_cache: PaletteCache,
    /// `gEffectNames`: an effect's name -> its number in the test registry.
    names: BTreeMap<String, u32>,
    /// `GetScriptEffectList()`: a script effect's name -> its number.
    script_effects: BTreeMap<String, u32>,
    /// `DrwMeshChangeRenderMode`: mesh name (without `.msh`) -> render mode (`RM_*`).
    render_modes: BTreeMap<String, u8>,
    /// `DrwSetPlayerColor(i, r, g, b)` (0x007D3890 -> 0x008ACF00, a table of twelve at
    /// 0x00D7B1C0; `object_effect_init.lua`): the colours a `kDrwDimPlayer` track is tinted by.
    player_colours: BTreeMap<u8, [f32; 3]>,
    /// The bone names the scripts give by text that no `kDrwBone*` row carries, in first-use
    /// order: name `i` is bone code `SKELETON_BONE_BASE + i` ([`Self::skeleton_bone_names`]).
    skeleton_bones: Vec<String>,
    /// `DrwUnitAttachmentsAdd(unit, id)` (0x007D3A90 -> 0x008AC060, the map at 0x00D7B1A4):
    /// the test-registry objects the figure draw plays on every figure of a unit type
    /// (`object_effect_unitattachments.lua`; `DrwUnitAttachmentsClear` 0x007D3B40 empties it).
    unit_attachments: BTreeMap<u16, Vec<ObjectId>>,
    /// The effects `object_equipment_init.lua`'s `AttachEffect` hangs on an equipment object
    /// (`ElementSubObject` on `GetObject(kGtCategoryEquipment, item, gender)`), by item and gender
    /// (0 male, 1 female): a staff's sparks, a blade's flames, drawn in the item's own frame.
    equipment_effects: BTreeMap<(u16, u8), Vec<ObjectId>>,
    /// What the scripts printed and the calls the host did not know.
    pub notes: Vec<String>,
}

/// The weighted colour mix a cue tree's palette probe keeps.
#[derive(Default)]
struct PaletteProbe {
    pool: [f32; 3],
    weight: f32,
}

impl PaletteProbe {
    fn take(self) -> Option<[f32; 3]> {
        (self.weight >= 0.02).then(|| self.pool.map(|v| v / self.weight))
    }
}

impl Tracks for EffectLibrary {
    fn track(&self, id: TrackId) -> Option<&Track> {
        self.tracks.get(id)
    }
}

/// The scripts `DrwLibraryInit.lua` runs for the effects, in its order.
pub const EFFECT_SCRIPTS: [&str; 16] = [
    "object_effect_helper",
    "object_effect_mesh",
    "object_effect_standard",
    "object_effect_cast",
    "object_effect_resolve",
    "object_effect_area",
    "object_effect_aura",
    "object_effect_monument",
    "object_effect_init",
    "object_effect_weapon",
    "object_effect_lakes",
    "object_effect_lantern",
    "object_effect_gates",
    "object_effect_tests",
    "object_effect_register",
    "object_effect_unitattachments",
];

/// The object scripts after the effects whose effect hooks the drawing needs (`DrwLibraryInit.lua`
/// runs them next): `object_equipment_init` hangs the weapon and staff effects on the equipment
/// objects (`AttachEffect`, lights21). `object_building_init`'s own `AttachEffect` rows (the
/// temple's and the soulforger's crystals) are building sub-parts and stay with the building
/// draw.
pub const ATTACHMENT_SCRIPTS: [&str; 1] = ["object_equipment_init"];

impl EffectLibrary {
    /// Run the shipped effect scripts. `read` returns a file of the install by its path
    /// (`object/object_effect_helper.lua`); the chunks are Lua 4.0 bytecode or source.
    pub fn load(read: &dyn Fn(&str) -> Option<Vec<u8>>) -> Result<EffectLibrary, String> {
        let (sound_ids, sound_note) = read_sound_ids(read);
        let host = Rc::new(RefCell::new(EffectLibrary::default()));
        if let Some(note) = sound_note {
            host.borrow_mut().notes.push(note);
        }
        let mut st = State::new();
        sf_lua::install(&mut st);
        install_host(&host, &mut st, read, &sound_ids).map_err(|e| e.message)?;
        for name in EFFECT_SCRIPTS.iter().chain(&ATTACHMENT_SCRIPTS) {
            if let Err(e) = run_script(&mut st, read, name) {
                // The engine asserts each script; a script that fails here is reported and the
                // rest still runs, so one unsupported call costs only its effects.
                host.borrow_mut().notes.push(format!("{name}: {e}"));
            }
        }
        // (render-r65: the composed `BindClaimLight` of r62-r63c is out. A held bindstone shows
        // the data's own `kGdEffectPlayerBind` object, `MonumentBind` - RENDER-02-LIGHTING
        // 10.4, 0x006BAFB0.)
        // The names the test registry and the script effects go by.
        let names = table_pairs(&st.get_global("gEffectNames"))
            .into_iter()
            .filter_map(|(k, v)| Some((lua_string(&k)?, v.as_number()? as u32)))
            .collect();
        let list = st.get_global("GetScriptEffectList");
        let script_effects = if list.is_nil() {
            BTreeMap::new()
        } else {
            match sf_lua::call_value(&mut st, &list, Vec::new()) {
                Ok(out) => out
                    .first()
                    .map(table_pairs)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|(k, v)| Some((lua_string(&k)?, v.as_number()? as u32)))
                    .collect(),
                Err(e) => {
                    host.borrow_mut()
                        .notes
                        .push(format!("GetScriptEffectList: {}", e.message));
                    BTreeMap::new()
                }
            }
        };
        drop(st);
        let mut lib = Rc::try_unwrap(host)
            .map(RefCell::into_inner)
            .unwrap_or_else(|rc| rc.borrow().clone());
        lib.names = names;
        lib.script_effects = script_effects;
        lib.sound_ids = sound_ids;
        // `kGdEffectSummonHero` (9) has no row: no script registers it and the binary holds no
        // "Summon" name to fetch, so its record draws nothing. A summoning shows the monument's
        // `kGdEffectMonumentWorking` row, the record 0x006BEC60 fires for every production
        // (render-r65; the r62 hook that hung the saved `Summon` on (9, 0) was ours).
        Ok(lib)
    }

    /// The cue a `DrwSound.lua` number names (an effect's `AddSound` id), if the script lists it.
    pub fn sound_name(&self, id: u32) -> Option<&str> {
        self.sound_ids.name(id)
    }

    /// The sound cues an effect object plays (`AddSound` on its movie): the cue name and
    /// whether it loops for the effect's life. A cue the script did not name is left out.
    pub fn object_sounds(&self, object: ObjectId) -> Vec<EffectCue<'_>> {
        let Some(movie) = self
            .objects
            .get(object)
            .and_then(|o| o.movie)
            .and_then(|m| self.movies.get(m))
        else {
            return Vec::new();
        };
        movie
            .sounds
            .iter()
            .filter_map(|&t| self.tracks.get(t))
            .filter_map(|t| match t.kind {
                TrackKind::Sound { id } => Some(EffectCue {
                    name: self.sound_ids.name(id)?,
                    looped: t.timing.play == Play::Looped,
                    start: t.timing.start,
                }),
                _ => None,
            })
            .collect()
    }

    /// Whether the object, or an object it draws as a sub-object, plays a movie with a global
    /// trail (`EffectGlobalTrail`, EFFECT-01-14): the caller that keeps the position history
    /// evaluates such an instance where the history is available.
    pub fn object_has_global_trail(&self, object: ObjectId) -> bool {
        self.object_has_global_trail_at(object, 0)
    }

    fn object_has_global_trail_at(&self, object: ObjectId, depth: u32) -> bool {
        const MAX_DEPTH: u32 = 24;
        if depth > MAX_DEPTH {
            return false;
        }
        let Some(o) = self.objects.get(object) else {
            return false;
        };
        if o.movie
            .and_then(|m| self.movies.get(m))
            .is_some_and(|mv| mv.global_trail.is_some() && mv.global_trail_seconds > 0.0)
        {
            return true;
        }
        o.elements.iter().any(|e| match e {
            Element::Sub(sub) => self.object_has_global_trail_at(*sub, depth + 1),
            _ => false,
        })
    }

    /// The numbers `script/DrwSound.lua` gave its cues (`DrwSoundId`).
    pub fn sound_ids(&self) -> &SoundIds {
        &self.sound_ids
    }

    /// The object registered for an effect of `kind` (`kGdEffect*`) on `line`: the line's own,
    /// else the type's default (line 0).
    pub fn lookup(&self, kind: u32, line: u32) -> Option<ObjectId> {
        self.registry
            .get(&(kind, line))
            .or_else(|| self.registry.get(&(kind, 0)))
            .copied()
    }

    /// The object of a script effect's number (`EffectList`, from 1000).
    pub fn script_effect(&self, number: u32) -> Option<ObjectId> {
        self.registry.get(&(TEST_EFFECT, number)).copied()
    }

    /// The object of a script effect's name (`SimpleInvis`).
    pub fn script_effect_named(&self, name: &str) -> Option<ObjectId> {
        self.script_effects
            .get(name)
            .and_then(|n| self.script_effect(*n))
    }

    /// The object saved under `name` (`EffectSave`).
    pub fn named(&self, name: &str) -> Option<ObjectId> {
        self.names
            .get(name)
            .and_then(|n| self.registry.get(&(TEST_EFFECT, *n)))
            .copied()
    }

    /// Every saved effect's object with the name it was saved under (`EffectSave`; a name saved
    /// twice keeps its last object, as the lookup does). An object saved under several names
    /// (`BurnFromFeet_LuaError` and `BurnFromFeet`) keeps the first in sorted order.
    pub fn saved_names(&self) -> BTreeMap<ObjectId, String> {
        let mut out = BTreeMap::new();
        for (name, n) in &self.names {
            if let Some(object) = self.registry.get(&(TEST_EFFECT, *n)) {
                out.entry(*object).or_insert_with(|| name.clone());
            }
        }
        out
    }

    /// The script effect names and their numbers.
    pub fn script_effect_names(&self) -> &BTreeMap<String, u32> {
        &self.script_effects
    }

    /// The bone names the effect data gives by text beyond the `kDrwBone*` rows, in code order
    /// (code `SKELETON_BONE_BASE + i`): what an [`super::Anchor`]'s `named` list is resolved
    /// against in a figure's skeleton.
    pub fn skeleton_bone_names(&self) -> &[String] {
        &self.skeleton_bones
    }

    /// The code of skeleton bone `name` (case-insensitive), numbering it on first use; `None`
    /// once every code below `BONE_SHOOT` is taken.
    fn skeleton_bone_code(&mut self, name: &str) -> Option<u8> {
        let name = name.trim();
        let index = match self
            .skeleton_bones
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))
        {
            Some(i) => i,
            None if self.skeleton_bones.len() < super::eval::SKELETON_BONE_MAX => {
                self.skeleton_bones.push(name.to_string());
                self.skeleton_bones.len() - 1
            }
            None => return None,
        };
        u8::try_from(index)
            .ok()
            .map(|i| super::eval::SKELETON_BONE_BASE + i)
    }

    /// The effects the figure draw (0x008AAF50) plays on every figure of unit type `unit` from
    /// the attachment map `DrwUnitAttachmentsAdd` fills (`object_effect_unitattachments.lua`:
    /// the mighty orc titan's `Titan`, Rohen's eyes).
    pub fn unit_attachments(&self, unit: u16) -> &[ObjectId] {
        self.unit_attachments.get(&unit).map_or(&[], Vec::as_slice)
    }

    /// How many unit types carry attachments.
    pub fn unit_attachment_count(&self) -> usize {
        self.unit_attachments.len()
    }

    /// The effects hung on equipment item `item` (`object_equipment_init.lua`'s `AttachEffect`)
    /// for a `female` wearer's object, in the item's own frame.
    pub fn equipment_effects(&self, item: u16, female: bool) -> &[ObjectId] {
        self.equipment_effects
            .get(&(item, u8::from(female)))
            .map_or(&[], Vec::as_slice)
    }

    /// How many `(item, gender)` objects carry an effect.
    pub fn equipment_effect_count(&self) -> usize {
        self.equipment_effects.len()
    }

    /// How many `(type, line)` keys are registered.
    pub fn registered(&self) -> usize {
        self.registry.len()
    }

    /// The palette of the cue a spell line's drama carries: its flight cue
    /// (`SPELL_HIT_TARGET`, the ball's own embers and sparks), else its resolve cue (the pool
    /// the landing leaves), else its cast cue (the mark's colour); the particle movies' own
    /// colour keys mixed the way a flight's drawn billboards are weighted. This is what an
    /// empty impact cue (a shipped stub that carries no billboard) lights up with — the spell's
    /// own colours, no school rules. Computed once per line, then kept.
    pub fn line_palette(&self, line: u32) -> Option<[f32; 3]> {
        if let Some(pool) = self.line_palette_cache.get(line) {
            return Some(pool);
        }
        let pool = [SPELL_HIT, SPELL_RESOLVE, SPELL_CAST]
            .into_iter()
            .find_map(|kind| self.lookup(kind, line).and_then(|o| self.cue_palette(o)));
        if let Some(pool) = pool {
            self.line_palette_cache.put(line, pool);
        }
        pool
    }

    /// The impact light's template (render-r66, EFFECT-02-04): the default world hit's cue
    /// (`kGdEffectSpellHitWorld` on line 0, the data's `AreaHit`) is the only hit the shipped
    /// scripts give a light - `NewLight(Att1 0, Att2 15)` under a movie that lifts it 1 unit,
    /// ramps its colour to nothing over 1.5 s and shrinks its scale 1 -> 0 over 2 s, wrapped in
    /// the cue's own fade. This is the cue's root; the evaluation walks only its light branch.
    pub fn impact_light_template(&self) -> Option<ObjectId> {
        self.registry
            .get(&(SPELL_HIT_WORLD, 0))
            .copied()
            .filter(|&o| self.tree_has_light(o, 0))
    }

    /// Whether `object`'s element tree holds a light element (bounded depth).
    pub fn tree_has_light(&self, object: ObjectId, depth: u32) -> bool {
        if depth > 8 {
            return false;
        }
        self.objects.get(object).is_some_and(|o| {
            o.elements.iter().any(|e| match e {
                Element::Light(_) => true,
                Element::Sub(s) => self.tree_has_light(*s, depth + 1),
                _ => false,
            })
        })
    }

    /// Whether sub-object `sub` of `parent` is a light's halo - the `Radiosity` helper's shape
    /// (`object_effect_standard.lua`): `parent` holds a light (directly or as a light-only
    /// sub-object, `NewLight`) beside `sub`, and `sub` draws one billboard and nothing else
    /// (`flics.circle` under the movie's scale).
    pub fn is_light_halo(&self, parent: ObjectId, sub: ObjectId) -> bool {
        let lone_billboard = self
            .objects
            .get(sub)
            .is_some_and(|o| matches!(o.elements.as_slice(), [Element::Billboard(_)]));
        if !lone_billboard {
            return false;
        }
        let light_only = |id: ObjectId| {
            self.objects.get(id).is_some_and(|o| {
                !o.elements.is_empty() && o.elements.iter().all(|e| matches!(e, Element::Light(_)))
            })
        };
        self.objects.get(parent).is_some_and(|p| {
            p.elements.iter().any(|e| match e {
                Element::Light(_) => true,
                Element::Sub(s) => *s != sub && light_only(*s),
                _ => false,
            })
        })
    }

    /// The first object of `object`'s tree (itself, then its sub-objects depth first; bounded)
    /// whose restriction has any of `bits` - a cue registered through `EffectSound` is a
    /// wrapper whose sub-object is the saved effect.
    pub fn tree_find_restriction(
        &self,
        object: ObjectId,
        bits: u32,
        depth: u32,
    ) -> Option<ObjectId> {
        if depth > 8 {
            return None;
        }
        let o = self.objects.get(object)?;
        if o.restriction & bits != 0 {
            return Some(object);
        }
        o.elements.iter().find_map(|e| match e {
            Element::Sub(s) => self.tree_find_restriction(*s, bits, depth + 1),
            _ => None,
        })
    }

    /// The palette probe of one cue's whole tree: every sub-object's particle movie's first
    /// colour key, weighted by its particle count times (0.25 + 0.75 saturation) times the
    /// colour's own alpha (0.25 for a colourless part, `er0236` measured).
    pub fn cue_palette(&self, object: ObjectId) -> Option<[f32; 3]> {
        let mut probe = PaletteProbe::default();
        self.tree_palette_walk(object, 0, &mut probe);
        probe.take()
    }

    fn tree_palette_walk(&self, object: ObjectId, depth: u32, probe: &mut PaletteProbe) {
        if depth > 6 {
            return;
        }
        let Some(o) = self.objects.get(object) else {
            return;
        };
        if let Some(m) = o.movie.and_then(|m| self.movies.get(m)) {
            if let Some(track) = m.colour.and_then(|c| self.tracks.get(c)) {
                if let TrackKind::Colour { from, .. } = &track.kind {
                    let sat = from[0].max(from[1]).max(from[2].max(0.0))
                        - from[0].min(from[1]).min(from[2].max(0.0));
                    let w = u32::from(m.particles.max(1)) as f32
                        * (0.25 + 0.75 * sat.clamp(0.0, 1.0))
                        * from[3].max(0.0);
                    for (slot, value) in probe.pool.iter_mut().zip(&from[..3]) {
                        *slot += value.max(0.0) * w;
                    }
                    probe.weight += w;
                }
            }
        }
        for e in &o.elements {
            if let Element::Sub(s) = e {
                self.tree_palette_walk(*s, depth + 1, probe);
            }
        }
    }

    /// Entry `index` of the script's player colour table (`DrwSetPlayerColor`), channels
    /// `0..=1`.
    pub fn player_colour(&self, index: u8) -> Option<[f32; 3]> {
        self.player_colours.get(&index).copied()
    }

    /// The render mode the scripts gave a mesh (`RenderMode`), if any.
    pub fn render_mode(&self, mesh: &str) -> Option<u8> {
        self.render_modes.get(mesh).copied()
    }

    /// Every mesh an element of `object` (and its sub-objects) draws.
    pub fn meshes_of(&self, object: ObjectId) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut stack = vec![object];
        while let Some(o) = stack.pop() {
            if !seen.insert(o) {
                continue;
            }
            let Some(obj) = self.objects.get(o) else {
                continue;
            };
            for e in &obj.elements {
                match e {
                    Element::Sub(s) => stack.push(*s),
                    other => {
                        if let Some(m) = other.mesh() {
                            out.insert(m.to_string());
                        }
                    }
                }
            }
        }
        out
    }
}

pub(crate) fn run_script(
    st: &mut State,
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
    name: &str,
) -> R<()> {
    let path = format!("object/{name}.lua");
    let bytes = read(&path).ok_or_else(|| LuaError::runtime(format!("{path} not found")))?;
    if bytes.starts_with(b"\x1bLua") {
        sf_lua::run_bytecode(st, &path, &bytes)?;
    } else {
        sf_lua::run(st, &path, &bytes)?;
    }
    Ok(())
}

pub(crate) fn lua_string(v: &Value) -> Option<String> {
    v.to_bytes()
        .map(|b| b.iter().map(|&c| char::from(c)).collect())
}

/// `script/DrwSound.lua`'s cue names and their numbers: the script tags its `Data` table's keys
/// `DrwSoundId[name] = i` after sorting them, so running the file gives the engine's own map.
/// The sound side's own calls (reading the sample folders, its `BattleData` registrations) are
/// stubbed: only the tagging matters here, and a failure after it leaves the table made.
fn read_sound_ids(read: &dyn Fn(&str) -> Option<Vec<u8>>) -> (SoundIds, Option<String>) {
    let Some(bytes) = read("script/DrwSound.lua") else {
        return (
            SoundIds::default(),
            Some("script/DrwSound.lua not found".into()),
        );
    };
    let mut st = State::new();
    sf_lua::install(&mut st);
    install_sound_stubs(&mut st);
    // The script's own print lines are not notes of the effect host.
    // The install ships the file as Lua 4.0 bytecode; the unpacked corpus as source.
    let ran = if bytes.starts_with(b"\x1bLua") {
        sf_lua::run_bytecode(&mut st, "script/DrwSound.lua", &bytes)
    } else {
        sf_lua::run(&mut st, "script/DrwSound.lua", &bytes)
    };
    let failure = ran.err().map(|e| format!("script/DrwSound.lua: {e}"));
    let mut ids = SoundIds::default();
    for (k, v) in table_pairs(&st.get_global("DrwSoundId")) {
        let (Some(name), Some(n)) = (lua_string(&k), v.as_number()) else {
            continue;
        };
        let Ok(id) = u32::try_from(n as i64) else {
            continue;
        };
        ids.by_name.insert(name.clone(), id);
        ids.by_id.insert(id, name);
    }
    (ids, failure)
}

/// The host calls `DrwSound.lua` makes on the sound side when the effect library is not the
/// caller (`ObjectLibrary` is nil): the sample folders, its sorted key list and the helpers the
/// script's own `tool_lua.lua` normally gives it. None of them feeds the cue table.
fn install_sound_stubs(st: &mut State) {
    st.set_global(
        "tkeys",
        native("tkeys", |_, args| {
            let keys: Vec<Value> = args
                .first()
                .and_then(Value::as_table)
                .map(|t| t.borrow().pairs().into_iter().map(|(k, _)| k).collect())
                .unwrap_or_default();
            let out = Table::shared();
            for (i, k) in keys.into_iter().enumerate() {
                out.borrow_mut().raw_set(Value::Number((i + 1) as f64), k)?;
            }
            Ok(vec![Value::Table(out)])
        }),
    );
    for name in [
        "dir_readdirectory",
        "strsplit",
        "list_concat",
        "list_converttoset",
    ] {
        st.set_global(
            name,
            native(name, |_, _| Ok(vec![Value::Table(Table::shared())])),
        );
    }
    // An absent file reads as an empty text: the script runs `gsub` over the result.
    st.set_global(
        "readfile",
        native("readfile", |_, _| Ok(vec![Value::str("")])),
    );
    st.set_global("Find", native("Find", |_, _| Ok(vec![Value::Nil])));
    // The v1.66 file asks the mod host (`UtlMod:GetInstalledModCount()` and `..Directory(i)`)
    // which mods add sound assets: none here, so the count is 0 and every directory is "".
    let utl_mod = Table::shared();
    let count = native("GetInstalledModCount", |_, _| Ok(vec![Value::num(0.0)]));
    let directory = native("GetInstalledModDirectory", |_, _| Ok(vec![Value::str("")]));
    for (name, f) in [
        ("GetInstalledModCount", count),
        ("GetInstalledModDirectory", directory),
    ] {
        // A fresh table takes any key.
        let _ = utl_mod.borrow_mut().raw_set(Value::str(name), f);
    }
    st.set_global("UtlMod", Value::Table(utl_mod));
}

/// The `DrwSoundId` table the effect scripts look a `Sound("name")` up in.
fn sound_id_table(ids: &SoundIds) -> R<Value> {
    let t = Table::shared();
    for (name, id) in &ids.by_name {
        t.borrow_mut()
            .raw_set(Value::str(name.as_str()), Value::num(f64::from(*id)))?;
    }
    Ok(Value::Table(t))
}

fn table_pairs(v: &Value) -> Vec<(Value, Value)> {
    v.as_table().map(|t| t.borrow().pairs()).unwrap_or_default()
}

// ---- the host ---------------------------------------------------------------------------

/// The tag the host's objects carry.
const HANDLE_TAG: Tag = 41;

/// What a host object stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Handle {
    Movie(MovieId),
    Track(TrackId),
    Object(ObjectId),
    /// An element of an object (its light settings are kept).
    Element(ObjectId, usize),
    Library,
    Colour([f32; 4]),
    /// An equipment object (`kGtCategoryEquipment`): its item and gender (0 male, 1 female).
    Equipment(u16, u8),
}

/// `kGtCategoryEquipment` (registered at 0x00782521: the double at 0x00BC7228 is 6.0).
const CATEGORY_EQUIPMENT: f64 = 6.0;

type Shared = Rc<RefCell<EffectLibrary>>;

/// A host function's body.
type HostFn = dyn Fn(&mut State, &[Value]) -> R<Vec<Value>>;
/// Reads a file of the install by its path.
type FileReader = dyn Fn(&str) -> Option<Vec<u8>>;

struct Native {
    name: String,
    body: Box<HostFn>,
}

impl LuaFn for Native {
    fn call(&self, st: &mut State, args: &[Value]) -> R<Vec<Value>> {
        (self.body)(st, args)
    }

    fn describe(&self) -> String {
        format!("function `{}'", self.name)
    }
}

pub(crate) fn native(
    name: &str,
    body: impl Fn(&mut State, &[Value]) -> R<Vec<Value>> + 'static,
) -> Value {
    Value::Function(Rc::new(Native {
        name: name.to_string(),
        body: Box::new(body),
    }))
}

fn handle(h: Handle) -> Value {
    Value::UserData(UserData::new(HANDLE_TAG, h))
}

fn handle_of(v: Option<&Value>) -> Option<Handle> {
    match v {
        Some(Value::UserData(u)) => u.downcast_ref::<Handle>().copied(),
        _ => None,
    }
}

fn num(args: &[Value], i: usize) -> Option<f64> {
    args.get(i).and_then(Value::as_number)
}

fn numf(args: &[Value], i: usize, default: f32) -> f32 {
    num(args, i).map_or(default, |n| n as f32)
}

pub(crate) fn table_of(entries: Vec<(&str, Value)>) -> R<Value> {
    let t = Table::shared();
    for (k, v) in entries {
        t.borrow_mut().raw_set(Value::str(k), v)?;
    }
    Ok(Value::Table(t))
}

fn install_host(
    sh: &Shared,
    st: &mut State,
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
    sound_ids: &SoundIds,
) -> R<()> {
    for (name, value) in ENGINE_CONSTANTS {
        st.set_global(name, Value::num(*value));
    }
    // `obj:Method(...)` on a host object.
    let methods = Rc::clone(sh);
    let index = native("gettable", move |_, args| {
        let (Some(h), Some(name)) = (handle_of(args.first()), args.get(1).and_then(lua_string))
        else {
            return Ok(vec![Value::Nil]);
        };
        let sh = Rc::clone(&methods);
        let label = name.clone();
        Ok(vec![native(&name, move |_, args| {
            let rest = args.get(1..).unwrap_or(&[]);
            method(&sh, h, &label, rest)
        })])
    });
    st.tag_methods(HANDLE_TAG)
        .borrow_mut()
        .raw_set(Value::str("gettable"), index)?;

    let movies = Rc::clone(sh);
    st.set_global(
        "CDrwParticleMovie",
        table_of(vec![(
            "new",
            native("CDrwParticleMovie:new", move |_, _| {
                let mut lib = movies.borrow_mut();
                lib.movies.push(Movie {
                    particles: 1,
                    ..Movie::default()
                });
                Ok(vec![handle(Handle::Movie(lib.movies.len() - 1))])
            }),
        )])?,
    );
    st.set_global(
        "VEC_Color_RGBA_F32",
        table_of(vec![(
            "new",
            native("VEC_Color_RGBA_F32:new", |_, args| {
                // `Class:new(r, g, b, a)` passes the class table first.
                let skip = usize::from(matches!(args.first(), Some(Value::Table(_))));
                let c = [
                    numf(args, skip, 1.0),
                    numf(args, skip + 1, 1.0),
                    numf(args, skip + 2, 1.0),
                    numf(args, skip + 3, 1.0),
                ];
                Ok(vec![handle(Handle::Colour(c))])
            }),
        )])?,
    );
    st.set_global(
        "tolua",
        table_of(vec![(
            "cast",
            native("tolua.cast", |_, args| {
                Ok(vec![args.first().cloned().unwrap_or(Value::Nil)])
            }),
        )])?,
    );
    st.set_global("ObjectLibrary", handle(Handle::Library));
    st.set_global("DrwSoundId", sound_id_table(sound_ids)?);
    let modes = Rc::clone(sh);
    st.set_global(
        "DrwMeshChangeRenderMode",
        native("DrwMeshChangeRenderMode", move |_, args| {
            if let (Some(name), Some(mode)) = (args.first().and_then(lua_string), num(args, 1)) {
                let stem = name.strip_suffix(".msh").unwrap_or(&name).to_string();
                modes
                    .borrow_mut()
                    .render_modes
                    .insert(stem, mode.clamp(0.0, 255.0) as u8);
            }
            Ok(Vec::new())
        }),
    );
    // `DrwUnitAttachmentsAdd(unit, id)` (0x007D3A90 -> 0x008AC060): the unit type's figures
    // play test-registry effect `id` (registered just before by `AttachUnitEffect`).
    let attach = Rc::clone(sh);
    st.set_global(
        "DrwUnitAttachmentsAdd",
        native("DrwUnitAttachmentsAdd", move |_, args| {
            if let (Some(unit), Some(id)) = (num(args, 0), num(args, 1)) {
                let mut lib = attach.borrow_mut();
                let key = (TEST_EFFECT, id.max(0.0) as u32);
                if let Some(object) = lib.registry.get(&key).copied() {
                    lib.unit_attachments
                        .entry(unit.clamp(0.0, f64::from(u16::MAX)) as u16)
                        .or_default()
                        .push(object);
                }
            }
            Ok(Vec::new())
        }),
    );
    // `DrwUnitAttachmentsClear()` (0x007D3B40 -> 0x008AC090): the map emptied.
    let clear = Rc::clone(sh);
    st.set_global(
        "DrwUnitAttachmentsClear",
        native("DrwUnitAttachmentsClear", move |_, _| {
            clear.borrow_mut().unit_attachments.clear();
            Ok(Vec::new())
        }),
    );
    let players = Rc::clone(sh);
    st.set_global(
        "DrwSetPlayerColor",
        native("DrwSetPlayerColor", move |_, args| {
            // The engine keeps entries 0..12 only (0x008ACF00).
            if let Some(i) = num(args, 0).filter(|i| (0.0..12.0).contains(i)) {
                players
                    .borrow_mut()
                    .player_colours
                    .insert(i as u8, [1, 2, 3].map(|k| numf(args, k, 0.0)));
            }
            Ok(Vec::new())
        }),
    );
    // Calls that only steer the editor or the sound.
    for name in [
        "DrwSetTestJob",
        "DrwSetEffectPower",
        "ReloadEffects",
        "_ALERT",
    ] {
        st.set_global(name, native(name, |_, _| Ok(Vec::new())));
    }
    // Animations and the unit attachments' meshes are not built here.
    for name in ["FindAnim", "FindMesh"] {
        st.set_global(name, native(name, |_, _| Ok(vec![Value::Nil])));
    }
    // `doscript("object_scripteffects")`: another object script.
    let files: Rc<FileReader> = {
        let cached: BTreeMap<String, Vec<u8>> = ["object_scripteffects", "object_effect_test2"]
            .into_iter()
            .filter_map(|n| {
                let path = format!("object/{n}.lua");
                read(&path).map(|b| (path, b))
            })
            .collect();
        Rc::new(move |p: &str| cached.get(p).cloned())
    };
    st.set_global(
        "doscript",
        native("doscript", move |st, args| {
            let Some(name) = args.first().and_then(lua_string) else {
                return Ok(vec![Value::Nil]);
            };
            // The data tables (`sql_item`, `sql_race`) `object_equipment_init.lua` walks to
            // register the item meshes: the meshes are the figure model's own, so the walk is
            // given empty tables and only the script's `AttachEffect` lines take effect.
            if name.starts_with("sql_") {
                return Ok(vec![Value::Table(Table::shared())]);
            }
            let path = format!("object/{name}.lua");
            let Some(bytes) = files(&path) else {
                return Ok(vec![Value::Nil]);
            };
            let ran = if bytes.starts_with(b"\x1bLua") {
                sf_lua::run_bytecode(st, &path, &bytes)
            } else {
                sf_lua::run(st, &path, &bytes)
            };
            ran.map(|_| vec![Value::num(1.0)])
        }),
    );
    Ok(())
}

/// A host object's method.
fn method(sh: &Shared, h: Handle, name: &str, args: &[Value]) -> R<Vec<Value>> {
    let mut lib = sh.borrow_mut();
    let out = match h {
        Handle::Movie(m) => movie_method(&mut lib, m, name, args),
        Handle::Track(t) => {
            track_method(&mut lib, t, name, args);
            None
        }
        Handle::Object(o) => object_method(&mut lib, o, name, args),
        Handle::Library => library_method(&mut lib, name, args),
        Handle::Element(o, i) => element_method(&mut lib, o, i, name, args),
        Handle::Equipment(item, gender) => equipment_method(&mut lib, item, gender, name, args),
        Handle::Colour(_) => None,
    };
    Ok(out.map_or_else(Vec::new, |v| vec![v]))
}

fn new_track(lib: &mut EffectLibrary, kind: TrackKind) -> TrackId {
    lib.tracks.push(Track::new(kind));
    lib.tracks.len() - 1
}

fn movie_method(lib: &mut EffectLibrary, m: MovieId, name: &str, args: &[Value]) -> Option<Value> {
    let zero3 = [0.0f32; 3];
    let colour = TrackKind::Colour {
        from: [1.0; 4],
        to: [1.0; 4],
    };
    let float = TrackKind::Float { from: 0.0, to: 0.0 };
    let (track, slot): (TrackId, &str) = match name {
        "SetNumberOfParticles" => {
            if let Some(movie) = lib.movies.get_mut(m) {
                movie.particles = num(args, 0).map_or(1, |n| n.clamp(0.0, 65_535.0) as u16);
            }
            return None;
        }
        "SetGlobalTrailTime" => {
            // 0x008ADD50 writes the seconds a movie with a global trail keeps its position
            // history (movie +0x34); the particle's moment is `now - seconds * value`
            // (0x008AD1F0's global-trail branch), the value the movie's trail track returns.
            if let Some(movie) = lib.movies.get_mut(m) {
                movie.global_trail_seconds = numf(args, 0, 0.0).max(0.0);
            }
            return None;
        }
        "AddRotation" => (
            new_track(
                lib,
                TrackKind::Rotation {
                    from: [1.0, 0.0, 0.0, 0.0],
                    to: [1.0, 0.0, 0.0, 0.0],
                    spin: Spin::Far,
                },
            ),
            "transform",
        ),
        "AddTranslation" => (
            new_track(
                lib,
                // The translation's own constructor (0x008ADE40) starts at 0 and ends at
                // (1, 1, 1), like the scale: a track that names no end moves by one unit per
                // axis. The helper `Translation{}` always names both (`max = min`), so the
                // shipped data never reads the default.
                TrackKind::Translation {
                    from: zero3,
                    to: [1.0; 3],
                },
            ),
            "transform",
        ),
        "AddScale" => (
            new_track(
                lib,
                // The engine's track constructor (0x008ADE40, shared with the translation) starts
                // the vector at 0 and ends it at (1, 1, 1): a `Scale{}` that names no end (the
                // lanterns' `PowerScale{powerscale=1}`, whose table argument leaves min and max
                // nil) is a full-size scale at the end of its range, not a zero one (RENDER-01-39).
                TrackKind::Scale {
                    from: zero3,
                    to: [1.0; 3],
                },
            ),
            "transform",
        ),
        // Made, not added to the list: a trail amount and a path table are read by others.
        "AddTrail" => (new_track(lib, float), "none"),
        "AddPath" => (
            new_track(lib, TrackKind::Table { points: Vec::new() }),
            "none",
        ),
        "AddSound" => {
            let id = num(args, 0).map_or(0, |n| n.max(0.0) as u32);
            (new_track(lib, TrackKind::Sound { id }), "sound")
        }
        "EffectAnimation" => (new_track(lib, TrackKind::Other), "none"),
        "EffectColor" => (new_track(lib, colour), "colour"),
        "EffectTargetColor" => (new_track(lib, colour), "target"),
        "EffectParticleNumbers" => (new_track(lib, float), "numbers"),
        "EffectGlobalTrail" => (new_track(lib, float), "global_trail"),
        "EffectChoose" => (new_track(lib, TrackKind::Choose), "choose"),
        _ => {
            lib.notes.push(format!("CDrwParticleMovie:{name}"));
            return None;
        }
    };
    if let Some(movie) = lib.movies.get_mut(m) {
        match slot {
            "transform" => movie.transforms.push(track),
            "colour" => movie.colour = Some(track),
            "target" => movie.target_colour = Some(track),
            "numbers" => movie.numbers = Some(track),
            "choose" => movie.choose = Some(track),
            "global_trail" => movie.global_trail = Some(track),
            "sound" => movie.sounds.push(track),
            _ => {}
        }
    }
    Some(handle(Handle::Track(track)))
}

fn track_method(lib: &mut EffectLibrary, t: TrackId, name: &str, args: &[Value]) {
    let Some(track) = lib.tracks.get_mut(t) else {
        return;
    };
    let v3 = |i: usize| {
        [
            numf(args, i, 0.0),
            numf(args, i + 1, 0.0),
            numf(args, i + 2, 0.0),
        ]
    };
    match name {
        "SetRangeAndModes" => {
            let timing = &mut track.timing;
            timing.start = numf(args, 0, timing.start);
            timing.end = numf(args, 1, timing.end);
            if let Some(p) = num(args, 2) {
                timing.play = Play::from_number(p);
            }
            if let Some(p) = num(args, 3) {
                timing.shape = Shape::from_number(p);
            }
            if let Some(d) = num(args, 4) {
                timing.dim = Dim::from_number(d);
            }
        }
        "SetTrailConstant" => track.timing.trail = Trail::Constant(numf(args, 0, 0.0)),
        "SetTrailVariable" => {
            if let Some(Handle::Track(v)) = handle_of(args.first()) {
                track.timing.trail = Trail::Variable(v);
            }
        }
        "SetPath" => {
            if let Some(Handle::Track(p)) = handle_of(args.first()) {
                track.timing.table = Some(p);
            }
        }
        "SetStart" => match &mut track.kind {
            TrackKind::Translation { from, .. } | TrackKind::Scale { from, .. } => *from = v3(0),
            _ => {}
        },
        "SetEnd" => match &mut track.kind {
            TrackKind::Translation { to, .. } | TrackKind::Scale { to, .. } => *to = v3(0),
            _ => {}
        },
        "SetRange" => match &mut track.kind {
            TrackKind::Float { from, to } => {
                *from = numf(args, 0, 0.0);
                *to = numf(args, 1, *from);
            }
            TrackKind::Colour { from, to } => {
                if let Some(Handle::Colour(c)) = handle_of(args.first()) {
                    *from = c;
                }
                if let Some(Handle::Colour(c)) = handle_of(args.get(1)) {
                    *to = c;
                }
            }
            _ => {}
        },
        "SetAxisAndAngles" => {
            let axis = v3(0);
            let min = numf(args, 3, 0.0);
            let max = numf(args, 4, min);
            let direction = numf(args, 5, -1.0);
            track.kind = TrackKind::Rotation {
                from: axis_angle(axis, min),
                to: axis_angle(axis, max),
                spin: if direction == 0.0 {
                    Spin::Near
                } else if direction > 0.0 {
                    Spin::AsIs
                } else {
                    Spin::Far
                },
            };
        }
        "AddValue" => {
            if let TrackKind::Table { points } = &mut track.kind {
                let (x, y) = (numf(args, 0, 0.0), numf(args, 1, 0.0));
                // A map keyed by x: a repeated x replaces the value.
                match points.binary_search_by(|p| p.0.total_cmp(&x)) {
                    Ok(i) => {
                        if let Some(p) = points.get_mut(i) {
                            p.1 = y;
                        }
                    }
                    Err(i) => points.insert(i, (x, y)),
                }
            }
        }
        _ => {}
    }
}

/// A bone named by text, as `SetBone`/`SetBoneSource` take it. Both keep the bone as a **name**:
/// the text wrapper stores the argument (SetBone 0x007CD710 -> 0x008AACB0, SetBoneSource
/// 0x007CD860 -> 0x008AAD30), the number wrapper stores that `kDrwBone*` row's own name (SetBone
/// 0x007CD7B0 -> 0x008AAC80, SetBoneSource 0x007CD900 -> 0x008AAD10, both through the table at
/// 0x00D7B318 / 0x008B6810). [`super::eval::bone_named`] resolves a name to the code the effect
/// drawing carries: a `kDrwBone*` row or one of the named bones, and bone 0 (the node's origin)
/// for a name neither carries - the engine's lookup miss. On a building record `"Shoot"` finds the
/// building skeleton's `Bip Bone Shoot` (the mindbreaker's standing orb, EFFECT-02-10); a number
/// keeps its `kDrwBone*` value.
///
/// A text neither carries is kept as a **skeleton name** (lights21): the engine resolves it in the
/// skeleton of the figure the effect hangs on (0x008B69D0), so the orc titan's `Titan` fire finds
/// its `tail02..tail06` and the `Wing` its `wing_*` bones. Ours numbers each distinct name from
/// [`super::eval::SKELETON_BONE_BASE`] ([`EffectLibrary::skeleton_bone_names`]); a figure whose
/// skeleton lacks it puts the object at its origin, the engine's miss.
fn bone_of(lib: &mut EffectLibrary, args: &[Value], text: Option<&str>) -> u8 {
    match (args.first(), text) {
        (Some(Value::Str(_)), Some(name)) => super::eval::known_bone(name)
            .or_else(|| lib.skeleton_bone_code(name))
            .unwrap_or(0),
        _ => numf(args, 0, 0.0).clamp(0.0, 255.0) as u8,
    }
}

fn object_method(
    lib: &mut EffectLibrary,
    o: ObjectId,
    name: &str,
    args: &[Value],
) -> Option<Value> {
    let text = args.first().and_then(lua_string);
    let stem = |s: String| s.strip_suffix(".msh").map(str::to_string).unwrap_or(s);
    if matches!(name, "SetBone" | "SetBoneSource") {
        let bone = bone_of(lib, args, text.as_deref());
        let obj = lib.objects.get_mut(o)?;
        if name == "SetBone" {
            obj.bone = bone;
        } else {
            obj.bone_source = bone;
        }
        return None;
    }
    let obj = lib.objects.get_mut(o)?;
    if name == "CastShadow" {
        obj.casts_shadow = numf(args, 0, 0.0) != 0.0;
        return None;
    }
    let element = match name {
        "GetBoundingRadius" => return Some(Value::num(f64::from(obj.radius))),
        "Dump" => return None,
        "ElementBillboard" => text.map(|t| Element::Billboard(stem(t))),
        "ElementDecal" => text.map(|t| Element::Decal(stem(t))),
        "ElementMesh" => text.map(|t| Element::Mesh(stem(t))),
        "ElementSkinAnimated" => text.map(|t| Element::Skin(stem(t))),
        "ElementLight" => Some(Element::Light(LightElement::default())),
        "ElementSubObject" => match handle_of(args.first()) {
            Some(Handle::Object(sub)) => Some(Element::Sub(sub)),
            _ => None,
        },
        _ => {
            lib.notes.push(format!("CDrwEffectObject:{name}"));
            return None;
        }
    };
    if let Some(e) = element {
        let index = obj.elements.len();
        obj.elements.push(e);
        return Some(handle(Handle::Element(o, index)));
    }
    None
}

/// An element's method (`SetSphericalLight`, `SetParallelLight`).
fn element_method(
    lib: &mut EffectLibrary,
    o: ObjectId,
    i: usize,
    name: &str,
    args: &[Value],
) -> Option<Value> {
    let Some(Element::Light(light)) = lib
        .objects
        .get_mut(o)
        .and_then(|object| object.elements.get_mut(i))
    else {
        if !matches!(name, "SetSphericalLight" | "SetParallelLight") {
            lib.notes.push(format!("CDrwObjectElement:{name}"));
        }
        return None;
    };
    let mut unknown = false;
    match name {
        // `SetSphericalLight(near, far, r1, g1, b1, r2, g2, b2)` (0x008721C0): the reach in
        // world units and the ambient and directed colours.
        "SetSphericalLight" | "SetParallelLight" => {
            light.near = numf(args, 0, light.near);
            light.far = numf(args, 1, light.far);
            for (k, slot) in light.ambient.iter_mut().enumerate() {
                *slot = numf(args, 2 + k, *slot);
            }
            for (k, slot) in light.directed.iter_mut().enumerate() {
                *slot = numf(args, 5 + k, *slot);
            }
            if name == "SetParallelLight" {
                // A directional light is not a point in the world; keep its colour only.
                light.far = 0.0;
            }
        }
        _ => unknown = true,
    }
    if unknown {
        lib.notes.push(format!("CDrwObjectElement:{name}"));
    }
    None
}

/// An equipment object's method: `ElementSubObject(effect)` hangs an effect on the item
/// (`AttachEffect`); the mesh and the reference scale are the figure model's own.
fn equipment_method(
    lib: &mut EffectLibrary,
    item: u16,
    gender: u8,
    name: &str,
    args: &[Value],
) -> Option<Value> {
    match name {
        "ElementSubObject" => {
            if let Some(Handle::Object(effect)) = handle_of(args.first()) {
                lib.equipment_effects
                    .entry((item, gender))
                    .or_default()
                    .push(effect);
            }
        }
        "ElementMesh" | "SetReferenceScale" => {}
        _ => lib.notes.push(format!("CDrwEquipmentObject:{name}")),
    }
    None
}

fn library_method(lib: &mut EffectLibrary, name: &str, args: &[Value]) -> Option<Value> {
    match name {
        "CreateNewEffect" => {
            let movie = match handle_of(args.first()) {
                Some(Handle::Movie(m)) => Some(m),
                _ => None,
            };
            lib.objects.push(EffectObject {
                movie,
                restriction: numf(args, 1, 0.0).max(0.0) as u32,
                radius: numf(args, 2, 1.5),
                ..EffectObject::default()
            });
            Some(handle(Handle::Object(lib.objects.len() - 1)))
        }
        "AddObject" => {
            // (object, category, line, type)
            if let (Some(Handle::Object(o)), Some(line), Some(kind)) =
                (handle_of(args.first()), num(args, 2), num(args, 3))
            {
                lib.registry
                    .insert((kind.max(0.0) as u32, line.max(0.0) as u32), o);
            }
            None
        }
        // `AddNewEquipment(item, gender)` (`object_equipment_init.lua`'s `Register`): the item's
        // equipment object. Only its effect sub-objects are kept here; the mesh is the figure
        // model's own (`art::Attachment`).
        "AddNewEquipment" => {
            let item = num(args, 0)?.clamp(0.0, f64::from(u16::MAX)) as u16;
            let gender = u8::from(numf(args, 1, 0.0) >= 1.0);
            Some(handle(Handle::Equipment(item, gender)))
        }
        "GetObject" if num(args, 0) == Some(CATEGORY_EQUIPMENT) => {
            // (kGtCategoryEquipment, item, gender). The engine answers nil for an item whose
            // mesh the script never registered (`FindMesh` failed); that item draws no mesh, so
            // an effect kept for it here is never placed.
            let item = num(args, 1)?.clamp(0.0, f64::from(u16::MAX)) as u16;
            let gender = u8::from(numf(args, 2, 0.0) >= 1.0);
            Some(handle(Handle::Equipment(item, gender)))
        }
        "GetObject" => {
            // (category, line, type)
            let (line, kind) = (num(args, 1)?, num(args, 2)?);
            lib.registry
                .get(&(kind.max(0.0) as u32, line.max(0.0) as u32))
                .map(|o| handle(Handle::Object(*o)))
        }
        _ => {
            lib.notes.push(format!("CDrwObjectLibrary:{name}"));
            None
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// A tiny effect script in the shipped style runs against the host.
    #[test]
    fn a_script_effect_records_its_movie_and_object() {
        let helper = br#"
            gEffectNames = {}
            giEffects = 0
            function EffectSave(name)
                giEffects = giEffects + 1
                gEffectNames[name] = giEffects
                ObjectLibrary:AddObject(pObject, kGtCategoryEffect, giEffects, kGdEffectTest)
            end
            pMovie = CDrwParticleMovie:new()
            pMovie:SetNumberOfParticles(12)
            local r = pMovie:AddRotation()
            r:SetAxisAndAngles(0, 0, 1, 0, 6.28, -1)
            r:SetRangeAndModes(0, 3, kDrwPlayLooped, kDrwPathLinear, kDrwDimTime)
            local c = pMovie:EffectColor()
            local a = VEC_Color_RGBA_F32:new(1, 0.5, 0, 1)
            local b = VEC_Color_RGBA_F32:new(1, 0.5, 0, 0)
            c:SetRange(a, b)
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsWorld, 2)
            pObject:SetBone(kDrwBoneChest)
            pObject:ElementBillboard("effect_spell_flare.msh")
            EffectSave("Test")
        "#;
        let read = |p: &str| (p == "object/object_effect_helper.lua").then(|| helper.to_vec());
        let lib = EffectLibrary::load(&read).unwrap();
        let o = lib.named("Test").expect("registered");
        let obj = &lib.objects[o];
        assert_eq!(obj.restriction, restriction::WORLD);
        assert_eq!(obj.bone, 2);
        assert_eq!(
            obj.elements,
            vec![Element::Billboard("effect_spell_flare".into())]
        );
        let movie = &lib.movies[obj.movie.unwrap()];
        assert_eq!(movie.particles, 12);
        assert_eq!(movie.transforms.len(), 1);
        let rot = &lib.tracks[movie.transforms[0]];
        assert_eq!(rot.timing.play, Play::Looped);
        assert_eq!(rot.timing.end, 3.0);
        let colour = &lib.tracks[movie.colour.unwrap()];
        assert_eq!(
            colour.kind,
            TrackKind::Colour {
                from: [1.0, 0.5, 0.0, 1.0],
                to: [1.0, 0.5, 0.0, 0.0]
            }
        );
        // Missing scripts are noted, not fatal.
        assert!(lib.notes.iter().any(|n| n.contains("object_effect_mesh")));
    }

    /// A bone named by text (`NewObject{bone="Shoot"}` reaches `SetBone` with a string,
    /// object_effect_helper.lua:159): the wrappers keep the name (SetBone 0x007CD710 ->
    /// 0x008AACB0) and it resolves like the number form does - a `kDrwBone*` row's name to that
    /// row, the towers' `Shoot` to its named bone (RENDER-02-17). That is what puts the
    /// mindbreaker's standing orb on the tower's `Bip Bone Shoot` (EFFECT-02-10); before, the
    /// text was read as a number and every named bone became bone 0, the node's origin. A name
    /// neither carries is kept as a skeleton name (lights21: the engine keeps the text and finds
    /// it in the figure's skeleton, 0x008B69D0); a figure without it puts the object at its
    /// origin, the engine's lookup miss (`a_skeleton_bone_the_figure_lacks_is_its_origin`).
    #[test]
    fn a_bone_named_by_text_keeps_its_name() {
        let script = br#"
            gEffectNames = {}
            giEffects = 0
            function EffectSave(name)
                giEffects = giEffects + 1
                gEffectNames[name] = giEffects
                ObjectLibrary:AddObject(pObject, kGtCategoryEffect, giEffects, kGdEffectTest)
            end
            pMovie = CDrwParticleMovie:new()
            pObject = ObjectLibrary:CreateNewEffect(pMovie)
            pObject:SetBone("Shoot")
            EffectSave("TextShoot")
            pObject = ObjectLibrary:CreateNewEffect(pMovie)
            pObject:SetBone("Tail")
            EffectSave("TextOther")
            pObject = ObjectLibrary:CreateNewEffect(pMovie)
            pObject:SetBone(kDrwBoneChest)
            EffectSave("NumberBone")
            pObject = ObjectLibrary:CreateNewEffect(pMovie)
            pObject:SetBone("Head")
            EffectSave("TextHead")
        "#;
        let read = |p: &str| (p == "object/object_effect_helper.lua").then(|| script.to_vec());
        let lib = EffectLibrary::load(&read).unwrap();
        let bone = |n: &str| lib.objects[lib.named(n).expect("saved")].bone;
        assert_eq!(bone("TextShoot"), super::super::eval::BONE_SHOOT);
        assert_eq!(
            bone("TextOther"),
            super::super::eval::SKELETON_BONE_BASE,
            "a name no kDrwBone row carries: the first skeleton name"
        );
        assert_eq!(lib.skeleton_bone_names(), ["Tail".to_string()]);
        assert_eq!(bone("NumberBone"), 2, "a kDrwBone* number keeps its value");
        assert_eq!(
            bone("TextHead"),
            3,
            "a kDrwBone* row's text name resolves to the row"
        );
    }

    /// The shipped scripts: the cue table is the file's, and effects name their cues
    /// (corpus; skipped without `SPELLFORCE_CORPUS`).
    #[test]
    fn the_shipped_effects_name_their_sound_cues() {
        let Some(root) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let root = std::path::PathBuf::from(root);
        let read = |p: &str| std::fs::read(root.join(p)).ok();
        // r59: the script's `gsub(readfile(..))` ran over a nil and failed the load's tail.
        let (ids, failure) = read_sound_ids(&read);
        assert_eq!(failure, None, "DrwSound.lua must run to its end");
        eprintln!("cues in DrwSound (script run): {}", ids.by_name.len());
        let lib = EffectLibrary::load(&read).unwrap();
        eprintln!("cues in DrwSound: {}", lib.sound_ids().len());
        assert!(lib.sound_ids().len() > 100, "the cue table is empty");
        let mut with_cues = 0;
        for o in 0..lib.objects.len() {
            let cues = lib.object_sounds(o);
            if !cues.is_empty() {
                with_cues += 1;
            }
        }
        eprintln!(
            "effect objects: {} with cues: {with_cues}",
            lib.objects.len()
        );
        for name in ["Torch", "Campfire", "Portal", "Bindstone", "Lightning"] {
            if let Some(o) = lib.named(name) {
                eprintln!("{name}: {:?}", lib.object_sounds(o));
            }
        }
        for line in 0..40 {
            for kind in [SPELL_CAST, SPELL_HIT, SPELL_RESOLVE] {
                if let Some(o) = lib.lookup(kind, line) {
                    let c = lib.object_sounds(o);
                    if !c.is_empty() {
                        eprintln!("kind {kind} line {line}: {c:?}");
                    }
                }
            }
        }
        assert!(with_cues > 0, "no effect names a cue");
    }

    /// `DrwSound.lua`'s sorted cue numbers reach an effect's `AddSound`, and the library hands
    /// the cue back by name.
    #[test]
    fn an_effect_sound_cue_is_carried_by_name() {
        let drw = br#"
            Data = { zeta = 1, alpha = 1, mid = 1 }
            local t = tkeys(Data)
            sort(t)
            DrwSoundId = {}
            for i = 1, getn(t) do
                DrwSoundId[t[i]] = i
            end
        "#;
        let helper = br#"
            gEffectNames = {}
            giEffects = 0
            function EffectSave(name)
                giEffects = giEffects + 1
                gEffectNames[name] = giEffects
                ObjectLibrary:AddObject(pObject, kGtCategoryEffect, giEffects, kGdEffectTest)
            end
            pMovie = CDrwParticleMovie:new()
            local s = pMovie:AddSound(DrwSoundId["mid"])
            s:SetRangeAndModes(0.5, 1, kDrwPlayLooped)
            pObject = ObjectLibrary:CreateNewEffect(pMovie, kDrwCsWorld, 2)
            EffectSave("Loud")
        "#;
        let read = |p: &str| match p {
            "object/object_effect_helper.lua" => Some(helper.to_vec()),
            "script/DrwSound.lua" => Some(drw.to_vec()),
            _ => None,
        };
        let lib = EffectLibrary::load(&read).unwrap();
        assert_eq!(lib.sound_ids().number("mid"), Some(2));
        let o = lib.named("Loud").expect("registered");
        let cues = lib.object_sounds(o);
        assert_eq!(
            cues,
            vec![EffectCue {
                name: "mid",
                looped: true,
                start: 0.5
            }]
        );
    }
}
