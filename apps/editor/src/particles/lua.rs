// SPDX-License-Identifier: GPL-3.0-or-later
//! The particle editor's writer: a document as a Lua block the effect library loads.
//!
//! The shipped effects are built by `object/object_effect_*.lua` calls (EFFECT-01-01): a movie
//! (`CDrwParticleMovie:new`, `SetNumberOfParticles`, the track adders), the track setters, an
//! object (`ObjectLibrary:CreateNewEffect`), its elements, and `EffectSave(name)` to register it.
//! [`source`] writes exactly those calls, so the block needs no helper of its own - only the
//! library's host, which is what runs at start-up.
//!
//! **Where it goes.** `DrwLibraryInit.lua` runs a fixed list of effect scripts; a new file of its
//! own would never be run. The block is therefore appended to the mod's copy of
//! `object/object_effect_tests.lua` (`DrwLibraryInit`'s 14th script, before the registrations), a
//! mod shadows the shipped file by its relative path (MODS §4), and every other byte of the file
//! stays as it was. The block carries begin/end markers naming the effect, so saving the same
//! effect again replaces its own block instead of growing the file (EFFECT-01-EDITOR-1).
//!
//! **Nothing is trusted before it is loaded.** [`write_and_verify`] parses the patched file, writes
//! it through the atomic writer, then runs the whole effect library again with the mod's copy in
//! the world's place, looks the new name up through `EffectSave`'s registry, copies what was
//! loaded back into a document and compares it with what was written ([`super::doc::FxDoc`]'s
//! `same_effect`). A block the engine reads differently from what the editor shows is refused
//! before it is used.
//!
//! **Rotations survive.** The engine's only rotation call takes an axis and two angles
//! (`SetAxisAndAngles`), so a document's quaternions are decomposed to that form, with the axis
//! flipped where the quaternion's sign would otherwise not come back ([`axis_and_angles`]): the
//! re-loaded track is the same rotation to a thousandth of a radian, which
//! [`super::doc::FxDoc::same_effect`] allows and anything larger does not.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sf_render::effects::library::Element;
use sf_render::effects::movie::{axis_angle, Quat4, Spin, Track, TrackKind, Trail};
use sf_render::effects::{EffectLibrary, ObjectId};

use crate::luadata::{patch, sources, value};

use super::doc::{FxDoc, Role};

/// The shipped script the mod's new effects are appended to: `DrwLibraryInit.lua` runs it before
/// the registrations, so a registered spell cue can name what is defined here.
pub const EFFECT_TESTS: &str = "object/object_effect_tests.lua";

/// What marks the editor's own block in the script, so a second save replaces it.
const MARK: &str = "OpenForce particle editor";

/// What a write produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    /// The mod file the block went into.
    pub file: PathBuf,
    /// The base was copied into the mod first (the mod had no copy yet).
    pub copied: bool,
    /// The effect's name (`EffectSave`).
    pub name: String,
    /// The patched file's size.
    pub bytes: usize,
    /// How many objects, movies and tracks the reloaded effect has, as the library reads it back.
    pub reloaded: (usize, usize, usize),
}

/// An effect name: the rule `EffectSave`'s registry takes (ASCII letters, digits and `_`).
pub fn check_name(name: &str) -> Result<(), String> {
    crate::luadata::cue::check_name(name)
}

/// The Lua block that defines `doc` and saves it under its name.
///
/// The document is pruned first, so nothing unreachable is written. An object is emitted after
/// its sub-objects (a parent names them) and the root last, because `EffectSave` registers the
/// object left in `pObject`.
pub fn source(doc: &FxDoc) -> Result<String, String> {
    check_name(&doc.name)?;
    let doc = doc.pruned();
    if doc.objects.get(doc.root).is_none() {
        return Err("the effect has no object to write".to_string());
    }
    let mut writer = Writer {
        doc: &doc,
        out: String::new(),
        objects: BTreeMap::new(),
        movies: BTreeMap::new(),
        tracks: BTreeMap::new(),
        visiting: BTreeSet::new(),
        creating: BTreeSet::new(),
        next_local: 0,
    };
    writer
        .out
        .push_str(&format!("-- {MARK}: {} (begin)\n", doc.name));
    writer.out.push_str(&format!(
        "-- The effect \"{}\", written by the particle editor: the shipped effect scripts' own \
         calls.\n",
        doc.name
    ));
    let objects = doc.objects_in_tree().len();
    let root = doc.root;
    writer.object(root)?;
    writer.out.push_str(&format!(
        "-- {objects} object{}, {} movie{}, {} track{}\n",
        crate::ui::widgets::plural_suffix(objects),
        doc.movies.len(),
        crate::ui::widgets::plural_suffix(doc.movies.len()),
        doc.tracks.len(),
        crate::ui::widgets::plural_suffix(doc.tracks.len())
    ));
    if let Some(name) = writer.objects.get(&root).cloned() {
        writer.out.push_str(&format!("-- the root is {name}\n"));
    }
    writer
        .out
        .push_str(&format!("EffectSave({})\n", value::quoted(&doc.name)));
    writer
        .out
        .push_str(&format!("-- {MARK}: {} (end)\n", doc.name));
    Ok(writer.out)
}

struct Writer<'a> {
    doc: &'a FxDoc,
    out: String,
    /// The object each emitted object was named.
    objects: BTreeMap<ObjectId, String>,
    /// The local name each emitted movie got (objects may share one).
    movies: BTreeMap<usize, String>,
    /// The local name each created track got.
    tracks: BTreeMap<usize, String>,
    /// The objects on the current path, to refuse a cycle instead of recursing forever.
    visiting: BTreeSet<ObjectId>,
    /// The tracks whose creation line is being written, for the same reason.
    creating: BTreeSet<usize>,
    next_local: usize,
}

impl Writer<'_> {
    fn local(&mut self, prefix: &str) -> String {
        let name = format!("{prefix}{}", self.next_local);
        self.next_local = self.next_local.saturating_add(1);
        name
    }

    /// Emit an object and everything under it: its sub-objects first, then its own movie, the
    /// object itself and its elements.
    fn object(&mut self, id: ObjectId) -> Result<(), String> {
        if self.objects.contains_key(&id) {
            return Ok(());
        }
        let object = self
            .doc
            .object(id)
            .cloned()
            .ok_or_else(|| format!("object {id} is not in the document"))?;
        if !self.visiting.insert(id) {
            return Err("the effect's sub-objects form a cycle".to_string());
        }
        for element in &object.elements {
            if let Element::Sub(sub) = element {
                self.object(*sub)?;
            }
        }
        self.visiting.remove(&id);

        let movie = match object.movie {
            Some(movie) => Some(self.movie(movie)?),
            None => None,
        };
        let movie = movie.as_deref().unwrap_or("nil");
        self.out.push_str(&format!(
            "pObject = ObjectLibrary:CreateNewEffect({movie}, {}, {})  -- {}\n",
            object.restriction,
            num(object.radius),
            restriction_names(object.restriction)
        ));
        let name = self.local("e");
        self.out.push_str(&format!("local {name} = pObject\n"));
        self.objects.insert(id, name.clone());
        self.out
            .push_str(&format!("{name}:SetBone({})\n", object.bone));
        self.out
            .push_str(&format!("{name}:SetBoneSource({})\n", object.bone_source));
        for element in &object.elements {
            self.element(&name, element)?;
        }
        Ok(())
    }

    /// Emit one element of an object.
    fn element(&mut self, object: &str, element: &Element) -> Result<(), String> {
        let mesh_literal = |mesh: &str| value::quoted(&format!("{}.msh", mesh_text(mesh)));
        match element {
            Element::Billboard(mesh) => self.out.push_str(&format!(
                "{object}:ElementBillboard({})  -- self-lit, camera-facing\n",
                mesh_literal(mesh)
            )),
            Element::Decal(mesh) => self
                .out
                .push_str(&format!("{object}:ElementDecal({})\n", mesh_literal(mesh))),
            Element::Mesh(mesh) => self
                .out
                .push_str(&format!("{object}:ElementMesh({})\n", mesh_literal(mesh))),
            Element::Skin(mesh) => self.out.push_str(&format!(
                "{object}:ElementSkinAnimated({})\n",
                mesh_literal(mesh)
            )),
            Element::Sub(sub) => {
                let name = self.objects.get(sub).cloned().ok_or_else(|| {
                    format!("the sub-object {sub} was not written before its parent")
                })?;
                self.out
                    .push_str(&format!("{object}:ElementSubObject({name})\n"));
            }
            Element::Light(light) => {
                let element = self.local("l");
                self.out
                    .push_str(&format!("local {element} = {object}:ElementLight()\n"));
                self.out.push_str(&format!(
                    "{element}:SetSphericalLight({}, {}, {}, {}, {}, {}, {}, {})\n",
                    num(light.near),
                    num(light.far),
                    num(light.ambient[0]),
                    num(light.ambient[1]),
                    num(light.ambient[2]),
                    num(light.directed[0]),
                    num(light.directed[1]),
                    num(light.directed[2])
                ));
            }
        }
        Ok(())
    }

    /// Emit a movie once (objects may share one, as `gNoMove` is shared), with its tracks, and
    /// return the local that holds it.
    fn movie(&mut self, id: usize) -> Result<String, String> {
        if let Some(name) = self.movies.get(&id) {
            return Ok(name.clone());
        }
        let Some(movie) = self.doc.movie(id).cloned() else {
            return Err(format!("movie {id} is not in the document"));
        };
        let name = self.local("m");
        self.out
            .push_str(&format!("local {name} = CDrwParticleMovie:new()\n"));
        self.out.push_str(&format!(
            "{name}:SetNumberOfParticles({})\n",
            movie.particles.max(1)
        ));
        self.movies.insert(id, name.clone());
        for (role, track) in self.doc.movie_tracks(id) {
            self.track(&name, role, track)?;
        }
        Ok(name)
    }

    /// Emit a track of a movie with its timing, creating the path and trail tracks it references
    /// first.
    fn track(&mut self, movie: &str, role: Role, id: usize) -> Result<(), String> {
        self.ensure(movie, Some(role), id).map(|_| ())
    }

    /// The line that creates `id` on the movie, as a local name; a reference track (a path table
    /// or a trail amount) has no role and is created by its own kind.
    fn ensure(&mut self, movie: &str, role: Option<Role>, id: usize) -> Result<String, String> {
        if let Some(name) = self.tracks.get(&id) {
            return Ok(name.clone());
        }
        let track = self
            .doc
            .track(id)
            .cloned()
            .ok_or_else(|| format!("track {id} is not in the document"))?;
        if !self.creating.insert(id) {
            return Err("a track references itself".to_string());
        }
        let mut path = None;
        if let Some(table) = track.timing.table {
            path = Some(self.ensure(movie, None, table)?);
        }
        let mut trail = None;
        if let Trail::Variable(variable) = track.timing.trail {
            trail = Some(self.ensure(movie, None, variable)?);
        }
        let call = creation_call(&track, role).ok_or_else(|| {
            format!(
                "track {id} ({:?}) cannot be created as {}",
                track.kind,
                role.map_or("a reference", |role| role.label())
            )
        })?;
        let name = self.local("t");
        self.out
            .push_str(&format!("local {name} = {movie}:{call}\n"));
        self.tracks.insert(id, name.clone());
        self.creating.remove(&id);
        self.kind(&name, &track)?;
        self.out.push_str(&format!(
            "{name}:SetRangeAndModes({}, {}, {}, {}, {})\n",
            num(track.timing.start),
            num(track.timing.end),
            play_number(track.timing.play),
            shape_number(track.timing.shape),
            dim_number(track.timing.dim)
        ));
        match (&track.timing.trail, trail) {
            (Trail::Constant(k), _) => self
                .out
                .push_str(&format!("{name}:SetTrailConstant({})\n", num(*k))),
            (Trail::Variable(_), Some(variable)) => self
                .out
                .push_str(&format!("{name}:SetTrailVariable({variable})\n")),
            _ => {}
        }
        if let (Some(_), Some(table)) = (track.timing.table, path) {
            self.out.push_str(&format!("{name}:SetPath({table})\n"));
        }
        Ok(name)
    }

    /// The track's own values: its start and end, its keyframes or its colours.
    fn kind(&mut self, name: &str, track: &Track) -> Result<(), String> {
        match &track.kind {
            TrackKind::Rotation { from, to, spin } => {
                let (axis, min, max, direction) = axis_and_angles(*from, *to, *spin);
                self.out.push_str(&format!(
                    "{name}:SetAxisAndAngles({}, {}, {}, {}, {}, {})  -- {}\n",
                    num(axis[0]),
                    num(axis[1]),
                    num(axis[2]),
                    num(min),
                    num(max),
                    direction,
                    spin_name(*spin)
                ));
            }
            TrackKind::Translation { from, to } | TrackKind::Scale { from, to } => {
                self.out.push_str(&format!(
                    "{name}:SetStart({}, {}, {})\n",
                    num(from[0]),
                    num(from[1]),
                    num(from[2])
                ));
                self.out.push_str(&format!(
                    "{name}:SetEnd({}, {}, {})\n",
                    num(to[0]),
                    num(to[1]),
                    num(to[2])
                ));
            }
            TrackKind::Colour { from, to } => {
                self.out.push_str(&format!(
                    "{name}:SetRange(VEC_Color_RGBA_F32:new({}, {}, {}, {}), \
                     VEC_Color_RGBA_F32:new({}, {}, {}, {}))\n",
                    num(from[0]),
                    num(from[1]),
                    num(from[2]),
                    num(from[3]),
                    num(to[0]),
                    num(to[1]),
                    num(to[2]),
                    num(to[3])
                ));
            }
            TrackKind::Float { from, to } => {
                self.out
                    .push_str(&format!("{name}:SetRange({}, {})\n", num(*from), num(*to)))
            }
            TrackKind::Table { points } => {
                for (x, y) in points {
                    self.out
                        .push_str(&format!("{name}:AddValue({}, {})\n", num(*x), num(*y)));
                }
            }
            TrackKind::Choose | TrackKind::Other | TrackKind::Sound { .. } => {}
        }
        Ok(())
    }
}

/// The call that creates a track, by the list it sits in and its kind.
fn creation_call(track: &Track, role: Option<Role>) -> Option<&'static str> {
    Some(match (role, &track.kind) {
        (Some(Role::Transform), TrackKind::Rotation { .. }) => "AddRotation()",
        (Some(Role::Transform), TrackKind::Translation { .. }) => "AddTranslation()",
        (Some(Role::Transform), TrackKind::Scale { .. }) => "AddScale()",
        (Some(Role::Colour), TrackKind::Colour { .. }) => "EffectColor()",
        (Some(Role::TargetColour), TrackKind::Colour { .. }) => "EffectTargetColor()",
        (Some(Role::Numbers), TrackKind::Float { .. }) => "EffectParticleNumbers()",
        (Some(Role::GlobalTrail), TrackKind::Float { .. }) => "EffectGlobalTrail()",
        (Some(Role::Choose), TrackKind::Choose) => "EffectChoose()",
        (None, TrackKind::Table { .. }) => "AddPath()",
        (None, TrackKind::Float { .. }) => "AddTrail()",
        (None, TrackKind::Other | TrackKind::Sound { .. }) => "AddSound(\"\")",
        _ => return None,
    })
}

/// The axis and the two angles (and the direction) the engine's `SetAxisAndAngles` needs to
/// rebuild `from` and `to`, and the direction the track's [`Spin`] stands for.
///
/// The axis is the axis of `from`'s rotation; where the round trip through
/// [`sf_render::effects::movie::axis_angle`] would land on `-to`, both angles and the axis are
/// flipped, which is the same rotation for `from` and the one the library stores for `to`.
pub fn axis_and_angles(from: Quat4, to: Quat4, spin: Spin) -> ([f32; 3], f32, f32, i32) {
    let (from_axis, from_angle) = decompose(from);
    let (to_axis, to_angle) = decompose(to);
    // The axis of the rotation that actually turns: a rotation of nothing has no axis, so a pair
    // that starts at the identity takes the end's axis and one that ends at the identity keeps
    // the start's. Expressing the other end about it takes the opposite axis's negative angle.
    let mut axis = if to_angle > from_angle + 1e-6 {
        to_axis
    } else {
        from_axis
    };
    let mut min = if dot3(axis, from_axis) < 0.0 {
        -from_angle
    } else {
        from_angle
    };
    let mut max = if dot3(axis, to_axis) < 0.0 {
        -to_angle
    } else {
        to_angle
    };
    // `axis_angle` always gives a quaternion whose `w` is not negative; where `from`'s is, the
    // flipped pair (axis and both angles) is that same rotation and is what comes back.
    if dot4(axis_angle(axis, min), from) < 0.0 {
        axis = axis.map(|value| -value);
        min = -min;
        max = -max;
    }
    let direction = match spin {
        Spin::Far => -1,
        Spin::Near => 0,
        Spin::AsIs => 1,
    };
    (axis, min, max, direction)
}

/// A quaternion's axis and its angle in `0..=2pi`; a rotation of nothing has no axis, so z is
/// used with an angle of zero.
fn decompose(quaternion: Quat4) -> ([f32; 3], f32) {
    let [w, x, y, z] = quaternion;
    let length = (x * x + y * y + z * z).sqrt();
    let angle = 2.0 * w.clamp(-1.0, 1.0).acos();
    if length < 1e-7 || !angle.is_finite() {
        return ([0.0, 0.0, 1.0], 0.0);
    }
    ([x / length, y / length, z / length], angle)
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn dot4(a: Quat4, b: Quat4) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// A number as Lua 4.0 writes it (`.16g`, round-trip exact); a non-finite value becomes zero,
/// because the engine has no such number and a `nan` literal would not parse.
pub fn num(value: f32) -> String {
    if value.is_finite() {
        crate::luadata::value::number(f64::from(value))
    } else {
        "0".to_string()
    }
}

/// A mesh name as the script spells it: the library keeps the stem, the script takes `.msh`.
fn mesh_text(mesh: &str) -> String {
    match mesh.strip_suffix(".msh") {
        Some(stem) => stem.to_string(),
        None => mesh.to_string(),
    }
}

fn play_number(play: sf_render::effects::movie::Play) -> u8 {
    use sf_render::effects::movie::Play;
    match play {
        Play::Once => 0,
        Play::Looped => 1,
        Play::Bounce => 2,
        Play::Clamped => 3,
        Play::Stretched => 4,
        Play::Continuous => 5,
    }
}

fn shape_number(shape: sf_render::effects::movie::Shape) -> u8 {
    use sf_render::effects::movie::Shape;
    match shape {
        Shape::Linear => 0,
        Shape::Cosine => 1,
        Shape::Sine => 2,
        Shape::Parabola => 3,
        Shape::NegParabola => 4,
        Shape::Random => 5,
    }
}

fn dim_number(dim: sf_render::effects::movie::Dim) -> u8 {
    use sf_render::effects::movie::Dim;
    match dim {
        Dim::Time => 0,
        Dim::Particle => 1,
        Dim::Power => 2,
        Dim::TimeToEnd => 3,
        Dim::TimeScaled => 4,
        Dim::TimeAbsolute => 5,
        Dim::Random => 6,
        Dim::TargetSize => 7,
        Dim::Player => 8,
    }
}

/// The restriction bits in the words the panel uses, for the written line's comment.
fn restriction_names(bits: u32) -> String {
    use sf_render::effects::library::restriction as r;
    let names = [
        (r::WORLD, "kDrwCsWorld"),
        (r::BONE, "kDrwCsBone"),
        (r::FLOOR, "kDrwCsFloor"),
        (r::OBJECT, "kDrwCsObject"),
        (r::RESET_ROTATION, "kDrwCsResetRotation"),
        (r::AIM, "kDrwCsAim"),
        (r::PROJECTILE, "kDrwCsProjectile"),
        (r::SPAN, "kDrwCsSpan"),
        (r::SWAP, "kDrwCsSwap"),
        (r::TINT_TARGET, "kTtTarget"),
    ];
    let listed: Vec<&str> = names
        .iter()
        .filter(|(bit, _)| bits & bit != 0)
        .map(|(_, name)| *name)
        .collect();
    if listed.is_empty() {
        "kDrwCsParent".to_string()
    } else {
        listed.join("+")
    }
}

fn spin_name(spin: Spin) -> &'static str {
    match spin {
        Spin::Far => "the far way round",
        Spin::Near => "the near way round",
        Spin::AsIs => "as the quaternions stand",
    }
}

/// The editor's block among the file's other bytes.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The end of the line that starts at `at` (just past its newline, or the end of the file).
fn line_end(src: &[u8], at: usize) -> usize {
    src.get(at..)
        .and_then(|rest| rest.iter().position(|byte| *byte == b'\n'))
        .map_or(src.len(), |offset| at + offset + 1)
}

/// Whether `base` holds the editor's own block of the effect `name` (a Save replaces it).
pub fn has_own_block(base: &[u8], name: &str) -> bool {
    find(base, format!("-- {MARK}: {name} (begin)").as_bytes()).is_some()
}

/// Put `block` into `base`: replace this effect's earlier block, or append the block.
///
/// A name another block already saves is refused: a shipped effect is not silently replaced.
pub fn insert_block(base: &[u8], name: &str, block: &str) -> Result<Vec<u8>, String> {
    let begin = format!("-- {MARK}: {name} (begin)");
    let end = format!("-- {MARK}: {name} (end)");
    if let (Some(start), Some(stop)) = (find(base, begin.as_bytes()), find(base, end.as_bytes())) {
        if stop >= start {
            let start = patch::line_start(base, start);
            let stop = line_end(base, stop + end.len());
            return patch::splice(base, start, stop, block.as_bytes());
        }
    }
    let saved = format!("EffectSave({})", value::quoted(name));
    if find(base, saved.as_bytes()).is_some() {
        return Err(format!(
            "'{name}' is already an effect of the shipped scripts; choose a new name"
        ));
    }
    let mut out = base.to_vec();
    if out.last().is_some_and(|byte| *byte != b'\n') {
        out.push(b'\n');
    }
    out.push(b'\n');
    out.extend_from_slice(block.as_bytes());
    Ok(out)
}

/// Load the effect library again with `file` in the place of [`EFFECT_TESTS`], and copy the
/// effect `name` back into a document. `read` reads the install's other scripts.
pub fn reload(
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
    file: &[u8],
    name: &str,
) -> Result<FxDoc, String> {
    let ours = file.to_vec();
    let library = EffectLibrary::load(&|path: &str| {
        if path == EFFECT_TESTS {
            Some(ours.clone())
        } else {
            read(path)
        }
    })?;
    let id = library.named(name).ok_or_else(|| {
        let notes: Vec<&String> = library
            .notes
            .iter()
            .filter(|note| note.contains("object_effect_tests") || note.contains("EffectSave"))
            .take(4)
            .collect();
        format!("the written block does not register '{name}' (EffectSave); notes {notes:?}")
    })?;
    FxDoc::from_library(&library, id, name)
        .ok_or_else(|| format!("'{name}' loads as object {id}, which the library does not hold"))
}

/// Write `doc` into the mod's copy of the effect scripts, load it back and compare the trees.
///
/// `art` reads the install (the effect scripts); `lua_root` is the official Lua text the mod's
/// copy is patched from (the install's `modding/Original Scripts`); `shipped` is the install's
/// own library, so a name a shipped effect already registers is refused - the appended block
/// loads after the shipped scripts, but a name two scripts save resolves by the engine's own
/// order, which is not the editor's to rely on.
pub fn write_and_verify(
    art: &sf_render::Art,
    mod_dir: &Path,
    lua_root: &Path,
    doc: &FxDoc,
    shipped: Option<&EffectLibrary>,
) -> Result<Written, String> {
    let doc = doc.pruned();
    if shipped.is_some_and(|library| library.named(&doc.name).is_some()) {
        return Err(format!(
            "'{}' is a shipped effect's name; a mod's effect needs a name of its own",
            doc.name
        ));
    }
    let block = source(&doc)?;
    let (_, base, copied) = sources::read_base(mod_dir, lua_root, EFFECT_TESTS)?;
    let patched = insert_block(&base, &doc.name, &block)?;
    let file = sources::write_patched(mod_dir, EFFECT_TESTS, &patched)?;
    let reloaded = reload(&|path: &str| art.read(path), &patched, &doc.name)?;
    doc.same_effect(&reloaded).map_err(|difference| {
        format!(
            "the written effect loads differently from the editor's: {difference} ({}); it was \
             written to {}",
            EFFECT_TESTS,
            file.display()
        )
    })?;
    Ok(Written {
        file,
        copied,
        name: doc.name.clone(),
        bytes: patched.len(),
        reloaded: (
            reloaded.objects.len(),
            reloaded.movies.len(),
            reloaded.tracks.len(),
        ),
    })
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use sf_render::effects::movie::{Dim, Play, Shape, Timing};
    use std::f32::consts::PI;

    /// The shipped helper's stub: `EffectSave` registers the global `pObject`, as it does.
    const HELPER: &[u8] = br#"
        gEffectNames = {}
        giEffects = 0
        function EffectSave(name)
            giEffects = giEffects + 1
            if type(name) == "string" then gEffectNames[name] = giEffects end
            RegisterEffect(kGdEffectTest, giEffects, pObject)
        end
        function RegisterEffect(type_id, line_id, object)
            ObjectLibrary:AddObject(object or pObject, kGtCategoryEffect, line_id, type_id)
        end
    "#;

    /// Load `block` as the whole effect tests file, with the helper stub in place.
    fn load(block: &str) -> EffectLibrary {
        let bytes = block.as_bytes().to_vec();
        EffectLibrary::load(&|path: &str| match path {
            "object/object_effect_helper.lua" => Some(HELPER.to_vec()),
            p if p == EFFECT_TESTS => Some(bytes.clone()),
            _ => None,
        })
        .expect("the library loads")
    }

    fn round_trip(doc: &FxDoc) -> FxDoc {
        let block = source(doc).expect("the source writes");
        let library = load(&block);
        let id = library.named(&doc.name).expect("the name registers");
        FxDoc::from_library(&library, id, &doc.name).expect("the effect copies")
    }

    #[test]
    fn a_written_effect_loads_back_as_the_same_tree() {
        let doc = FxDoc::scratch("Ember", Some("effect_spell_flare"));
        let back = round_trip(&doc);
        doc.same_effect(&back).expect("the round trip is exact");
        assert_eq!(back.duration(), doc.duration());
    }

    #[test]
    fn every_track_kind_survives_the_round_trip() {
        let mut doc = FxDoc::scratch("EveryTrack", Some("flare"));
        // A path table with three keyframes, used by a translation.
        let table = doc
            .add_track(
                0,
                Role::Colour,
                TrackKind::Colour {
                    from: [1.0, 0.0, 0.0, 1.0],
                    to: [0.0, 0.0, 1.0, 0.0],
                },
            )
            .expect("a colour track");
        doc.tracks[table].timing = Timing {
            start: 0.0,
            end: 2.5,
            play: Play::Once,
            shape: Shape::Sine,
            dim: Dim::TimeScaled,
            trail: Trail::Off,
            table: None,
        };
        // A table put among the transforms cannot be created by an Add* call: refused, not lost.
        let mut bad = doc.clone();
        assert!(bad
            .add_track(
                0,
                Role::Transform,
                TrackKind::Table {
                    points: vec![(0.0, 0.0)],
                }
            )
            .is_some());
        assert!(
            source(&bad).is_err(),
            "a table in the transforms is refused"
        );
        // A path table lives outside the movie's lists: add one directly.
        doc.tracks.push(Track {
            kind: TrackKind::Table {
                points: vec![(0.1, 0.2), (0.5, 1.0), (0.9, 0.4)],
            },
            timing: Timing {
                start: 0.0,
                end: 1.0,
                play: Play::Clamped,
                shape: Shape::Random,
                dim: Dim::Time,
                trail: Trail::Off,
                table: None,
            },
        });
        let path_id = doc.tracks.len() - 1;
        let translation = doc
            .add_track(
                0,
                Role::Transform,
                TrackKind::Translation {
                    from: [0.0, 0.0, 0.0],
                    to: [1.0, 2.0, 3.0],
                },
            )
            .expect("a translation");
        doc.tracks[translation].timing.table = Some(path_id);
        // A rotation, a scale with a variable trail, a target colour, a count and a pick.
        doc.add_track(
            0,
            Role::Transform,
            TrackKind::Rotation {
                from: axis_angle([0.0, 0.0, 1.0], 0.0),
                to: axis_angle([0.0, 0.0, 1.0], std::f32::consts::TAU * 0.75),
                spin: Spin::Far,
            },
        );
        let trail_track = Track {
            kind: TrackKind::Float { from: 2.0, to: 5.0 },
            timing: Timing::default(),
        };
        doc.tracks.push(trail_track);
        let trail_id = doc.tracks.len() - 1;
        let scale = doc
            .add_track(
                0,
                Role::Transform,
                TrackKind::Scale {
                    from: [1.0, 1.0, 1.0],
                    to: [0.2, 0.4, 0.2],
                },
            )
            .expect("a scale");
        doc.tracks[scale].timing = Timing {
            start: -0.5,
            end: 0.0,
            play: Play::Clamped,
            shape: Shape::NegParabola,
            dim: Dim::TimeToEnd,
            trail: Trail::Variable(trail_id),
            table: None,
        };
        doc.add_track(
            0,
            Role::TargetColour,
            TrackKind::Colour {
                from: [0.0, 1.0, 0.0, 1.0],
                to: [0.0, 0.2, 0.0, 0.0],
            },
        );
        doc.add_track(
            0,
            Role::Numbers,
            TrackKind::Float {
                from: 0.25,
                to: 1.0,
            },
        );
        doc.add_track(0, Role::Choose, TrackKind::Choose);
        // A light element and a second sub-object with a mesh.
        doc.add_element(
            0,
            Element::Light(sf_render::effects::library::LightElement {
                near: 0.5,
                far: 8.0,
                ambient: [1.0, 0.6, 0.2],
                directed: [0.0, 0.0, 0.0],
            }),
        );
        let child = doc.new_sub_object();
        doc.add_element(child, Element::Mesh("effect_spark".into()));
        doc.add_element(0, Element::Sub(child));
        doc.add_element(0, Element::Decal("effect_pool".into()));

        let back = round_trip(&doc);
        doc.same_effect(&back).expect("every kind survives");
    }

    #[test]
    fn a_model_without_a_billboard_still_writes_and_loads() {
        let mut doc = FxDoc::scratch("Empty", None);
        doc.movies[0].transforms.clear();
        doc.movies[0].colour = None;
        let back = round_trip(&doc);
        doc.same_effect(&back)
            .expect("nothing to draw is still the same tree");
        assert_eq!(back.objects.len(), 1);
    }

    #[test]
    fn a_rotation_is_the_same_rotation_after_the_axis_angle_call() {
        for angle in [0.0f32, 0.3, 1.0, PI - 0.01, std::f32::consts::TAU, -2.0] {
            for spin in [Spin::Far, Spin::Near, Spin::AsIs] {
                let from = axis_angle([0.0, 0.0, 1.0], angle * 0.5);
                let to = axis_angle([0.0, 0.0, 1.0], angle);
                let (axis, min, max, direction) = axis_and_angles(from, to, spin);
                let back_from = axis_angle(axis, min);
                let back_to = axis_angle(axis, max);
                assert_eq!(
                    direction,
                    match spin {
                        Spin::Far => -1,
                        Spin::Near => 0,
                        Spin::AsIs => 1,
                    },
                    "the direction the spin stands for"
                );
                let angle_between = |a: Quat4, b: Quat4| {
                    let near =
                        |sign: f32| a.iter().zip(b).all(|(x, y)| (x - sign * y).abs() <= 1e-3);
                    !(near(1.0) || near(-1.0))
                };
                assert!(
                    !angle_between(from, back_from),
                    "from {from:?} came back {back_from:?}"
                );
                assert!(
                    !angle_between(to, back_to),
                    "to {to:?} came back {back_to:?} (angle {angle}, {spin:?})"
                );
            }
        }
    }

    #[test]
    fn a_second_save_replaces_the_effects_own_block() {
        let doc = FxDoc::scratch("Twice", Some("flare"));
        let first = source(&doc).expect("writes");
        let base = b"-- a shipped line\nNewMovie()\n".to_vec();
        let once = insert_block(&base, "Twice", &first).expect("appends");
        assert!(once.starts_with(&base), "the shipped bytes stay");
        let mut changed = doc.clone();
        changed.movies[0].particles = 40;
        let second = source(&changed).expect("writes");
        let twice = insert_block(&once, "Twice", &second).expect("replaces");
        assert_eq!(
            String::from_utf8(twice.clone())
                .unwrap()
                .matches("(begin)")
                .count(),
            1,
            "one block remains:\n{}",
            String::from_utf8_lossy(&twice)
        );
        assert!(String::from_utf8_lossy(&twice).contains("SetNumberOfParticles(40)"));
        // Re-inserting the same text is idempotent.
        let again = insert_block(&twice, "Twice", &second).expect("replaces");
        assert_eq!(again, twice);
    }

    #[test]
    fn a_name_the_shipped_scripts_use_is_refused() {
        let base = b"NewMovie()\nEffectSave(\"FireBall\")\n".to_vec();
        let error = insert_block(&base, "FireBall", "block\n").expect_err("refused");
        assert!(error.contains("already an effect"), "{error}");
        // A name that merely shares a prefix is fine.
        assert!(insert_block(&base, "FireBallBig", "block\n").is_ok());
    }

    #[test]
    fn names_are_checked_and_numbers_round_trip() {
        assert!(check_name("good_Name_2").is_ok());
        assert!(check_name("has space").is_err());
        let mut doc = FxDoc::scratch("Name Ok", Some("flare"));
        assert!(source(&doc).is_err());
        doc.name = "NameOk".to_string();
        assert!(source(&doc).is_ok());
        assert_eq!(num(0.1), "0.1000000014901161", "the f32's own value");
        assert_eq!(num(0.5), "0.5");
        assert_eq!(num(f32::NAN), "0");
        assert_eq!(num(-2.5), "-2.5");
    }

    #[test]
    fn a_cycle_in_the_objects_is_refused_by_name() {
        let mut doc = FxDoc::scratch("Cycle", None);
        let child = doc.new_sub_object();
        doc.add_element(0, Element::Sub(child));
        doc.add_element(child, Element::Sub(0));
        let error = source(&doc).expect_err("refused");
        assert!(error.contains("cycle"), "{error}");
        // The same document without the back edge writes.
        doc.remove_element(child, 0);
        assert!(source(&doc).is_ok());
    }

    #[test]
    fn an_object_with_no_movie_is_written_and_loads() {
        let mut doc = FxDoc::scratch("Container", None);
        doc.objects[0].movie = None;
        let child = doc.new_sub_object();
        doc.add_element(child, Element::Billboard("flare".into()));
        doc.add_element(0, Element::Sub(child));
        let back = round_trip(&doc);
        doc.same_effect(&back)
            .expect("a container of sub-objects is a tree too");
    }

    fn corpus_install() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    /// A shipped spell effect copied, written into a scratch mod and loaded again is the same
    /// effect: the writer reproduces the shipped scripts' own data.
    #[test]
    fn corpus_shipped_effects_round_trip_through_the_writer() {
        let Some(install) = corpus_install() else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Ok(art) = sf_render::Art::open(&install, &db) else {
            println!("skip: the install's art does not open");
            return;
        };
        let Ok(library) = crate::spells::cues::load(&install, &db) else {
            println!("skip: the effect library does not load");
            return;
        };
        let mut checked = 0usize;
        let mut problems: Vec<String> = Vec::new();
        for name in [
            "FireBall",
            "WaveFire",
            "CastFire",
            "SparkleSphere",
            "ResolveFire",
            "IceBurst",
            "SimpleHeal",
            "DecalPain",
            "AuraBlack",
            "Teleport",
        ] {
            let Some(object) = library.named(name) else {
                continue;
            };
            let Some(doc) = FxDoc::from_library(&library, object, name) else {
                problems.push(format!("{name}: the library's object does not copy"));
                continue;
            };
            // A name of the probe's own: the shipped effect keeps its registration, and what is
            // looked up after the reload can only be the block that was written.
            let probe = format!("OfProbe{name}");
            let doc = FxDoc {
                name: probe.clone(),
                ..doc
            };
            let block = match source(&doc) {
                Ok(block) => block,
                Err(error) => {
                    problems.push(format!("{name}: {error}"));
                    continue;
                }
            };
            let reloaded = match reload(&|path: &str| art.read(path), block.as_bytes(), &probe) {
                Ok(doc) => doc,
                Err(error) => {
                    problems.push(format!("{name}: {error}"));
                    continue;
                }
            };
            if let Err(difference) = doc.same_effect(&reloaded) {
                problems.push(format!("{name}: {difference}"));
                continue;
            }
            checked += 1;
        }
        println!(
            "{checked} shipped effect{} round-tripped through the writer",
            crate::ui::widgets::plural_suffix(checked)
        );
        assert!(
            problems.is_empty(),
            "{} shipped effect{} did not round-trip: {problems:#?}",
            problems.len(),
            crate::ui::widgets::plural_suffix(problems.len())
        );
        assert!(checked >= 5, "only {checked} effects were checked");
    }

    /// The write into a scratch mod folder leaves every byte of the base alone, and the file
    /// parses.
    #[test]
    fn corpus_the_written_file_keeps_the_base_and_parses() {
        let Some(install) = corpus_install() else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let root = crate::luadata::sources::root(&install);
        let Ok(base) = std::fs::read(root.join(EFFECT_TESTS)) else {
            println!("skip: no {} under {}", EFFECT_TESTS, root.display());
            return;
        };
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Ok(art) = sf_render::Art::open(&install, &db) else {
            println!("skip: the install's art does not open");
            return;
        };
        let dir = std::env::temp_dir().join(format!("of-particles-lua-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let doc = FxDoc::scratch("EditorProbe", Some("effect_spell_flare"));
        let shipped = crate::spells::cues::load(&install, &db).ok();
        let written = write_and_verify(&art, &dir, &root, &doc, shipped.as_ref())
            .expect("the write verifies");
        assert!(written.copied, "the mod had no copy yet");
        let read_back = std::fs::read(&written.file).expect("the file was written");
        assert!(
            read_back.starts_with(&base),
            "the shipped bytes are a prefix of the written file"
        );
        sf_lua::check("object_effect_tests.lua", &read_back).expect("the written file parses");
        // A second save replaces the block and still verifies.
        let written =
            write_and_verify(&art, &dir, &root, &doc, shipped.as_ref()).expect("the second write");
        assert!(!written.copied, "the mod's own copy was patched");
        let second = std::fs::read(&written.file).expect("read");
        assert_eq!(
            second, read_back,
            "writing the same effect twice gives the same bytes"
        );
        // A shipped effect's name is refused by name.
        let mut clash = doc.clone();
        clash.name = "FireBall".to_string();
        let error = write_and_verify(&art, &dir, &root, &clash, shipped.as_ref())
            .expect_err("a shipped name is refused");
        assert!(error.contains("shipped effect's name"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
