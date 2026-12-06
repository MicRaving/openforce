// SPDX-License-Identifier: GPL-3.0-or-later
//! Figures and multi-part rigid models as renderer meshes (`SF2-RENDER-FIGURE`).
//!
//! A [`Look`] is one body with the parts hung on it, flattened into **one** skinned mesh: the body
//! and every part with its own skeleton (a hero's head and hair) are skinned parts with one palette
//! each; a part on an attachment slot (weapon, shield, helmet, shoulder pad) is a rigid part with a
//! one-matrix palette, `bone world * translate(offset)` (`SF2-ASSETS-ASSEMBLY`). The renderer's
//! compute skinner poses all of them. Every position, normal and matrix goes through
//! [`Sf2Basis`]; nothing is converted here.
//!
//! [`FigureLibrary`] caches looks and textures; [`FigureStage`] remembers which scene meshes hold
//! a look in a colour, so every further figure of it shares the materials.

use std::collections::BTreeMap;
use std::sync::Arc;

use sf2_assets::ams::{AnimSet, Select};
use sf2_assets::assemble::{slot_name, Assembly, ResolvedPart, UnitParts};
use sf2_assets::draw::{ModelData, ModelMaterial};
use sf2_assets::drs::Drs;
use sf2_assets::figure::{Figure, Pose};
use sf2_assets::math;
use sf2_assets::ska::{self, Clip, ClipBinding, LocalPose};
use sf2_assets::srrd::Srrd;
use sf2_assets::visjob;
use sf_render::error::{err, ErrorKind, R};
use sf_render::skinning::{PartPose, SkinPose, SkinSource, PART_COLLAPSED, PART_SKINNED};
use sf_render::{
    Mat4, Material, Mesh, MeshUpdate, Node, NodeKind, Scene, SkinVertex, SubMeshRange, TextureData,
    Vertex,
};

use crate::basis::Sf2Basis;
use crate::material::{figure_material, ReadFile, TextureCache};
use crate::team::{Palette, TeamColours};

/// The most vertices one look may hold (the largest shipped figure has under 20,000).
const MAX_VERTICES: usize = 1 << 20;

/// An SF2 matrix (row-major, translation in column 3) as the skinner's palette entry: transposed
/// into the renderer's column-major form, then through [`Sf2Basis::skin_matrix`].
#[must_use]
pub fn palette_matrix(m: &math::Mat4) -> Mat4 {
    let mut columns = [[0.0f32; 4]; 4];
    for (r, row) in m.iter().enumerate() {
        for (column, value) in columns.iter_mut().zip(row) {
            if let Some(slot) = column.get_mut(r) {
                *slot = *value;
            }
        }
    }
    Sf2Basis::skin_matrix(Mat4(columns))
}

/// What identifies a look: the figure that names the animation set, the body and the parts in
/// database order. The player colour is not part of it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LookKey {
    /// The figure whose `.ams` animates the body.
    pub animation_figure: String,
    /// The body model.
    pub body: String,
    /// `(slot, model)` of every other part.
    pub parts: Vec<(u16, String)>,
}

impl LookKey {
    /// The key of a unit. `animation_figure` is the unit record's figure path; empty means the
    /// body itself.
    ///
    /// # Errors
    ///
    /// A unit without a body.
    pub fn of(unit: &UnitParts, animation_figure: &str) -> R<Self> {
        let body = unit.body.clone().ok_or_else(|| {
            err(
                ErrorKind::Schema,
                format!("unit {} '{}' has no body model", unit.id, unit.name),
            )
        })?;
        let animation_figure = if animation_figure.is_empty() {
            body.clone()
        } else {
            animation_figure.to_string()
        };
        Ok(Self {
            animation_figure,
            body,
            parts: unit
                .parts
                .iter()
                .map(|p| (p.slot, p.model.clone()))
                .collect(),
        })
    }

    /// The key of a rigid model of several files ([`Look::rigid`]).
    ///
    /// # Errors
    ///
    /// No file named.
    pub fn rigid(models: &[String]) -> R<Self> {
        let (body, rest) = models
            .split_first()
            .ok_or_else(|| err(ErrorKind::Schema, "a rigid model names no file"))?;
        Ok(Self {
            animation_figure: String::new(),
            body: body.clone(),
            parts: rest.iter().map(|m| (0, m.clone())).collect(),
        })
    }
}

#[derive(Debug)]
enum Motive {
    /// Posed by the clip through its own skeleton.
    Skinned(Box<Figure>),
    /// Hung on a bone of the body.
    Rigid(ResolvedPart),
    /// Listed, but with no bone to hang on: not drawn.
    Hidden,
    /// A model without a skeleton to pose it (a building, a prop): drawn as stored, at the
    /// figure's origin.
    Static,
}

#[derive(Debug)]
struct Part {
    motive: Motive,
    /// Matrices the part owns in the palette.
    bones: usize,
}

/// A body with its parts, ready to pose.
#[derive(Debug)]
pub struct Look {
    key: LookKey,
    /// The body first.
    parts: Vec<Part>,
    set: Option<AnimSet>,
    assembly: Assembly,
    source: Arc<SkinSource>,
    indices: Vec<u32>,
    submeshes: Vec<SubMeshRange>,
    /// The sub-meshes' materials with the folder their textures are in.
    materials: Vec<(String, ModelMaterial)>,
    notes: Vec<String>,
}

/// A clip resolved against every skinned part of a look; build it once with [`Look::bind`].
#[derive(Debug)]
pub struct LookBinding(Vec<Option<ClipBinding>>);

/// The local poses of a look's skinned parts at one moment ([`Look::locals`]).
#[derive(Debug, Clone, PartialEq)]
pub struct LookLocals(Vec<Option<Vec<LocalPose>>>);

impl LookLocals {
    /// Blend two moments bone by bone: `t = 0` is `from`, `t = 1` is `to`. A part only one side
    /// poses keeps that side.
    #[must_use]
    pub fn blend(from: &Self, to: &Self, t: f32) -> Self {
        Self(
            (0..from.0.len().max(to.0.len()))
                .map(|i| {
                    let side = |l: &Self| l.0.get(i).and_then(Clone::clone);
                    match (side(from), side(to)) {
                        (Some(a), Some(b)) => Some(ska::blend(&a, &b, t)),
                        (a, b) => b.or(a),
                    }
                })
                .collect(),
        )
    }
}

/// A moment of a clip.
#[derive(Debug, Clone, Copy)]
pub struct Motion<'a> {
    /// The clip.
    pub clip: &'a Clip,
    /// The clip bound to the look ([`Look::bind`]).
    pub binding: &'a LookBinding,
    /// The fraction of the duration, `0..=1`; a looping caller wraps its time first.
    pub t: f32,
    /// Whether the last key blends into the first.
    pub looping: bool,
}

/// One drawn model as read from the mount.
struct Loaded {
    data: ModelData,
    figure: Option<Figure>,
}

fn load_model(read: &ReadFile<'_>, model: &str) -> R<Loaded> {
    let path = format!("{model}.drs");
    let bytes =
        read(&path).ok_or_else(|| err(ErrorKind::Io, format!("{path} is not in the mount")))?;
    let bad = |e: sf2_assets::Error| err(ErrorKind::Parse, format!("{path}: {e}"));
    let (figure, rigid) = if Srrd::is_srrd(&bytes) {
        let srrd = Srrd::parse(&bytes).map_err(bad)?;
        let figure = Figure::from_srrd(&srrd);
        let rigid = figure
            .is_none()
            .then(|| ModelData::from_rigid_srrd(model, &srrd))
            .flatten();
        (figure, rigid)
    } else {
        let drs = Drs::parse(&bytes).map_err(bad)?;
        let figure = Figure::from_drs(&drs);
        let rigid = figure
            .is_none()
            .then(|| ModelData::from_rigid(model, &drs))
            .flatten();
        (figure, rigid)
    };
    let data = match (&figure, rigid) {
        (Some(figure), _) => ModelData::from_figure(model, figure),
        (None, Some(data)) => data,
        (None, None) => {
            return Err(err(
                ErrorKind::Parse,
                format!("{path} holds no mesh to draw"),
            ))
        }
    };
    Ok(Loaded { data, figure })
}

fn folder(model: &str) -> String {
    model
        .rsplit_once(['/', '\\'])
        .map_or("", |(folder, _)| folder)
        .to_string()
}

/// The flat arrays a look is gathered into.
#[derive(Default)]
struct Gather {
    vertices: Vec<Vertex>,
    skins: Vec<(u16, Option<SkinVertex>)>,
    indices: Vec<u32>,
    submeshes: Vec<SubMeshRange>,
    materials: Vec<(String, ModelMaterial)>,
}

impl Gather {
    fn add(&mut self, part: u16, data: &ModelData, motive: &Motive) -> R<()> {
        let first = self.vertices.len();
        if first.saturating_add(data.positions.len()) > MAX_VERTICES {
            return Err(err(ErrorKind::Limit, "a look with too many vertices"));
        }
        let base = u32::try_from(first).unwrap_or(u32::MAX);
        for ((position, normal), uv) in data.positions.iter().zip(&data.normals).zip(&data.uvs) {
            self.vertices.push(Vertex {
                position: Sf2Basis::skin_input(*position),
                normal: Sf2Basis::skin_input(*normal),
                uv: *uv,
            });
        }
        for i in 0..data.positions.len() {
            let skin = match motive {
                Motive::Skinned(_) => {
                    data.skin
                        .as_ref()
                        .and_then(|s| s.get(i))
                        .map(|s| SkinVertex {
                            bone: s.bones,
                            weight: s.weights,
                        })
                }
                Motive::Rigid(_) => Some(SkinVertex {
                    bone: [0; 4],
                    weight: [1.0, 0.0, 0.0, 0.0],
                }),
                Motive::Hidden | Motive::Static => None,
            };
            self.skins.push((part, skin));
        }
        let first_index = self.indices.len();
        self.indices
            .extend(data.indices.iter().map(|i| i.saturating_add(base)));
        let folder = folder(&data.name);
        for sub in &data.submeshes {
            let Some(material) = data.materials.get(sub.material) else {
                continue;
            };
            self.submeshes.push(SubMeshRange {
                first_index: first_index + sub.first_index as usize,
                index_count: sub.index_count as usize,
                material: self.materials.len(),
            });
            self.materials.push((folder.clone(), material.clone()));
        }
        Ok(())
    }
}

impl Look {
    /// Read a rigid model of one or more files standing on one origin (a building's parts).
    /// Everything is drawn as stored; nothing is animated.
    ///
    /// # Errors
    ///
    /// No model named, or one that is missing or unreadable.
    pub fn rigid(read: &ReadFile<'_>, models: &[String]) -> R<Self> {
        let key = LookKey::rigid(models)?;
        let pieces = models
            .iter()
            .map(|model| Ok((load_model(read, model)?.data, Motive::Static)))
            .collect::<R<Vec<_>>>()?;
        let assembly = Assembly::resolve(UnitParts::default(), None);
        Self::build(key, None, assembly, pieces, Vec::new())
    }

    /// Read a unit's models and animation set. A unit whose body has no skeleton (a fountain
    /// listed as a unit) is drawn as stored.
    ///
    /// A part whose file is missing or whose slot the animation set does not place is left out and
    /// said so in [`Look::notes`]; the figure is still drawn.
    ///
    /// # Errors
    ///
    /// A unit without a body, or a body that is missing or unreadable.
    pub fn load(read: &ReadFile<'_>, unit: &UnitParts, animation_figure: &str) -> R<Self> {
        let key = LookKey::of(unit, animation_figure)?;
        let body = load_model(read, &key.body)?;
        let mut notes = Vec::new();
        let set = [&key.animation_figure, &key.body]
            .into_iter()
            .find_map(|figure| read(&format!("{figure}.ams")))
            .map(|bytes| AnimSet::parse(&bytes));
        if set.is_none() {
            notes.push(format!("{}: no animation set", key.animation_figure));
        }
        let mut assembly = Assembly::resolve(unit.clone(), set.as_ref());
        let motive = match body.figure {
            Some(figure) => {
                assembly.bind_bones(&figure.skeleton);
                Motive::Skinned(Box::new(figure))
            }
            None => Motive::Static,
        };
        let mut pieces = vec![(body.data, motive)];
        for resolved in assembly.parts.clone() {
            let loaded = match load_model(read, &resolved.model) {
                Ok(loaded) => loaded,
                Err(error) => {
                    notes.push(format!("part {} left out: {error}", resolved.model));
                    continue;
                }
            };
            let attached = slot_name(resolved.slot).is_some();
            let motive = match loaded.figure {
                _ if attached && resolved.bone_index.is_some() => Motive::Rigid(resolved),
                Some(figure) if !attached => Motive::Skinned(Box::new(figure)),
                _ => {
                    notes.push(format!(
                        "part {} on slot {} has no bone: hidden",
                        resolved.model, resolved.slot
                    ));
                    Motive::Hidden
                }
            };
            pieces.push((loaded.data, motive));
        }
        Self::build(key, set, assembly, pieces, notes)
    }

    /// Flatten the pieces (the body first) into one skinned mesh.
    fn build(
        key: LookKey,
        set: Option<AnimSet>,
        assembly: Assembly,
        pieces: Vec<(ModelData, Motive)>,
        notes: Vec<String>,
    ) -> R<Self> {
        let mut gather = Gather::default();
        let mut parts = Vec::with_capacity(pieces.len());
        for (data, motive) in pieces {
            let index = u16::try_from(parts.len())
                .map_err(|_| err(ErrorKind::Limit, "a look with too many parts"))?;
            gather.add(index, &data, &motive)?;
            let bones = match &motive {
                Motive::Skinned(figure) => figure.skeleton.len(),
                Motive::Rigid(_) => 1,
                Motive::Hidden | Motive::Static => 0,
            };
            parts.push(Part { motive, bones });
        }
        let counts: Vec<usize> = parts.iter().map(|p| p.bones).collect();
        let skins = &gather.skins;
        let source = SkinSource::new(
            &gather.vertices,
            |i| skins.get(i).copied().unwrap_or((0, None)),
            &counts,
        );
        Ok(Self {
            key,
            parts,
            set,
            assembly,
            source: Arc::new(source),
            indices: gather.indices,
            submeshes: gather.submeshes,
            materials: gather.materials,
            notes,
        })
    }

    /// What the look was built from.
    #[must_use]
    pub fn key(&self) -> &LookKey {
        &self.key
    }

    /// The body, when it has a skeleton.
    #[must_use]
    pub fn body(&self) -> Option<&Figure> {
        match self.parts.first().map(|p| &p.motive) {
            Some(Motive::Skinned(figure)) => Some(figure),
            _ => None,
        }
    }

    /// The animation set, when the look has one.
    #[must_use]
    pub fn animation_set(&self) -> Option<&AnimSet> {
        self.set.as_ref()
    }

    /// Parts left out or hidden, in words.
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// Vertices of the flattened mesh.
    #[must_use]
    pub fn vertex_count(&self) -> usize {
        self.source.vertex_count()
    }

    /// Parts including the body.
    #[must_use]
    pub fn part_count(&self) -> usize {
        self.parts.len()
    }

    /// The material records of the sub-meshes, with the folder their textures are in.
    #[must_use]
    pub fn materials(&self) -> &[(String, ModelMaterial)] {
        &self.materials
    }

    /// The idle clip of the animation set for a weapon class (`SF2-ASSETS-SELECT`): the heaviest
    /// variant of the peaceful idle, else the set's default idle. `None` when there is no set or
    /// it names no idle.
    ///
    /// # Errors
    ///
    /// A named clip that is missing or does not read.
    pub fn idle_clip(&self, read: &ReadFile<'_>, weapon: Option<u32>) -> R<Option<Clip>> {
        let Some(set) = &self.set else {
            return Ok(None);
        };
        let select = Select {
            job: visjob::IDLE,
            weapon,
            ..Select::default()
        };
        let variant = set
            .select(&select)
            .and_then(|chosen| {
                chosen
                    .variants
                    .iter()
                    .rev()
                    .max_by_key(|v| v.weight.unwrap_or(0))
            })
            .or_else(|| set.default_variant(visjob::IDLE));
        let Some(variant) = variant else {
            return Ok(None);
        };
        let mut path = variant.path.replace('\\', "/");
        while let Some(rest) = path.strip_prefix("./") {
            path = rest.to_string();
        }
        let bytes =
            read(&path).ok_or_else(|| err(ErrorKind::Io, format!("{path} is not in the mount")))?;
        Clip::read(&bytes)
            .map(Some)
            .map_err(|e| err(ErrorKind::Parse, format!("{path}: {e}")))
    }

    /// Resolve a clip's tracks against every skinned part, by bone-name hash.
    #[must_use]
    pub fn bind(&self, clip: &Clip) -> LookBinding {
        LookBinding(
            self.parts
                .iter()
                .map(|part| match &part.motive {
                    Motive::Skinned(figure) => Some(clip.bind(&figure.skeleton)),
                    _ => None,
                })
                .collect(),
        )
    }

    /// The local pose of every skinned part at a moment of a clip: the level two moments are
    /// blended at ([`LookLocals::blend`]).
    #[must_use]
    pub fn locals(&self, motion: Motion<'_>) -> LookLocals {
        LookLocals(
            self.parts
                .iter()
                .enumerate()
                .map(|(index, part)| match &part.motive {
                    Motive::Skinned(figure) => {
                        let binding = motion.binding.0.get(index)?.as_ref()?;
                        Some(figure.local_pose(motion.clip, binding, motion.t, motion.looping))
                    }
                    _ => None,
                })
                .collect(),
        )
    }

    /// The bone matrices of one skinned part under `locals` (the bind pose without them).
    fn posed(figure: &Figure, locals: Option<&LookLocals>, index: usize) -> Pose {
        match locals.and_then(|l| l.0.get(index)?.as_ref()) {
            Some(locals) => figure.world_from_locals(locals),
            None => figure.pose(None, 0.0, false),
        }
    }

    /// The body's bone matrices in model space under `locals`; `None` for a body without a
    /// skeleton.
    #[must_use]
    pub fn body_pose(&self, locals: Option<&LookLocals>) -> Option<Pose> {
        self.body().map(|figure| Self::posed(figure, locals, 0))
    }

    /// The pose for the skinner: every skinned part posed by `motion` (the bind pose without one),
    /// rigid parts on the posed body's bones, turned to face the ground direction `heading` and
    /// scaled.
    #[must_use]
    pub fn pose(&self, motion: Option<Motion<'_>>, heading: (f32, f32), scale: f32) -> SkinPose {
        self.pose_locals(motion.map(|m| self.locals(m)).as_ref(), heading, scale)
    }

    /// [`Look::pose`] from local poses already taken (and perhaps blended).
    #[must_use]
    pub fn pose_locals(
        &self,
        locals: Option<&LookLocals>,
        heading: (f32, f32),
        scale: f32,
    ) -> SkinPose {
        let body = self.body_pose(locals);
        let mut palette = Vec::new();
        let mut parts = Vec::with_capacity(self.parts.len());
        for (index, part) in self.parts.iter().enumerate() {
            let first = u32::try_from(palette.len()).unwrap_or(u32::MAX);
            let mode = match &part.motive {
                Motive::Skinned(figure) => {
                    let own;
                    let pose = match (&body, index) {
                        (Some(body), 0) => body,
                        _ => {
                            own = Self::posed(figure, locals, index);
                            &own
                        }
                    };
                    palette.extend(figure.skin_matrices(pose).iter().map(palette_matrix));
                    PART_SKINNED
                }
                Motive::Rigid(resolved) => {
                    let bones = body.as_ref().map_or(&[][..], |pose| &pose.bones);
                    palette.push(palette_matrix(&self.assembly.part_matrix(resolved, bones)));
                    PART_SKINNED
                }
                Motive::Hidden => PART_COLLAPSED,
                Motive::Static => 0,
            };
            parts.push(PartPose {
                palette: first,
                bones: u32::try_from(part.bones).unwrap_or(0),
                mode,
            });
        }
        SkinPose {
            source: Arc::clone(&self.source),
            palette,
            parts,
            turn: Sf2Basis::turn_for_heading(heading.0, heading.1),
            scale,
            cloth: None,
        }
    }

    /// The renderer mesh with the vertices of `pose` (what the GPU skinner will write too), its
    /// sub-meshes numbering the look's own materials.
    #[must_use]
    pub fn mesh(&self, pose: &SkinPose) -> Mesh {
        Mesh {
            name: self.key.body.clone(),
            vertices: pose.cpu_vertices(),
            indices: self.indices.clone(),
            submeshes: self.submeshes.clone(),
            skin: None,
        }
    }
}

/// Looks and textures made so far.
#[derive(Debug)]
pub struct FigureLibrary {
    teams: TeamColours,
    palette: Palette,
    textures: TextureCache,
    looks: BTreeMap<LookKey, Arc<Look>>,
    notes: Vec<String>,
}

/// The scene meshes already holding a look in a colour. One per [`Scene`].
#[derive(Debug, Default)]
pub struct FigureStage {
    meshes: BTreeMap<(LookKey, Option<u8>), usize>,
}

/// Where a figure stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Its feet, in SF2 world coordinates.
    pub position: [f32; 3],
}

/// A figure put into a scene.
#[derive(Debug)]
pub struct Spawned {
    /// Its node.
    pub node: usize,
    /// Its mesh, the target of its pose updates.
    pub mesh: usize,
    /// The first pose for [`sf_render::GpuRenderer::apply_mesh_update`].
    pub update: MeshUpdate,
}

impl FigureLibrary {
    /// A library painting in the colours of `teams`.
    #[must_use]
    pub fn new(teams: TeamColours, palette: Palette) -> Self {
        Self {
            teams,
            palette,
            textures: TextureCache::default(),
            looks: BTreeMap::new(),
            notes: Vec::new(),
        }
    }

    /// The texture cache.
    #[must_use]
    pub fn textures(&self) -> &TextureCache {
        &self.textures
    }

    /// Missing textures and the like, each said once.
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// The look of a unit, loaded once.
    ///
    /// # Errors
    ///
    /// What [`Look::load`] refuses.
    pub fn look(
        &mut self,
        read: &ReadFile<'_>,
        unit: &UnitParts,
        animation_figure: &str,
    ) -> R<Arc<Look>> {
        let key = LookKey::of(unit, animation_figure)?;
        if let Some(look) = self.looks.get(&key) {
            return Ok(Arc::clone(look));
        }
        let look = Arc::new(Look::load(read, unit, animation_figure)?);
        self.looks.insert(key, Arc::clone(&look));
        Ok(look)
    }

    /// The look of a rigid model ([`Look::rigid`]), loaded once.
    ///
    /// # Errors
    ///
    /// What [`Look::rigid`] refuses.
    pub fn rigid_look(&mut self, read: &ReadFile<'_>, models: &[String]) -> R<Arc<Look>> {
        let key = LookKey::rigid(models)?;
        if let Some(look) = self.looks.get(&key) {
            return Ok(Arc::clone(look));
        }
        let look = Arc::new(Look::rigid(read, models)?);
        self.looks.insert(key, Arc::clone(&look));
        Ok(look)
    }

    /// The materials and textures of a look in a player colour slot (`None`: unpainted).
    ///
    /// # Errors
    ///
    /// A slot the colour table does not hold, or a texture that does not decode.
    pub fn materials(
        &mut self,
        read: &ReadFile<'_>,
        look: &Look,
        colour: Option<u8>,
    ) -> R<(Vec<Material>, Vec<TextureData>)> {
        let team = colour
            .map(|slot| {
                self.teams.colour(slot, self.palette).ok_or_else(|| {
                    err(
                        ErrorKind::Schema,
                        format!("there is no player colour {slot}"),
                    )
                })
            })
            .transpose()?;
        let mut materials = Vec::with_capacity(look.materials.len());
        let mut textures: Vec<TextureData> = Vec::new();
        let mut used: BTreeMap<(String, Option<String>), Option<usize>> = BTreeMap::new();
        for (dir, record) in &look.materials {
            let name = record.colour.clone();
            let shared = (
                format!("{dir}/{}", name.as_deref().unwrap_or("")),
                record.specular.clone(),
            );
            let slot = match used.get(&shared) {
                Some(slot) => *slot,
                None => {
                    let texture = self.textures.colour_map(read, dir, record, team)?;
                    if texture.is_none() {
                        let note = format!(
                            "{}: material {:#06x} has no colour texture '{}'",
                            look.key.body,
                            record.class,
                            name.as_deref().unwrap_or("(none named)")
                        );
                        if !self.notes.contains(&note) {
                            self.notes.push(note);
                        }
                    }
                    let slot = texture.map(|t| {
                        textures.push(t);
                        textures.len() - 1
                    });
                    used.insert(shared, slot);
                    slot
                }
            };
            materials.push(figure_material(name, slot));
        }
        Ok((materials, textures))
    }

    /// Put one figure into `scene`: a mesh of its own (the skinner writes each figure's vertices)
    /// and a node at its place. `pose` is [`Look::pose`]'s.
    ///
    /// A renderer built before this must be rebuilt for the scene.
    ///
    /// # Errors
    ///
    /// What [`FigureLibrary::materials`] refuses, or a position that is not finite.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        &mut self,
        read: &ReadFile<'_>,
        scene: &mut Scene,
        stage: &mut FigureStage,
        look: &Look,
        colour: Option<u8>,
        place: Placement,
        pose: SkinPose,
    ) -> R<Spawned> {
        if !place.position.iter().all(|v| v.is_finite()) {
            return Err(err(ErrorKind::Schema, "a figure position is not a number"));
        }
        let key = (look.key.clone(), colour);
        let shared = stage
            .meshes
            .get(&key)
            .and_then(|i| scene.meshes.get(*i))
            .map(|first| (**first).clone());
        let mesh = match shared {
            Some(mut copy) => {
                // The first figure's mesh already numbers the scene's materials.
                copy.vertices = pose.cpu_vertices();
                scene.meshes.push(copy.into());
                scene.meshes.len() - 1
            }
            None => {
                let (materials, textures) = self.materials(read, look, colour)?;
                let index = scene.add_model(look.mesh(&pose), materials, textures);
                stage.meshes.insert(key, index);
                index
            }
        };
        scene.push_node(Node {
            mesh,
            transform: Mat4::from_translation(Sf2Basis::world_vec(place.position)),
            kind: NodeKind::Figure,
            label: look.key.body.clone(),
            skinned: true,
        });
        Ok(Spawned {
            node: scene.nodes.len() - 1,
            mesh,
            update: MeshUpdate::skinned(mesh, pose),
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use sf2_assets::classes::{Geometry, GeometryVertex, Skin, SkinVertex as AssetSkin};
    use sf2_assets::mesh::{Bounds, Material as AssetMaterial, Mesh as AssetMesh, MeshFile};
    use sf2_assets::mesh::{MeshVariant, Stream, BLOCK_2};
    use sf2_assets::skeleton::{BindPose, Bone, Skeleton, SKELETON_MAGIC};

    fn close(a: [f32; 3], b: [f32; 3]) {
        for (x, y) in a.into_iter().zip(b) {
            assert!((x - y).abs() < 1e-4, "{a:?} vs {b:?}");
        }
    }

    #[test]
    fn a_palette_matrix_is_the_sf2_matrix_in_the_skinners_space() {
        let m = math::from_quaternion_translation(
            math::normalize_quaternion([0.3, -0.5, 0.2, 0.7]),
            [1.0, 2.0, 3.0],
        );
        let converted = palette_matrix(&m);
        for p in [[1.0f32, 0.0, 0.0], [0.4, -2.0, 5.0], [0.0; 3]] {
            let direct = math::transform_point(&m, p);
            let seen = converted
                .transform_point(sf_render::Vec3::from_array(Sf2Basis::skin_input(p)))
                .to_array();
            close(seen, Sf2Basis::skin_input(direct));
        }
    }

    const BODY: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.0, 2.0, 0.25]];
    const BLADE: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.1, 0.0, 0.0]];

    fn mesh_file(vertices: &[[f32; 3]]) -> MeshFile {
        let mut data = Vec::new();
        for v in vertices {
            let start = data.len();
            for f in v {
                data.extend_from_slice(&f.to_le_bytes());
            }
            data.resize(start + 32, 0);
        }
        MeshFile {
            variant: MeshVariant::PlainCount,
            bounds: Bounds::default(),
            meshes: vec![AssetMesh {
                vertex_count: vertices.len() as u32,
                indices: vec![0, 1, 2],
                streams: vec![Stream {
                    revision: 0x0002_0801,
                    stride: 32,
                    data,
                }],
                bounds: Bounds::default(),
                material_id: 0x6470,
                material: AssetMaterial {
                    id: 0x6470,
                    block: BLOCK_2,
                    flags: 0,
                    flow: None,
                    textures: Vec::new(),
                    refraction: Vec::new(),
                    materials: Vec::new(),
                    lod: Vec::new(),
                    strings: Vec::new(),
                },
            }],
            tail: Vec::new(),
        }
    }

    /// A root and a hand one unit along `x`; every body vertex follows the hand.
    fn figure() -> Figure {
        let pose = |inverse_x: f32, words| BindPose {
            points: [
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [inverse_x, 0.0, 0.0],
            ],
            words,
        };
        let bone = |hash, name: &str, children| Bone {
            hash,
            animation_id: hash,
            name: name.to_string(),
            children,
        };
        let skeleton = Skeleton {
            magic: SKELETON_MAGIC,
            version: 2,
            poses: vec![pose(0.0, [-1, 0, 0, 0]), pose(-1.0, [0, 1, 0, 0])],
            bones: vec![bone(1, "root", vec![1]), bone(2, "hand", Vec::new())],
            tail: Vec::new(),
        };
        Figure::new(
            mesh_file(&BODY),
            skeleton,
            Skin {
                version: 1,
                vertices: vec![
                    AssetSkin {
                        weights: [1.0, 0.0, 0.0, 0.0],
                        bones: [1, 0, 0, 0],
                    };
                    3
                ],
            },
            Geometry {
                version: 1,
                indices: Vec::new(),
                vertices: BODY
                    .iter()
                    .map(|p| GeometryVertex {
                        position: *p,
                        extra: 0.0,
                    })
                    .collect(),
            },
        )
        .expect("a figure")
    }

    fn look(hidden: bool) -> Look {
        let body = figure();
        let unit = UnitParts::from_parts(
            1,
            "t".to_string(),
            [(5, "m/body".to_string()), (8, "m/blade".to_string())],
        );
        let set = AnimSet::parse(
            br#"<animationSet><attachment><slot name="RightHand"><link bone="hand" yOffset="0.5"/></slot></attachment></animationSet>"#,
        );
        let mut assembly = Assembly::resolve(unit.clone(), Some(&set));
        assert!(assembly.bind_bones(&body.skeleton).is_empty());
        let motive = if hidden {
            Motive::Hidden
        } else {
            Motive::Rigid(assembly.parts[0].clone())
        };
        let pieces = vec![
            (
                ModelData::from_figure("m/body", &body),
                Motive::Skinned(Box::new(body)),
            ),
            (
                ModelData::from_mesh_file("m/blade", &mesh_file(&BLADE)),
                motive,
            ),
        ];
        let key = LookKey::of(&unit, "").unwrap();
        Look::build(key, Some(set), assembly, pieces, Vec::new()).unwrap()
    }

    #[test]
    fn the_bind_pose_is_the_stored_body_with_the_part_on_its_bone() {
        let look = look(false);
        assert_eq!((look.vertex_count(), look.part_count()), (6, 2));
        // Unturned figures face `-z`.
        let pose = look.pose(None, (0.0, -1.0), 1.0);
        assert_eq!(pose.palette.len(), 3);
        let vertices = pose.cpu_vertices();
        for (got, want) in vertices.iter().zip(BODY) {
            close(got.position, want);
        }
        // The part lives in its bone's space: bone at (1, 0, 0), offset 0.5 up.
        for (got, v) in vertices[3..].iter().zip(BLADE) {
            close(got.position, [v[0] + 1.0, v[1] + 0.5, v[2]]);
        }
        let mesh = look.mesh(&pose);
        assert_eq!(mesh.indices, [0, 1, 2, 3, 4, 5]);
        assert_eq!(mesh.submeshes.len(), 2);
        assert_eq!(mesh.submeshes[1].first_index, 3);
    }

    #[test]
    fn heading_and_scale_turn_and_size_the_whole_figure() {
        let pose = look(false).pose(None, (1.0, 0.0), 2.0);
        // Facing +x: forward (0, 0, -1) goes to +x, so +x goes to +z.
        close(pose.cpu_vertices()[1].position, [0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_part_without_a_bone_is_collapsed() {
        let pose = look(true).pose(None, (0.0, -1.0), 1.0);
        assert_eq!(pose.parts[1].mode, PART_COLLAPSED);
        for v in &pose.cpu_vertices()[3..] {
            close(v.position, [0.0; 3]);
        }
    }

    #[test]
    fn a_rigid_model_of_two_files_is_drawn_as_stored() {
        let file = |_: &str| None;
        assert!(Look::rigid(&file, &[]).is_err());
        assert!(Look::rigid(&file, &["b/house_main".to_string()]).is_err());
        let pieces = vec![
            (
                ModelData::from_mesh_file("b/main", &mesh_file(&BODY)),
                Motive::Static,
            ),
            (
                ModelData::from_mesh_file("b/frame", &mesh_file(&BLADE)),
                Motive::Static,
            ),
        ];
        let key = LookKey::rigid(&["b/main".to_string(), "b/frame".to_string()]).unwrap();
        let assembly = Assembly::resolve(UnitParts::default(), None);
        let look = Look::build(key, None, assembly, pieces, Vec::new()).unwrap();
        assert!(look.body().is_none());
        let pose = look.pose(None, (0.0, -1.0), 1.0);
        assert!(pose.palette.is_empty());
        for (got, want) in pose.cpu_vertices().iter().zip(BODY.iter().chain(&BLADE)) {
            close(got.position, *want);
        }
    }

    #[test]
    fn a_unit_without_a_body_is_refused() {
        let unit = UnitParts::from_parts(3, "x".to_string(), [(8, "m/blade".to_string())]);
        assert!(LookKey::of(&unit, "").is_err());
        assert!(Look::load(&|_| None, &unit, "").is_err());
    }
}
