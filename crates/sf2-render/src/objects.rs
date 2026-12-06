// SPDX-License-Identifier: GPL-3.0-or-later
//! Placed objects, resources and buildings drawn with their own meshes
//! (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-MODELLIST`, `SF2-RENDER-PLACED`).
//!
//! [`choose`] is the data rule: which parts of a database row's model list stand for a thing in its
//! state (a resource's amount, a building under construction or upgraded). [`ObjectLibrary`] turns
//! a part into one renderer mesh, shared by every record that shows it (the renderer draws equal
//! meshes as instances), and [`add_objects`] puts a whole map's records into a scene.
//!
//! A box is drawn only for a thing whose mesh file is there but gives nothing to draw; a thing with
//! no model to read gets no node and is counted by its reason ([`Skip`]). Trees (`.spt`), ground
//! decals, culture flags and effects are not drawn here.

use std::collections::{BTreeMap, HashMap};

use sf2_assets::draw::ModelData;
use sf2_assets::drs::Drs;
use sf2_assets::srrd::Srrd;
use sf2_data::tables::{BuildingRts, BuildingShare, ResourceRecord};
use sf2_data::LayerStack;
use sf_render::{Material, Mesh, Node, NodeKind, Scene, SubMeshRange, TextureData, Vertex};

use crate::basis::Sf2Basis;
use crate::material::{figure_material, ReadFile, TextureCache};
use crate::placed::{classify_path, transform, Aabb, Catalog, PlacedClass, Placement, Resolution};
use crate::team::{Palette, TeamColours};

/// Model slot of the main model (`src: 0x00769df0, 0x00762940 [decomp]`).
pub const SLOT_MAIN: u8 = 1;
/// Model slot of a ground decal (`src: 0x00769df0 [decomp]`); not drawn here.
pub const SLOT_DECAL: u8 = 2;
/// Model slot of a building's construction frame (`src: 0x00762940 [decomp]`).
pub const SLOT_FRAME: u8 = 3;
/// Model slot of a plant's `.spt` tree (`src: 0x00769970 [decomp]`).
pub const SLOT_TREE: u8 = 13;
/// Model slot of the editor's replacement dummy (`src: 0x00769df0 [decomp]`).
pub const SLOT_EDITOR: u8 = 41;
/// Effect slots (`src: 0x00762940, 0x00769df0 [decomp]`).
pub const SLOTS_EFFECT: [u8; 3] = [42, 43, 51];
/// The culture flag slots a building hangs on its locators (`src: 0x00762940 [decomp]`).
pub const SLOTS_FLAG: std::ops::RangeInclusive<u8> = 44..=49;

/// The model slot a resource without a tree draws for the goods it still holds: four stages of
/// falling amount (`src: 0x00770110, 0x0076feb0 [decomp]`). A row without the slot draws its main
/// model.
#[must_use]
pub fn stage_slot(amount: u16) -> u8 {
    match amount {
        0..50 => 19,
        50..150 => 20,
        150..300 => 21,
        _ => 22,
    }
}

/// What changes how a thing looks besides its row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Visual {
    /// The goods a resource still holds; `None` takes the row's own amount.
    pub amount: Option<u16>,
    /// A building a worker has not finished.
    pub under_construction: bool,
    /// The finished upgrade ids of a building, in the order they finished.
    pub upgrades: Vec<u16>,
    /// The owner's player colour slot, painted into team-masked materials.
    pub colour: Option<u8>,
}

/// One part of a model list that is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The list entry's own id (`0x00720000`'s leading word), which upgrades remove by.
    pub entry: u32,
    /// The slot.
    pub slot: u8,
    /// The path, without extension.
    pub path: String,
}

/// Why a part of a drawn thing, or a part standing alone, is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Left {
    /// A ground decal.
    Decal,
    /// A culture flag (placed on a locator of the main model).
    Flag,
    /// An effect description or effect slot.
    Effect,
    /// The editor's dummy.
    Editor,
    /// An add-on or upgrade part whose file gives no mesh.
    Unreadable,
}

/// The parts of a thing in a state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chosen {
    /// The parts to draw, the main model first.
    pub parts: Vec<Part>,
    /// Parts of the list that this crate does not draw, by reason.
    pub left: BTreeMap<Left, usize>,
}

/// Why a placed thing has no node at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Skip {
    /// No database row for the kind.
    NoRecord,
    /// A `.spt` tree (trees are not reproduced here).
    Tree,
    /// Only a ground decal.
    Decal,
    /// Only effects.
    Effect,
    /// Only the editor's dummy.
    Editor,
    /// The row names no model that a state draws.
    NoModel,
    /// An authoring path (`C:/project/...`).
    Authoring,
    /// A file the install does not have.
    Missing,
    /// A file without a readable mesh.
    NoMesh,
    /// A position, rotation or scale that is not finite.
    NotFinite,
}

/// A row's model list entry as [`choose`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The entry's id.
    pub entry: u32,
    /// The slot.
    pub slot: u8,
    /// The path, without extension.
    pub path: String,
}

/// One upgrade's two lists: the parts it adds and the base entry ids it removes
/// (`src: 0x007620b0, 0x007625f0 [decomp]`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpgradeParts {
    /// The upgrade id.
    pub id: u16,
    /// Parts added.
    pub add: Vec<Entry>,
    /// Entry ids removed.
    pub remove: Vec<u32>,
}

/// The model list of a row with what a state needs of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    /// The list, in database order.
    pub list: Vec<Entry>,
    /// A resource row's goods amount.
    pub amount: u16,
    /// An RTS building row's upgrades.
    pub upgrades: Vec<UpgradeParts>,
}

/// The row of a placed thing; `None` without one.
#[must_use]
pub fn row(stack: &LayerStack, class: PlacedClass, kind: u32, rts: bool) -> Option<Row> {
    let chunk = match class {
        PlacedClass::Object => 9014,
        PlacedClass::Resource => 9015,
        PlacedClass::Building if rts => 9008,
        PlacedClass::Building => 9007,
    };
    let record = stack.get(chunk, kind)?.record;
    let object_entries = |parts: Vec<sf2_data::tables::ObjectPart>| {
        parts
            .into_iter()
            .map(|p| Entry {
                entry: p.unknown_0x00,
                slot: p.slot,
                path: p.path,
            })
            .collect()
    };
    let building_entries = |parts: Vec<sf2_data::tables::BuildingModel>| -> Vec<Entry> {
        parts
            .into_iter()
            .map(|p| Entry {
                entry: p.unknown_0x00,
                slot: p.slot,
                path: p.path,
            })
            .collect()
    };
    Some(match class {
        PlacedClass::Object => Row {
            list: object_entries(sf2_data::tables::ObjectRecord::of(record)?.parts()),
            ..Row::default()
        },
        PlacedClass::Resource => {
            let resource = ResourceRecord::of(record)?;
            Row {
                list: object_entries(resource.parts()),
                amount: resource.amount().unwrap_or(0),
                upgrades: Vec::new(),
            }
        }
        PlacedClass::Building => Row {
            list: building_entries(BuildingShare::of(record)?.models()),
            amount: 0,
            upgrades: BuildingRts::of(record)
                .filter(|_| rts)
                .map(|b| {
                    b.upgrades()
                        .iter()
                        .map(|u| UpgradeParts {
                            id: u.upgrade_id().unwrap_or(0),
                            add: building_entries(u.unknown_models()),
                            remove: u
                                .unknown_models_second()
                                .iter()
                                .map(|m| m.unknown_0x00)
                                .collect(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        },
    })
}

fn is_effect(path: &str) -> bool {
    matches!(classify_path(path), Some(Resolution::Effect))
}

fn part(entry: &Entry) -> Part {
    Part {
        entry: entry.entry,
        slot: entry.slot,
        path: entry.path.clone(),
    }
}

/// Why a list with no main model draws nothing: what it does hold.
fn nothing(list: &[Entry]) -> Skip {
    if list.iter().any(|e| e.slot == SLOT_DECAL) {
        Skip::Decal
    } else if list
        .iter()
        .any(|e| SLOTS_EFFECT.contains(&e.slot) || is_effect(&e.path))
    {
        Skip::Effect
    } else if list.iter().any(|e| e.slot == SLOT_EDITOR) {
        Skip::Editor
    } else {
        Skip::NoModel
    }
}

fn leave(chosen: &mut Chosen, why: Left) {
    *chosen.left.entry(why).or_default() += 1;
}

/// The parts that stand for a thing of `class` with `row` in `state`
/// (`SF2-RENDER-MODELLIST`).
///
/// # Errors
///
/// Why nothing of the list is drawn.
pub fn choose(class: PlacedClass, row: &Row, state: &Visual) -> Result<Chosen, Skip> {
    match class {
        PlacedClass::Object => choose_object(&row.list),
        PlacedClass::Resource => choose_resource(row, state),
        PlacedClass::Building => choose_building(row, state),
    }
}

/// An object: the tree of slot 13 alone when it has one; else the main model of slot 1 and every
/// other part that is not a decal, an effect or a second main (`src: 0x00769df0 [decomp]`).
fn choose_object(list: &[Entry]) -> Result<Chosen, Skip> {
    if list
        .iter()
        .any(|e| e.slot == SLOT_TREE && !e.path.is_empty())
    {
        return Err(Skip::Tree);
    }
    let main = list
        .iter()
        .find(|e| e.slot == SLOT_MAIN)
        .ok_or_else(|| nothing(list))?;
    if is_effect(&main.path) {
        return Err(Skip::Effect);
    }
    let mut chosen = Chosen {
        parts: vec![part(main)],
        ..Chosen::default()
    };
    for entry in list {
        match entry.slot {
            SLOT_MAIN => {}
            SLOT_DECAL => leave(&mut chosen, Left::Decal),
            slot if SLOTS_EFFECT.contains(&slot) => leave(&mut chosen, Left::Effect),
            _ if is_effect(&entry.path) => leave(&mut chosen, Left::Effect),
            _ => chosen.parts.push(part(entry)),
        }
    }
    Ok(chosen)
}

/// A resource: its tree, else the model of the stage its amount is in, the main model where the row
/// has no such slot (`src: 0x007701d0, 0x0076feb0 [decomp]`). Only its decal is read beside it.
fn choose_resource(row: &Row, state: &Visual) -> Result<Chosen, Skip> {
    let list = &row.list;
    if list
        .iter()
        .any(|e| e.slot == SLOT_TREE && !e.path.is_empty())
    {
        return Err(Skip::Tree);
    }
    let stage = stage_slot(state.amount.unwrap_or(row.amount));
    let model = list
        .iter()
        .find(|e| e.slot == stage)
        .or_else(|| list.iter().find(|e| e.slot == SLOT_MAIN))
        .ok_or_else(|| nothing(list))?;
    if is_effect(&model.path) {
        return Err(Skip::Effect);
    }
    let mut chosen = Chosen {
        parts: vec![part(model)],
        ..Chosen::default()
    };
    for _ in list.iter().filter(|e| e.slot == SLOT_DECAL) {
        leave(&mut chosen, Left::Decal);
    }
    Ok(chosen)
}

/// A building (`src: 0x00762940 [decomp]`): under construction, its frame (the finished model's
/// reveal by progress is unread, so the frame stands alone, **ours**); finished, the main model
/// and the add-ons, with every finished upgrade's removals and additions.
fn choose_building(row: &Row, state: &Visual) -> Result<Chosen, Skip> {
    if state.under_construction {
        if let Some(frame) = row
            .list
            .iter()
            .find(|e| e.slot == SLOT_FRAME && !is_effect(&e.path))
        {
            return Ok(Chosen {
                parts: vec![part(frame)],
                ..Chosen::default()
            });
        }
    }
    let mut list: Vec<&Entry> = row.list.iter().collect();
    for id in &state.upgrades {
        if let Some(upgrade) = row.upgrades.iter().find(|u| u.id == *id) {
            list.retain(|e| !upgrade.remove.contains(&e.entry));
            list.extend(&upgrade.add);
        }
    }
    let mut chosen = Chosen::default();
    let mut mains = 0;
    for entry in &list {
        match entry.slot {
            SLOT_FRAME => {}
            SLOT_DECAL => leave(&mut chosen, Left::Decal),
            slot if SLOTS_EFFECT.contains(&slot) => leave(&mut chosen, Left::Effect),
            slot if SLOTS_FLAG.contains(&slot) => leave(&mut chosen, Left::Flag),
            _ if is_effect(&entry.path) => leave(&mut chosen, Left::Effect),
            SLOT_MAIN => {
                chosen.parts.insert(mains, part(entry));
                mains += 1;
            }
            _ => chosen.parts.push(part(entry)),
        }
    }
    if chosen.parts.is_empty() {
        let owned: Vec<Entry> = list.into_iter().cloned().collect();
        return Err(nothing(&owned));
    }
    Ok(chosen)
}

/// What a path gives the renderer.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Meshed {
    /// A scene mesh.
    Mesh(usize),
    /// A file with positions but no triangle: a box of its bounds.
    Boxed(usize),
}

/// The meshes made so far: one per model path and colour.
#[derive(Debug)]
pub struct ObjectLibrary {
    teams: TeamColours,
    palette: Palette,
    textures: TextureCache,
    /// Scene texture index by the texture's name and the colour it was painted in.
    slots: HashMap<(String, Option<u8>), usize>,
    meshes: BTreeMap<(String, Option<u8>), Result<Meshed, Skip>>,
    notes: Vec<String>,
    missing_textures: usize,
}

/// The folder of shared textures, searched when a material's colour map is not beside its model
/// (the buildings' torches; the engine's search order is unread, so the order is **ours**).
const SHARED_TEXTURES: &str = "base/gfx/common";

/// The grey of the box standing for a mesh without triangles (**ours**).
const BOX_COLOUR: [f32; 4] = [0.6, 0.55, 0.5, 1.0];

/// A model of a path: `Err` says why there is none to read.
fn read_model(read: &ReadFile<'_>, path: &str) -> Result<ModelData, Skip> {
    match classify_path(path) {
        Some(Resolution::Authoring) => return Err(Skip::Authoring),
        Some(_) => return Err(Skip::Effect),
        None => {}
    }
    let Some(bytes) = read(&format!("{path}.drs")) else {
        return Err(if read(&format!("{path}.spt")).is_some() {
            Skip::Tree
        } else {
            Skip::Missing
        });
    };
    let model = if Drs::is_drs(&bytes) {
        Drs::parse(&bytes)
            .ok()
            .and_then(|d| ModelData::from_rigid(path, &d))
    } else {
        Srrd::parse(&bytes)
            .ok()
            .and_then(|s| ModelData::from_rigid_srrd(path, &s))
    };
    model
        .filter(|m| !m.positions.is_empty())
        .ok_or(Skip::NoMesh)
}

fn folder(path: &str) -> &str {
    path.rsplit_once(['/', '\\']).map_or("", |(dir, _)| dir)
}

fn axis(v: [f32; 3], k: usize) -> f32 {
    let [x, y, z] = v;
    match k {
        0 => x,
        1 => y,
        _ => z,
    }
}

/// An axis-aligned box in model space, wound like the stored SF2 triangles.
fn box_mesh(name: String, aabb: Aabb) -> Mesh {
    let mut mesh = Mesh::unit_cube("");
    mesh.name = name;
    for v in &mut mesh.vertices {
        let [px, py, pz] = v.position;
        let at = |unit: f32, k: usize| {
            let (low, high) = (axis(aabb.min, k), axis(aabb.max, k));
            (low + high) * 0.5 + unit * (high - low)
        };
        v.position = Sf2Basis::world([at(px, 0), at(py, 1), at(pz, 2)]);
    }
    mesh.submeshes = vec![SubMeshRange {
        first_index: 0,
        index_count: mesh.indices.len(),
        material: 0,
    }];
    mesh
}

impl ObjectLibrary {
    /// A library painting owned buildings in the colours of `teams`.
    #[must_use]
    pub fn new(teams: TeamColours, palette: Palette) -> Self {
        Self {
            teams,
            palette,
            textures: TextureCache::default(),
            slots: HashMap::new(),
            meshes: BTreeMap::new(),
            notes: Vec::new(),
            missing_textures: 0,
        }
    }

    /// Missing textures and the like, each said once.
    #[must_use]
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// Materials whose colour map is not beside the model or does not decode.
    #[must_use]
    pub fn missing_textures(&self) -> usize {
        self.missing_textures
    }

    /// The bytes of the pixel buffers made.
    #[must_use]
    pub fn texture_bytes(&self) -> usize {
        self.textures.bytes()
    }

    /// The mesh of a model path in a colour, made once.
    fn mesh(
        &mut self,
        scene: &mut Scene,
        read: &ReadFile<'_>,
        path: &str,
        colour: Option<u8>,
    ) -> Result<Meshed, Skip> {
        let key = (path.to_ascii_lowercase(), colour);
        if let Some(made) = self.meshes.get(&key) {
            return *made;
        }
        let made = read_model(read, path).map(|model| {
            if model.indices.is_empty() {
                let (min, max) = model.bounds;
                let mesh = box_mesh(path.to_string(), Aabb { min, max });
                let material = Material::flat(None, BOX_COLOUR);
                Meshed::Boxed(scene.add_model(mesh, vec![material], Vec::new()))
            } else {
                Meshed::Mesh(self.build(scene, read, path, &model, colour))
            }
        });
        self.meshes.insert(key, made);
        made
    }

    /// One scene mesh of a model with its materials; textures the scene already holds are shared.
    fn build(
        &mut self,
        scene: &mut Scene,
        read: &ReadFile<'_>,
        path: &str,
        model: &ModelData,
        colour: Option<u8>,
    ) -> usize {
        let vertices = model
            .positions
            .iter()
            .zip(&model.normals)
            .zip(&model.uvs)
            .map(|((position, normal), uv)| Vertex {
                position: Sf2Basis::world(*position),
                normal: Sf2Basis::world(*normal),
                uv: *uv,
            })
            .collect();
        let team = colour.and_then(|slot| self.teams.colour(slot, self.palette));
        let mut materials = Vec::new();
        let mut wanted = Vec::new();
        let mut submeshes = Vec::new();
        for sub in &model.submeshes {
            let Some(record) = model.materials.get(sub.material) else {
                continue;
            };
            let beside = self.textures.colour_map(read, folder(path), record, team);
            let found = match beside {
                Ok(None) => self
                    .textures
                    .colour_map(read, SHARED_TEXTURES, record, team),
                other => other,
            };
            let texture = match found {
                Ok(Some(texture)) => Some(texture),
                other => {
                    self.missing_textures += 1;
                    let why = match other {
                        Err(e) => e.to_string(),
                        _ => format!(
                            "no colour texture '{}'",
                            record.colour.as_deref().unwrap_or("(none named)")
                        ),
                    };
                    self.note(format!("{path}: {why}"));
                    None
                }
            };
            submeshes.push(SubMeshRange {
                first_index: sub.first_index as usize,
                index_count: sub.index_count as usize,
                material: materials.len(),
            });
            materials.push(figure_material(record.colour.clone(), None));
            wanted.push(texture);
        }
        let mesh = Mesh {
            name: path.to_string(),
            vertices,
            indices: model.indices.clone(),
            submeshes,
            skin: None,
        };
        let first = scene.materials.len();
        let index = scene.add_model(mesh, materials, Vec::new());
        for (material, texture) in scene.materials.iter_mut().skip(first).zip(wanted) {
            let Some(texture) = texture else { continue };
            material.base_color = [1.0; 4];
            material.texture = Some(self.slot(&mut scene.textures, texture, colour));
        }
        index
    }

    fn slot(
        &mut self,
        textures: &mut Vec<TextureData>,
        texture: TextureData,
        colour: Option<u8>,
    ) -> usize {
        let key = (texture.name.clone(), colour);
        *self.slots.entry(key).or_insert_with(|| {
            textures.push(texture);
            textures.len() - 1
        })
    }

    fn note(&mut self, note: String) {
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    /// Put one thing into the scene: one node per chosen part that gives a mesh.
    ///
    /// # Errors
    ///
    /// Why the thing has no node: the choice's reason, or why its first part gives no mesh.
    pub fn add(
        &mut self,
        scene: &mut Scene,
        read: &ReadFile<'_>,
        stack: &LayerStack,
        thing: &Placement,
        state: &Visual,
    ) -> Result<Added, Skip> {
        let finite = thing
            .position
            .iter()
            .chain(&thing.rotation)
            .chain([&thing.scale])
            .all(|v| v.is_finite());
        if !finite {
            return Err(Skip::NotFinite);
        }
        let row = row(stack, thing.class, thing.kind, thing.rts).ok_or(Skip::NoRecord)?;
        let mut chosen = choose(thing.class, &row, state)?;
        let at = transform(thing);
        let first = scene.nodes.len();
        let mut boxed = false;
        for (n, part) in chosen.parts.clone().iter().enumerate() {
            let colour = match thing.class {
                PlacedClass::Building => state.colour,
                _ => None,
            };
            let (mesh, is_box) = match self.mesh(scene, read, &part.path, colour) {
                Ok(Meshed::Mesh(mesh)) => (mesh, false),
                Ok(Meshed::Boxed(mesh)) => (mesh, true),
                Err(why) if n == 0 => return Err(why),
                Err(why) => {
                    self.note(format!("part {} left out: {why:?}", part.path));
                    leave(&mut chosen, Left::Unreadable);
                    continue;
                }
            };
            boxed |= is_box;
            scene.push_node(Node {
                mesh,
                transform: at,
                kind: NodeKind::Object,
                label: if is_box { "box" } else { label(thing.class) }.to_string(),
                skinned: false,
            });
        }
        Ok(Added {
            nodes: first..scene.nodes.len(),
            boxed,
            left: chosen.left,
        })
    }
}

const fn label(class: PlacedClass) -> &'static str {
    match class {
        PlacedClass::Object => "object",
        PlacedClass::Resource => "resource",
        PlacedClass::Building => "building",
    }
}

/// The nodes of one thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    /// Its scene nodes, the main model's first.
    pub nodes: std::ops::Range<usize>,
    /// Whether one of them is a stand-in box.
    pub boxed: bool,
    /// Parts of its row left out.
    pub left: BTreeMap<Left, usize>,
}

/// One class's numbers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    /// Records of the class.
    pub records: usize,
    /// Records drawn with their models.
    pub drawn: usize,
    /// Records with a stand-in box among their nodes.
    pub boxed: usize,
    /// Records without a node, by reason.
    pub skipped: BTreeMap<Skip, usize>,
}

/// What [`add_objects`] drew and what it left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlacedStats {
    /// Objects, resources, buildings ([`PlacedClass::ALL`]).
    pub classes: [Tally; 3],
    /// Parts left out of drawn records, by reason.
    pub left: BTreeMap<Left, usize>,
    /// Nodes added.
    pub nodes: usize,
    /// Distinct meshes used by those nodes.
    pub meshes: usize,
    /// Distinct `(mesh, sub-mesh)` pairs used: the draw calls of an instancing renderer when every
    /// node is in view.
    pub draw_calls: usize,
    /// Triangles of all the nodes.
    pub triangles: u64,
}

impl PlacedStats {
    /// One class's tally.
    #[must_use]
    pub fn tally(&self, class: PlacedClass) -> &Tally {
        let [objects, resources, buildings] = &self.classes;
        match class {
            PlacedClass::Object => objects,
            PlacedClass::Resource => resources,
            PlacedClass::Building => buildings,
        }
    }

    fn tally_mut(&mut self, class: PlacedClass) -> &mut Tally {
        let [objects, resources, buildings] = &mut self.classes;
        match class {
            PlacedClass::Object => objects,
            PlacedClass::Resource => resources,
            PlacedClass::Building => buildings,
        }
    }
}

/// Put a map's placed things into `scene`: `visual` states each record's state.
///
/// Returns the numbers and, parallel to `placed`, what each record got. The scene's statistics are
/// updated and a note states what was not drawn.
pub fn add_objects(
    scene: &mut Scene,
    placed: &[Placement],
    visual: &dyn Fn(usize) -> Visual,
    library: &mut ObjectLibrary,
    catalog: &Catalog<'_>,
) -> (PlacedStats, Vec<Result<Added, Skip>>) {
    let mut stats = PlacedStats::default();
    let mut results = Vec::with_capacity(placed.len());
    let before = (
        scene.meshes.len(),
        scene.materials.len(),
        scene.textures.len(),
        scene.nodes.len(),
    );
    for (index, thing) in placed.iter().enumerate() {
        let result = library.add(
            scene,
            catalog.reader(),
            catalog.stack(),
            thing,
            &visual(index),
        );
        let tally = stats.tally_mut(thing.class);
        tally.records += 1;
        match &result {
            Ok(added) => {
                tally.drawn += usize::from(!added.boxed);
                tally.boxed += usize::from(added.boxed);
                for (why, n) in &added.left {
                    *stats.left.entry(*why).or_default() += n;
                }
            }
            Err(why) => *tally.skipped.entry(*why).or_default() += 1,
        }
        results.push(result);
    }
    count(scene, &mut stats, before);
    // The world keeps objects and buildings as entities; resources are map-only.
    let entities: usize = [PlacedClass::Object, PlacedClass::Building]
        .into_iter()
        .map(|c| stats.tally(c).drawn + stats.tally(c).boxed)
        .sum();
    let totals = &mut scene.stats;
    totals.entities_without_mesh = totals.entities_without_mesh.saturating_sub(entities);
    for class in PlacedClass::ALL {
        let t = stats.tally(class);
        scene.notes.push(format!(
            "SF2 {}s: {} of {} drawn, {} boxed; not drawn {:?}",
            label(class),
            t.drawn,
            t.records,
            t.boxed,
            t.skipped
        ));
    }
    scene.notes.push(format!(
        "SF2 placed parts left out: {:?}; {} nodes, {} meshes, {} draw calls, {} triangles",
        stats.left, stats.nodes, stats.meshes, stats.draw_calls, stats.triangles
    ));
    (stats, results)
}

/// The scene's numbers for what was added past `(meshes, materials, textures, nodes)`.
fn count(scene: &mut Scene, stats: &mut PlacedStats, before: (usize, usize, usize, usize)) {
    let (meshes, materials, textures, nodes) = before;
    let mut used = std::collections::BTreeSet::new();
    let mut drawn_vertices = 0u64;
    for node in scene.nodes.iter().skip(nodes) {
        used.insert(node.mesh);
        if let Some(mesh) = scene.meshes.get(node.mesh) {
            stats.triangles += mesh.indices.len() as u64 / 3;
            drawn_vertices += mesh.vertices.len() as u64;
        }
    }
    stats.nodes = scene.nodes.len() - nodes;
    stats.meshes = used.len();
    stats.draw_calls = used
        .iter()
        .filter_map(|i| scene.meshes.get(*i))
        .map(|m| m.submeshes.len())
        .sum();
    let new = scene.meshes.get(meshes..).unwrap_or_default();
    let unique: u64 = new.iter().map(|m| m.vertices.len() as u64).sum();
    let submeshes: usize = new.iter().map(|m| m.submeshes.len()).sum();
    let new_materials = scene.materials.get(materials..).unwrap_or_default();
    let textured = new_materials.iter().filter(|m| m.texture.is_some()).count();
    let (added_meshes, added_materials, added_textures) = (
        new.len(),
        new_materials.len(),
        scene.textures.len() - textures,
    );
    let totals = &mut scene.stats;
    totals.nodes += stats.nodes;
    totals.object_nodes += stats.nodes;
    totals.meshes += added_meshes;
    totals.submeshes += submeshes;
    totals.materials += added_materials;
    totals.materials_textured += textured;
    totals.textures += added_textures;
    totals.unique_vertices += unique;
    totals.drawn_vertices += drawn_vertices;
    totals.drawn_triangles += stats.triangles;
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

    fn entry(id: u32, slot: u8, path: &str) -> Entry {
        Entry {
            entry: id,
            slot,
            path: path.to_string(),
        }
    }

    fn paths(c: &Chosen) -> Vec<&str> {
        c.parts.iter().map(|p| p.path.as_str()).collect()
    }

    #[test]
    fn the_resource_stages_turn_at_50_150_and_300() {
        let got: Vec<u8> = [0, 49, 50, 149, 150, 299, 300, 1000]
            .map(stage_slot)
            .to_vec();
        assert_eq!(got, [19, 19, 20, 20, 21, 21, 22, 22]);
    }

    #[test]
    fn a_resource_draws_its_amounts_stage_and_falls_back_to_the_main_model() {
        let row = Row {
            list: vec![
                entry(1, 1, "s1"),
                entry(2, 2, "decal"),
                entry(3, 22, "s2"),
                entry(4, 19, "s5"),
            ],
            amount: 1000,
            upgrades: Vec::new(),
        };
        let state = |amount| Visual {
            amount,
            ..Visual::default()
        };
        let pick = |amount| choose(PlacedClass::Resource, &row, &state(amount)).unwrap();
        assert_eq!(paths(&pick(None)), ["s2"]);
        assert_eq!(paths(&pick(Some(10))), ["s5"]);
        assert_eq!(paths(&pick(Some(100))), ["s1"], "no slot 20");
        assert_eq!(pick(None).left.get(&Left::Decal), Some(&1));
    }

    #[test]
    fn an_object_is_its_main_model_and_add_ons_and_a_tree_stands_alone() {
        let list = |entries| Row {
            list: entries,
            ..Row::default()
        };
        let finished = Visual::default();
        let object = list(vec![
            entry(1, 1, "main"),
            entry(2, 2, "decal"),
            entry(3, 25, "addon"),
            entry(4, 42, "x.xml"),
            entry(5, 43, "sound.xml"),
        ]);
        let chosen = choose(PlacedClass::Object, &object, &finished).unwrap();
        assert_eq!(paths(&chosen), ["main", "addon"]);
        assert_eq!(chosen.left.get(&Left::Effect), Some(&2));
        let tree = list(vec![entry(1, 13, "oak"), entry(2, 1, "main")]);
        assert_eq!(
            choose(PlacedClass::Object, &tree, &finished),
            Err(Skip::Tree)
        );
        for (entries, why) in [
            (vec![entry(1, 2, "d")], Skip::Decal),
            (vec![entry(1, 25, "a.xml")], Skip::Effect),
            (vec![entry(1, 41, "dummy")], Skip::Editor),
            (vec![], Skip::NoModel),
        ] {
            assert_eq!(
                choose(PlacedClass::Object, &list(entries), &finished),
                Err(why)
            );
        }
    }

    #[test]
    fn a_building_shows_its_frame_then_its_parts_and_upgrades_swap_them() {
        let row = Row {
            list: vec![
                entry(10, 3, "frame"),
                entry(11, 25, "addon"),
                entry(12, 1, "main"),
                entry(13, 44, "flag"),
                entry(14, 42, "torch.xml"),
                entry(15, 2, "decal"),
            ],
            amount: 0,
            upgrades: vec![UpgradeParts {
                id: 9,
                add: vec![entry(20, 1, "upgrade"), entry(21, 2, "upgrade_decal")],
                remove: vec![10, 12, 15],
            }],
        };
        let at = |under_construction, upgrades: &[u16]| {
            choose(
                PlacedClass::Building,
                &row,
                &Visual {
                    under_construction,
                    upgrades: upgrades.to_vec(),
                    ..Visual::default()
                },
            )
            .unwrap()
        };
        assert_eq!(paths(&at(true, &[])), ["frame"]);
        let done = at(false, &[]);
        assert_eq!(paths(&done), ["main", "addon"]);
        assert_eq!(done.left.get(&Left::Flag), Some(&1));
        assert_eq!(paths(&at(false, &[9])), ["upgrade", "addon"]);
        assert_eq!(paths(&at(false, &[77])), ["main", "addon"]);
    }
}
