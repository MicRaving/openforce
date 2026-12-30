// SPDX-License-Identifier: GPL-3.0-or-later
//! The particle editor's document: one effect as an editable object tree.
//!
//! The structure is the renderer's own (EFFECT-01-03..-07): an [`EffectObject`] holds an optional
//! [`Movie`] (a particle count and its tracks) and a list of [`Element`]s - a billboard, a decal,
//! a mesh, an animated skin, a light, or another object as a sub-object. A [`Track`] carries a
//! [`TrackKind`] and a [`Timing`]. Editing keeps exactly those lists, so a document can be
//! evaluated by [`sf_render::effects::evaluate`] and written back to Lua without a lossy
//! translation in between.
//!
//! **Copying preserves sharing.** A shipped effect reuses sub-objects and track references
//! (`SetPath`, `SetTrailVariable`); [`FxDoc::from_library`] copies the tree reachable from one
//! object and re-points every reference at its copy, so a sub-object drawn twice is still drawn
//! twice and a path table is still one table ([`Copy`] guard: a cycle is copied once).
//!
//! **Length.** The engine takes an effect's length from the record that spawned it (the spell
//! handler's rule). The editor's preview needs one number for the slider and the loop, so it uses
//! the longest time-domain track's end in the tree ([`FxDoc::duration`], EFFECT-01-EDITOR-2);
//! tracks on another clock (a particle's index, the effect's power) contribute nothing.
//!
//! **Comparison.** [`FxDoc::same_effect`] walks two documents by their reference, not by their
//! list indices - the save round trip re-indexes everything - and reports the first difference in
//! the words the panel uses. Rotations compare by the angle between them, so a quaternion written
//! back through the engine's axis-and-angles call is the same rotation.

use std::collections::{BTreeMap, BTreeSet};

use sf_render::effects::library::{restriction, EffectObject, Element, LightElement};
use sf_render::effects::movie::{Dim, Movie, Play, Timing, Track, TrackId, TrackKind, Trail};
use sf_render::effects::{EffectLibrary, ObjectId};

/// Which list of a movie a track sits in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// A frame transform (`AddRotation`, `AddTranslation`, `AddScale`).
    Transform,
    /// The particle colour (`EffectColor`).
    Colour,
    /// The target figure's tint (`EffectTargetColor`).
    TargetColour,
    /// The particle-count factor (`EffectParticleNumbers`).
    Numbers,
    /// A pick among the elements (`EffectChoose`).
    Choose,
    /// The global trail (`EffectGlobalTrail`).
    GlobalTrail,
}

impl Role {
    /// The label the panel shows.
    pub fn label(self) -> &'static str {
        match self {
            Role::Transform => "transform",
            Role::Colour => "colour",
            Role::TargetColour => "target colour",
            Role::Numbers => "particle count",
            Role::Choose => "element picker",
            Role::GlobalTrail => "global trail",
        }
    }

    /// Every role, in the order the panels list them.
    pub const ALL: [Role; 6] = [
        Role::Transform,
        Role::Colour,
        Role::TargetColour,
        Role::Numbers,
        Role::Choose,
        Role::GlobalTrail,
    ];
}

/// One editable effect: the same three lists the shipped library holds, rooted at [`FxDoc::root`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FxDoc {
    /// The effect's name: what `EffectSave` registers it under.
    pub name: String,
    /// The effect objects; [`FxDoc::root`] indexes the one the effect starts from.
    pub objects: Vec<EffectObject>,
    /// The particle movies the objects use.
    pub movies: Vec<Movie>,
    /// The tracks the movies and their path and trail references use.
    pub tracks: Vec<Track>,
    /// The object the effect starts from.
    pub root: ObjectId,
}

impl FxDoc {
    /// A new effect: one object with one looping particle movie and a billboard, so the preview
    /// shows something at once. `billboard` names the mesh the particle draws (a mesh the install
    /// has); without one the document has no element and the panel says to add one.
    pub fn scratch(name: impl Into<String>, billboard: Option<&str>) -> FxDoc {
        let looping = Timing {
            start: 0.0,
            end: 1.0,
            play: Play::Looped,
            ..Timing::default()
        };
        let elements = billboard
            .map(|mesh| Element::Billboard(mesh.to_string()))
            .into_iter()
            .collect();
        FxDoc {
            name: name.into(),
            objects: vec![EffectObject {
                movie: Some(0),
                restriction: restriction::WORLD,
                radius: 1.5,
                elements,
                ..EffectObject::default()
            }],
            movies: vec![Movie {
                particles: 12,
                transforms: vec![0],
                colour: Some(1),
                ..Movie::default()
            }],
            tracks: vec![
                Track {
                    kind: TrackKind::Scale {
                        from: [0.6, 0.6, 0.6],
                        to: [0.25, 0.25, 0.25],
                    },
                    timing: looping,
                },
                Track {
                    kind: TrackKind::Colour {
                        from: [1.0, 0.85, 0.45, 1.0],
                        to: [0.9, 0.25, 0.05, 0.0],
                    },
                    timing: looping,
                },
            ],
            root: 0,
        }
    }

    /// Copy the object tree `object` of a shipped library into a document of its own.
    ///
    /// `None` when the library has no such object. Every sub-object and every referenced track is
    /// copied once and shared by the copies that used it.
    pub fn from_library(
        lib: &EffectLibrary,
        object: ObjectId,
        name: impl Into<String>,
    ) -> Option<FxDoc> {
        lib.objects.get(object)?;
        let mut copier = Copier {
            objects: &lib.objects,
            movies: &lib.movies,
            tracks: &lib.tracks,
            out: FxDoc {
                name: name.into(),
                ..FxDoc::default()
            },
            object_map: BTreeMap::new(),
            movie_map: BTreeMap::new(),
            track_map: BTreeMap::new(),
        };
        let root = copier.copy_object(object)?;
        let mut doc = copier.out;
        doc.root = root;
        Some(doc)
    }

    /// The document without the objects, movies and tracks nothing reachable uses.
    pub fn pruned(&self) -> FxDoc {
        if self.objects.get(self.root).is_none() {
            return FxDoc {
                name: self.name.clone(),
                ..FxDoc::default()
            };
        }
        let mut copier = Copier {
            objects: &self.objects,
            movies: &self.movies,
            tracks: &self.tracks,
            out: FxDoc {
                name: self.name.clone(),
                ..FxDoc::default()
            },
            object_map: BTreeMap::new(),
            movie_map: BTreeMap::new(),
            track_map: BTreeMap::new(),
        };
        match copier.copy_object(self.root) {
            Some(root) => {
                let mut doc = copier.out;
                doc.root = root;
                doc
            }
            None => FxDoc {
                name: self.name.clone(),
                ..FxDoc::default()
            },
        }
    }

    /// The document's lists as a library the renderer's evaluator and the art loader take.
    ///
    /// The registry stays empty: nothing here is looked up by `(effect type, line)`, the caller
    /// already holds the object it wants to play.
    pub fn to_library(&self) -> EffectLibrary {
        let mut library = EffectLibrary::default();
        library.tracks = self.tracks.clone();
        library.movies = self.movies.clone();
        library.objects = self.objects.clone();
        library
    }

    /// The effect's length in seconds: the longest end among the tracks that run on a time clock,
    /// at least a tenth of a second and at most a minute (EFFECT-01-EDITOR-2).
    pub fn duration(&self) -> f32 {
        let mut end = 0.0f32;
        for object in self.objects_in_tree() {
            let Some(movie) = self.movie_of(object) else {
                continue;
            };
            for (_, track) in self.tracks_of(object) {
                if let Some(track) = self.track(track) {
                    if is_time(track.timing.dim) {
                        end = end.max(track.timing.end);
                    }
                }
            }
            // A movie's count factor and trail clocks run on the same span.
            let _ = movie;
        }
        if end > 0.0 {
            end.clamp(0.1, 60.0)
        } else {
            1.0
        }
    }

    /// Every object of the tree, the root first, in a stable order.
    pub fn objects_in_tree(&self) -> Vec<ObjectId> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            out.push(id);
            let Some(object) = self.objects.get(id) else {
                continue;
            };
            for element in &object.elements {
                if let Element::Sub(sub) = element {
                    stack.push(*sub);
                }
            }
        }
        out
    }

    pub fn object(&self, id: ObjectId) -> Option<&EffectObject> {
        self.objects.get(id)
    }

    pub fn object_mut(&mut self, id: ObjectId) -> Option<&mut EffectObject> {
        self.objects.get_mut(id)
    }

    /// The movie an object plays, if it has one.
    pub fn movie_of(&self, object: ObjectId) -> Option<&Movie> {
        let id = self.objects.get(object)?.movie?;
        self.movies.get(id)
    }

    pub fn movie_mut(&mut self, object: ObjectId) -> Option<&mut Movie> {
        let id = self.objects.get(object)?.movie?;
        self.movies.get_mut(id)
    }

    pub fn movie(&self, id: usize) -> Option<&Movie> {
        self.movies.get(id)
    }

    pub fn track(&self, id: TrackId) -> Option<&Track> {
        self.tracks.get(id)
    }

    pub fn track_mut(&mut self, id: TrackId) -> Option<&mut Track> {
        self.tracks.get_mut(id)
    }

    /// Add a movie with one particle and no tracks.
    pub fn new_movie(&mut self) -> usize {
        self.movies.push(Movie {
            particles: 1,
            ..Movie::default()
        });
        self.movies.len().saturating_sub(1)
    }

    /// Add a sub-object with a movie of its own; the caller attaches it with
    /// [`FxDoc::add_element`].
    pub fn new_sub_object(&mut self) -> ObjectId {
        let movie = self.new_movie();
        self.objects.push(EffectObject {
            movie: Some(movie),
            radius: 1.5,
            ..EffectObject::default()
        });
        self.objects.len().saturating_sub(1)
    }

    /// Add an element to an object; the new index, or `None` for an object that is not there.
    pub fn add_element(&mut self, object: ObjectId, element: Element) -> Option<usize> {
        let entry = self.objects.get_mut(object)?;
        entry.elements.push(element);
        Some(entry.elements.len().saturating_sub(1))
    }

    /// Remove one element of an object (a sub-object it pointed at stays in the lists until
    /// [`FxDoc::pruned`] drops it).
    pub fn remove_element(&mut self, object: ObjectId, index: usize) {
        if let Some(entry) = self.objects.get_mut(object) {
            if index < entry.elements.len() {
                entry.elements.remove(index);
            }
        }
    }

    /// Add a track to an object's movie, in `role`; `None` when the object has no movie.
    pub fn add_track(&mut self, object: ObjectId, role: Role, kind: TrackKind) -> Option<TrackId> {
        let timing = Timing::default();
        let movie_id = self.objects.get(object)?.movie?;
        self.tracks.push(Track { kind, timing });
        let track = self.tracks.len().saturating_sub(1);
        let movie = self.movies.get_mut(movie_id)?;
        match role {
            Role::Transform => movie.transforms.push(track),
            Role::Colour => movie.colour = Some(track),
            Role::TargetColour => movie.target_colour = Some(track),
            Role::Numbers => movie.numbers = Some(track),
            Role::Choose => movie.choose = Some(track),
            Role::GlobalTrail => movie.global_trail = Some(track),
        }
        Some(track)
    }

    /// Remove `track` from an object's movie in `role`.
    pub fn remove_track(&mut self, object: ObjectId, role: Role, track: TrackId) {
        let Some(movie_id) = self.objects.get(object).and_then(|o| o.movie) else {
            return;
        };
        let Some(movie) = self.movies.get_mut(movie_id) else {
            return;
        };
        match role {
            Role::Transform => movie.transforms.retain(|t| *t != track),
            Role::Colour => movie.colour = movie.colour.filter(|t| *t != track),
            Role::TargetColour => movie.target_colour = movie.target_colour.filter(|t| *t != track),
            Role::Numbers => movie.numbers = movie.numbers.filter(|t| *t != track),
            Role::Choose => movie.choose = movie.choose.filter(|t| *t != track),
            Role::GlobalTrail => movie.global_trail = movie.global_trail.filter(|t| *t != track),
        }
    }

    /// A movie's tracks with the role each sits in, transforms first in their order.
    pub fn tracks_of(&self, object: ObjectId) -> Vec<(Role, TrackId)> {
        match self.objects.get(object).and_then(|o| o.movie) {
            Some(movie) => self.movie_tracks(movie),
            None => Vec::new(),
        }
    }

    /// A movie's tracks with the role each sits in, transforms first in their order.
    pub fn movie_tracks(&self, id: usize) -> Vec<(Role, TrackId)> {
        let Some(movie) = self.movies.get(id) else {
            return Vec::new();
        };
        let mut out: Vec<(Role, TrackId)> = movie
            .transforms
            .iter()
            .map(|t| (Role::Transform, *t))
            .collect();
        for (role, track) in [
            (Role::Colour, movie.colour),
            (Role::TargetColour, movie.target_colour),
            (Role::Numbers, movie.numbers),
            (Role::Choose, movie.choose),
            (Role::GlobalTrail, movie.global_trail),
        ] {
            if let Some(track) = track {
                out.push((role, track));
            }
        }
        out
    }

    /// Which role `track` plays in an object's movie, `None` when the movie does not use it.
    pub fn role_of(&self, object: ObjectId, track: TrackId) -> Option<Role> {
        self.tracks_of(object)
            .into_iter()
            .find(|(_, t)| *t == track)
            .map(|(role, _)| role)
    }

    /// The first document difference between this effect and `other`, in the panels' words.
    ///
    /// Both documents are walked by their references, so list indices may differ (the loader
    /// numbers tracks in creation order). An empty result means the trees are the same effect.
    pub fn same_effect(&self, other: &FxDoc) -> Result<(), String> {
        let mut seen = BTreeSet::new();
        self.same_object(other, self.root, other.root, "the effect", &mut seen)
    }

    fn same_object(
        &self,
        other: &FxDoc,
        a: ObjectId,
        b: ObjectId,
        path: &str,
        seen: &mut BTreeSet<(usize, usize)>,
    ) -> Result<(), String> {
        if !seen.insert((a, b)) {
            return Ok(());
        }
        let (Some(one), Some(two)) = (self.objects.get(a), other.objects.get(b)) else {
            return Err(format!("{path}: an object is missing on one side"));
        };
        if one.restriction != two.restriction {
            return Err(format!(
                "{path}: restriction {} against {}",
                one.restriction, two.restriction
            ));
        }
        if one.bone != two.bone || one.bone_source != two.bone_source {
            return Err(format!(
                "{path}: bone {} from {} against {} from {}",
                one.bone, one.bone_source, two.bone, two.bone_source
            ));
        }
        if !close(one.radius, two.radius) {
            return Err(format!(
                "{path}: radius {} against {}",
                one.radius, two.radius
            ));
        }
        match (one.movie, two.movie) {
            (Some(one_movie), Some(two_movie)) => {
                self.same_movie(
                    other,
                    one_movie,
                    two_movie,
                    &format!("{path}'s movie"),
                    seen,
                )?;
            }
            (None, None) => {}
            _ => {
                return Err(format!(
                    "{path}: one side has a movie and the other does not"
                ))
            }
        }
        if one.elements.len() != two.elements.len() {
            return Err(format!(
                "{path}: {} element{} against {}",
                one.elements.len(),
                crate::ui::widgets::plural_suffix(one.elements.len()),
                two.elements.len()
            ));
        }
        for (index, (left, right)) in one.elements.iter().zip(&two.elements).enumerate() {
            let here = format!("{path}'s element {index}");
            match (left, right) {
                (Element::Sub(one), Element::Sub(two)) => {
                    self.same_object(other, *one, *two, &here, seen)?;
                }
                (Element::Billboard(one), Element::Billboard(two))
                | (Element::Decal(one), Element::Decal(two))
                | (Element::Mesh(one), Element::Mesh(two))
                | (Element::Skin(one), Element::Skin(two)) => {
                    if one != two {
                        return Err(format!("{here}: '{one}' against '{two}'"));
                    }
                }
                (Element::Light(one), Element::Light(two)) => {
                    same_light(one, two, &here)?;
                }
                _ => return Err(format!("{here}: a different kind of element")),
            }
        }
        Ok(())
    }

    fn same_movie(
        &self,
        other: &FxDoc,
        a: usize,
        b: usize,
        path: &str,
        seen: &mut BTreeSet<(usize, usize)>,
    ) -> Result<(), String> {
        let (Some(one), Some(two)) = (self.movies.get(a), other.movies.get(b)) else {
            return Err(format!("{path}: a movie is missing on one side"));
        };
        if one.particles != two.particles {
            return Err(format!(
                "{path}: {} particle{} against {}",
                one.particles,
                crate::ui::widgets::plural_suffix(one.particles),
                two.particles
            ));
        }
        if one.transforms.len() != two.transforms.len() {
            return Err(format!(
                "{path}: {} transform track{} against {}",
                one.transforms.len(),
                crate::ui::widgets::plural_suffix(one.transforms.len()),
                two.transforms.len()
            ));
        }
        for (index, (left, right)) in one.transforms.iter().zip(&two.transforms).enumerate() {
            self.same_track(
                other,
                *left,
                *right,
                &format!("{path}, transform {index}"),
                seen,
            )?;
        }
        for (role, left, right) in [
            (Role::Colour, one.colour, two.colour),
            (Role::TargetColour, one.target_colour, two.target_colour),
            (Role::Numbers, one.numbers, two.numbers),
            (Role::Choose, one.choose, two.choose),
            (Role::GlobalTrail, one.global_trail, two.global_trail),
        ] {
            match (left, right) {
                (Some(left), Some(right)) => self.same_track(
                    other,
                    left,
                    right,
                    &format!("{path}, {}", role.label()),
                    seen,
                )?,
                (None, None) => {}
                _ => {
                    return Err(format!(
                        "{path}: one side has a {} track and the other does not",
                        role.label()
                    ))
                }
            }
        }
        Ok(())
    }

    // `seen` guards the recursive walk: a malformed document whose path tables reference each
    // other must not recurse forever.
    #[allow(clippy::only_used_in_recursion)]
    fn same_track(
        &self,
        other: &FxDoc,
        a: TrackId,
        b: TrackId,
        path: &str,
        seen: &mut BTreeSet<(usize, usize)>,
    ) -> Result<(), String> {
        let (Some(one), Some(two)) = (self.tracks.get(a), other.tracks.get(b)) else {
            return Err(format!("{path}: a track is missing on one side"));
        };
        same_timing(&one.timing, &two.timing, path, &mut |left, right| {
            self.same_track(other, left, right, path, seen)
        })?;
        match (&one.kind, &two.kind) {
            (
                TrackKind::Rotation {
                    from: one_from,
                    to: one_to,
                    spin: one_spin,
                },
                TrackKind::Rotation {
                    from: two_from,
                    to: two_to,
                    spin: two_spin,
                },
            ) => {
                if one_spin != two_spin {
                    return Err(format!("{path}: a different spin direction"));
                }
                if !same_rotation(*one_from, *two_from) || !same_rotation(*one_to, *two_to) {
                    return Err(format!("{path}: a different rotation"));
                }
            }
            (
                TrackKind::Translation {
                    from: one_from,
                    to: one_to,
                },
                TrackKind::Translation {
                    from: two_from,
                    to: two_to,
                },
            )
            | (
                TrackKind::Scale {
                    from: one_from,
                    to: one_to,
                },
                TrackKind::Scale {
                    from: two_from,
                    to: two_to,
                },
            ) => {
                if !same_vec(*one_from, *two_from) || !same_vec(*one_to, *two_to) {
                    return Err(format!("{path}: a different start or end value"));
                }
            }
            (
                TrackKind::Colour {
                    from: one_from,
                    to: one_to,
                },
                TrackKind::Colour {
                    from: two_from,
                    to: two_to,
                },
            ) => {
                if !same_colour(*one_from, *two_from) || !same_colour(*one_to, *two_to) {
                    return Err(format!("{path}: a different colour"));
                }
            }
            (
                TrackKind::Float {
                    from: one_from,
                    to: one_to,
                },
                TrackKind::Float {
                    from: two_from,
                    to: two_to,
                },
            ) => {
                if !close(*one_from, *two_from) || !close(*one_to, *two_to) {
                    return Err(format!("{path}: a different value range"));
                }
            }
            (TrackKind::Table { points: one }, TrackKind::Table { points: two }) => {
                if one.len() != two.len() {
                    return Err(format!(
                        "{path}: {} keyframe{} against {}",
                        one.len(),
                        crate::ui::widgets::plural_suffix(one.len()),
                        two.len()
                    ));
                }
                for (index, ((one_t, one_v), (two_t, two_v))) in one.iter().zip(two).enumerate() {
                    if !close(*one_t, *two_t) || !close(*one_v, *two_v) {
                        return Err(format!("{path}: keyframe {index} differs"));
                    }
                }
            }
            (TrackKind::Choose, TrackKind::Choose) | (TrackKind::Other, TrackKind::Other) => {}
            _ => return Err(format!("{path}: a different kind of track")),
        }
        Ok(())
    }
}

/// The copies a [`FxDoc`] is built from, with the references re-pointed at the copies.
struct Copier<'a> {
    objects: &'a [EffectObject],
    movies: &'a [Movie],
    tracks: &'a [Track],
    out: FxDoc,
    object_map: BTreeMap<ObjectId, ObjectId>,
    movie_map: BTreeMap<usize, usize>,
    track_map: BTreeMap<TrackId, TrackId>,
}

impl Copier<'_> {
    fn copy_object(&mut self, id: ObjectId) -> Option<ObjectId> {
        if let Some(copy) = self.object_map.get(&id) {
            return Some(*copy);
        }
        let original = self.objects.get(id)?.clone();
        let new_id = self.out.objects.len();
        self.out.objects.push(EffectObject::default());
        self.object_map.insert(id, new_id);
        let movie = original.movie.and_then(|movie| self.copy_movie(movie));
        let mut elements = Vec::with_capacity(original.elements.len());
        for element in &original.elements {
            match element {
                Element::Sub(sub) => {
                    if let Some(copy) = self.copy_object(*sub) {
                        elements.push(Element::Sub(copy));
                    }
                }
                other => elements.push(other.clone()),
            }
        }
        let copy = EffectObject {
            movie,
            elements,
            ..original
        };
        if let Some(slot) = self.out.objects.get_mut(new_id) {
            *slot = copy;
        }
        Some(new_id)
    }

    fn copy_movie(&mut self, id: usize) -> Option<usize> {
        if let Some(copy) = self.movie_map.get(&id) {
            return Some(*copy);
        }
        let original = self.movies.get(id)?.clone();
        let new_id = self.out.movies.len();
        self.out.movies.push(Movie::default());
        self.movie_map.insert(id, new_id);
        let mut copy = original.clone();
        copy.transforms = original
            .transforms
            .iter()
            .filter_map(|track| self.copy_track(*track))
            .collect();
        copy.colour = original.colour.and_then(|track| self.copy_track(track));
        copy.target_colour = original
            .target_colour
            .and_then(|track| self.copy_track(track));
        copy.numbers = original.numbers.and_then(|track| self.copy_track(track));
        copy.choose = original.choose.and_then(|track| self.copy_track(track));
        copy.global_trail = original
            .global_trail
            .and_then(|track| self.copy_track(track));
        if let Some(slot) = self.out.movies.get_mut(new_id) {
            *slot = copy;
        }
        Some(new_id)
    }

    fn copy_track(&mut self, id: TrackId) -> Option<TrackId> {
        if let Some(copy) = self.track_map.get(&id) {
            return Some(*copy);
        }
        let original = self.tracks.get(id)?.clone();
        let new_id = self.out.tracks.len();
        self.out.tracks.push(original.clone());
        self.track_map.insert(id, new_id);
        let mut copy = original;
        if let Trail::Variable(variable) = copy.timing.trail {
            copy.timing.trail = self
                .copy_track(variable)
                .map_or(Trail::Off, Trail::Variable);
        }
        if let Some(table) = copy.timing.table {
            copy.timing.table = self.copy_track(table);
        }
        if let Some(slot) = self.out.tracks.get_mut(new_id) {
            *slot = copy;
        }
        Some(new_id)
    }
}

/// Whether a clock is a time, so a track on it takes part in the effect's length.
pub fn is_time(dim: Dim) -> bool {
    matches!(
        dim,
        Dim::Time | Dim::TimeToEnd | Dim::TimeScaled | Dim::TimeAbsolute
    )
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-4 * a.abs().max(b.abs()).max(1.0)
}

fn same_vec(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| close(*x, y))
}

fn same_colour(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| close(*x, y))
}

/// Whether two quaternions are the same rotation: equal as they stand or with every component
/// negated (`q` and `-q` are one rotation). A thousandth of a component is a sixth of a degree,
/// which covers the text round trip and the engine's wrap of an angle past a half turn.
fn same_rotation(a: [f32; 4], b: [f32; 4]) -> bool {
    let near = |sign: f32| a.iter().zip(b).all(|(x, y)| (x - sign * y).abs() <= 1e-3);
    near(1.0) || near(-1.0)
}

fn same_light(a: &LightElement, b: &LightElement, path: &str) -> Result<(), String> {
    if !close(a.near, b.near) || !close(a.far, b.far) {
        return Err(format!(
            "{path}: a reach of {}..{} against {}..{}",
            a.near, a.far, b.near, b.far
        ));
    }
    if !same_vec(a.ambient, b.ambient) || !same_vec(a.directed, b.directed) {
        return Err(format!("{path}: a different light colour"));
    }
    Ok(())
}

/// Compare two timings, following a path table and a variable trail by reference.
fn same_timing(
    one: &Timing,
    two: &Timing,
    path: &str,
    follow: &mut dyn FnMut(TrackId, TrackId) -> Result<(), String>,
) -> Result<(), String> {
    if !close(one.start, two.start) || !close(one.end, two.end) {
        return Err(format!(
            "{path}: the range {}..{} against {}..{}",
            one.start, one.end, two.start, two.end
        ));
    }
    if one.play != two.play {
        return Err(format!("{path}: a different play mode"));
    }
    if one.shape != two.shape {
        return Err(format!("{path}: a different curve"));
    }
    if one.dim != two.dim {
        return Err(format!("{path}: a different clock"));
    }
    match (one.trail, two.trail) {
        (Trail::Off, Trail::Off) => {}
        (Trail::Constant(a), Trail::Constant(b)) => {
            if !close(a, b) {
                return Err(format!("{path}: a trail of {a} against {b}"));
            }
        }
        (Trail::Variable(a), Trail::Variable(b)) => follow(a, b)?,
        _ => return Err(format!("{path}: a different trail")),
    }
    match (one.table, two.table) {
        (Some(a), Some(b)) => follow(a, b),
        (None, None) => Ok(()),
        _ => Err(format!(
            "{path}: one side has a path table and the other does not"
        )),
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
    use super::*;
    use sf_render::effects::movie::axis_angle;
    use std::f32::consts::PI;

    fn library_with(
        objects: Vec<EffectObject>,
        movies: Vec<Movie>,
        tracks: Vec<Track>,
    ) -> EffectLibrary {
        let mut library = EffectLibrary::default();
        library.tracks = tracks;
        library.movies = movies;
        library.objects = objects;
        library
    }

    #[test]
    fn a_scratch_effect_plays_for_its_tracks_span() {
        let doc = FxDoc::scratch("Ember", Some("effect_spell_flare"));
        assert_eq!(doc.duration(), 1.0);
        assert_eq!(doc.objects_in_tree(), vec![0]);
        assert!(doc.same_effect(&doc).is_ok());
        // The scratch effect is a movie with one scale and one colour track.
        let roles: Vec<Role> = doc.tracks_of(0).into_iter().map(|(r, _)| r).collect();
        assert_eq!(roles, vec![Role::Transform, Role::Colour]);
    }

    #[test]
    fn copying_a_library_tree_keeps_shared_sub_objects_and_references() {
        // A parent with a path table, a transform that uses it, and the same sub-object twice.
        let path = Track {
            kind: TrackKind::Table {
                points: vec![(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)],
            },
            timing: Timing::default(),
        };
        let transform = Track {
            kind: TrackKind::Translation {
                from: [0.0; 3],
                to: [0.0, 0.0, 2.0],
            },
            timing: Timing {
                table: Some(0),
                ..Timing::default()
            },
        };
        let child = EffectObject {
            movie: None,
            elements: vec![Element::Billboard("spark".into())],
            ..EffectObject::default()
        };
        let parent = EffectObject {
            movie: Some(0),
            restriction: restriction::WORLD,
            elements: vec![Element::Sub(1), Element::Sub(1)],
            ..EffectObject::default()
        };
        let lib = library_with(
            vec![parent, child],
            vec![Movie {
                particles: 3,
                transforms: vec![1],
                ..Movie::default()
            }],
            vec![path, transform],
        );
        let doc = FxDoc::from_library(&lib, 0, "Copied").expect("object 0 copies");
        assert_eq!(doc.objects.len(), 2, "the sub-object is copied once");
        assert_eq!(doc.tracks.len(), 2);
        // Both sub elements point at the one copy.
        assert_eq!(
            doc.objects[0].elements,
            vec![Element::Sub(1), Element::Sub(1)]
        );
        // The transform's table points at the copied table, and the table's points came along.
        let transform = doc
            .tracks
            .iter()
            .find(|track| matches!(track.kind, TrackKind::Translation { .. }))
            .expect("the translation copied");
        let table = transform.timing.table.expect("the table was re-pointed");
        assert_eq!(
            doc.tracks[table].kind,
            TrackKind::Table {
                points: vec![(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]
            }
        );
        assert!(doc.same_effect(&doc).is_ok());
    }

    #[test]
    fn a_cycled_sub_object_is_copied_once_and_not_walked_forever() {
        // A sub-object pointing back at its parent: the library is malformed, the copy is not a
        // hang (the guard returns the copy already mapped).
        let parent = EffectObject {
            movie: None,
            elements: vec![Element::Sub(1)],
            ..EffectObject::default()
        };
        let child = EffectObject {
            movie: None,
            elements: vec![Element::Sub(0)],
            ..EffectObject::default()
        };
        let lib = library_with(vec![parent, child], Vec::new(), Vec::new());
        let doc = FxDoc::from_library(&lib, 0, "Cycle").expect("copies");
        assert_eq!(doc.objects.len(), 2);
        assert_eq!(doc.objects_in_tree().len(), 2);
        assert_eq!(doc.duration(), 1.0, "no time track: the editor's floor");
    }

    #[test]
    fn pruning_drops_what_nothing_reaches_and_keeps_the_tree() {
        let mut doc = FxDoc::scratch("Pruned", Some("flare"));
        let orphan = doc.new_sub_object();
        assert_eq!(orphan, 1);
        assert_eq!(doc.objects.len(), 2);
        let pruned = doc.pruned();
        assert_eq!(pruned.objects.len(), 1);
        assert_eq!(pruned.movies.len(), 1);
        assert_eq!(pruned.tracks.len(), 2);
        assert!(
            pruned.same_effect(&doc).is_ok(),
            "the reachable tree is the same"
        );
        // Removing a sub-object element and pruning drops the sub-object.
        let child = doc.new_sub_object();
        doc.add_element(0, Element::Sub(child));
        assert_eq!(doc.pruned().objects.len(), 2);
        doc.remove_element(0, doc.objects[0].elements.len() - 1);
        assert_eq!(doc.pruned().objects.len(), 1);
    }

    #[test]
    fn a_difference_is_named_where_it_is() {
        let doc = FxDoc::scratch("A", Some("flare"));
        let mut other = doc.clone();
        other.movies[0].particles = 30;
        let error = doc.same_effect(&other).expect_err("differs");
        assert!(error.contains("particle"), "{error}");
        let mut third = doc.clone();
        third.objects[0].radius = 4.0;
        let error = doc.same_effect(&third).expect_err("differs");
        assert!(error.contains("radius"), "{error}");
        let mut fourth = doc.clone();
        if let Some(track) = fourth.tracks.get_mut(1) {
            track.kind = TrackKind::Colour {
                from: [0.0; 4],
                to: [0.0; 4],
            };
        }
        let error = doc.same_effect(&fourth).expect_err("differs");
        assert!(error.contains("colour"), "{error}");
    }

    #[test]
    fn a_rotation_that_moved_a_whole_turn_is_still_the_same_rotation() {
        // 30 degrees about z, and the same rotation written as its negative quaternion.
        let q = axis_angle([0.0, 0.0, 1.0], PI / 6.0);
        assert!(same_rotation(q, q));
        assert!(same_rotation(q, q.map(|v| -v)), "q and -q are one rotation");
        let other = axis_angle([0.0, 0.0, 1.0], PI / 6.0 + 0.2);
        assert!(!same_rotation(q, other));
    }

    #[test]
    fn roles_and_removal_follow_the_movie() {
        let mut doc = FxDoc::scratch("Roles", Some("flare"));
        let colour = doc.tracks_of(0)[1].1;
        assert_eq!(doc.role_of(0, colour), Some(Role::Colour));
        doc.remove_track(0, Role::Colour, colour);
        assert!(doc.movie_of(0).expect("movie").colour.is_none());
        assert_eq!(doc.role_of(0, colour), None);
        // A second colour track replaces the first (a movie holds one).
        let first = doc.add_track(
            0,
            Role::Colour,
            TrackKind::Colour {
                from: [1.0; 4],
                to: [0.0; 4],
            },
        );
        let second = doc.add_track(
            0,
            Role::Colour,
            TrackKind::Colour {
                from: [0.5; 4],
                to: [0.5; 4],
            },
        );
        assert!(first.is_some() && second.is_some());
        assert_eq!(doc.movie_of(0).expect("movie").colour, second);
    }

    #[test]
    fn an_effect_without_objects_prunes_to_an_empty_document() {
        let doc = FxDoc {
            name: "gone".to_string(),
            root: 7,
            ..FxDoc::default()
        };
        let pruned = doc.pruned();
        assert!(pruned.objects.is_empty());
        assert_eq!(pruned.name, "gone");
    }
}
