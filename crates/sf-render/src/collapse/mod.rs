// SPDX-License-Identifier: GPL-3.0-or-later
//! Buildings collapse into pieces (DESTRUCT-01, collapse-r59): a render-only rigid-piece
//! simulation the sim never sees.
//!
//! The rules (the lead's decisions in the round-59 brief; the owner may change them): a
//! setting `Graphic.BuildingCollapse` picks `classic` (the engine's 60-tick sink, byte
//! identical to the code before this module) or `pieces` (the default). In `pieces` mode a
//! fallen building's mesh is replaced at the fall by its own pieces ([`pieces::extract`]:
//! the mesh's connected components, big ones plane-cut, cuts capped), which fall with
//! [`solver`] against the terrain height field and rest; after the engine's 6 s fall window
//! plus a short hold the debris sinks into the ground and goes. Debris never blocks
//! movement: nothing here touches the sim, the saves or the replays. The piece motion is
//! seeded on the building id so captures repeat.
//!
//! One collapsing building draws exactly like a standing one — the pieces mesh keeps the
//! source's vertex buffer (plus cap centres and bounds guards), index buffer and material
//! count — and is posed once a frame on the CPU ([`crate::live::MeshUpdate::vertices`], the
//! banner/object-anim path). Instances are pooled per kind: a collapse takes the mesh of a
//! finished one, so a long session does not grow the scene.
// The piece tables and the solver index their own, provably in-range arrays: the same
// convention the cloth and layer-fix modules use.
#![allow(clippy::indexing_slicing, clippy::chunks_exact_to_as_chunks)]

pub mod pieces;
pub mod solver;

use crate::live::MeshUpdate;
use crate::math::{Mat4, Vec3};
use crate::objects::building_transform;
use crate::scene::{Mesh, Node, NodeKind, Scene, TextureData, TexturePixels, Vertex};
use crate::std_camera::HeightGrid;
use sf_game::rts::assault::TEARDOWN_DELAY;
use sf_view::{Cell, RenderWorld};
use std::collections::{BTreeMap, BTreeSet};

/// The setting's default (the lead's decision; the owner may switch to `classic`).
static PIECES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// `Graphic.BuildingCollapse`: `true` = pieces (the default), `false` = the classic sink.
pub fn set_pieces(on: bool) {
    PIECES.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether pieces collapse is on.
pub fn pieces() -> bool {
    PIECES.load(std::sync::atomic::Ordering::Relaxed)
}

/// The sim ticks a second (the engine's rate; the solver's clock is the sim's).
const SIM_HZ: f64 = 10.0;
/// The sim's own fall window (RTS-01-32): the pieces have settled or nearly so by its end.
const FALL_WINDOW: f32 = 6.0;
/// The settle hold ends here; from here the debris sinks into the ground (the fade).
const SINK_START: f32 = 8.0;
/// The least sink speed, world units per second (DESTRUCT-01-SINK).
const SINK_RATE: f32 = 0.7;
/// Every piece is under the ground this long before the debris goes (rend27: a fixed speed left
/// the tall pieces standing out of the ground when the debris was removed).
const SUNK_BEFORE_DONE: f32 = 1.0;
/// How far under the ground the highest point ends.
const SUNK_MARGIN: f32 = 0.1;
/// The debris goes (fall window + hold + the sink to under the ground).
const DONE_TIME: f32 = 12.5;
/// Collapses at once at most (DESTRUCT-01: reduce the spawn past 16).
const MAX_ACTIVE: usize = 16;
/// Pooled instances per kind (the meshes stay in the scene; this bounds them).
const MAX_POOL_PER_KIND: usize = 4;

/// What the app gathered for a building that just fell (the render-only inputs of
/// DESTRUCT-01 §4: id, kind, cell, angle).
#[derive(Clone, Copy, Debug)]
pub struct CollapseSpawn {
    pub id: u16,
    pub kind: u8,
    pub cell: Cell,
    pub angle: u16,
}

/// A kind's pieces: the pose table, the bind vertex buffer, and the materials its meshes
/// draw with (gathered from the body mesh's own, so the debris looks like the building).
struct KindPieces {
    template: std::sync::Arc<pieces::TemplatePieces>,
    /// The vertex indices of each piece (a sleeping piece is not posed again).
    piece_verts: std::sync::Arc<Vec<Vec<u32>>>,
    /// The source vertices plus the cap centres and guards, at the bind pose.
    bind: Vec<Vertex>,
    materials: Vec<crate::scene::Material>,
    textures: Vec<TextureData>,
    /// Finished debris: (mesh, node) free for the next collapse of the kind.
    pool: Vec<(usize, usize)>,
}

/// One collapsing building.
struct Instance {
    /// The building's record index (the app asks whether its debris is on show).
    id: u16,
    /// The debris mesh has been posed and its node shown (a collapse takes one frame to appear).
    shown: bool,
    /// Sim seconds before which the debris is not posed: a mesh new to the scene needs the
    /// renderer's rebuild first (zero for a pooled mesh the renderer already holds).
    ready_at: f64,
    kind: u8,
    /// The scene mesh this instance poses (its own: instance poses differ).
    mesh: usize,
    node: usize,
    /// Sim seconds of the fall (the fall tick over the sim rate).
    fall_time: f64,
    base: Mat4,
    base_inv: Mat4,
    solver: solver::Solver,
    /// The sink offset of the last write, so a settled collapse stops writing vertices.
    last_sink: f32,
    /// The sink speed, fixed when the sink begins from the pile's highest point.
    sink_rate: Option<f32>,
    /// The solver time of the last pose (a frame between two substeps poses nothing new).
    posed_time: f32,
    /// Poses written so far (the scene's own copy of the mesh is refreshed every few).
    poses: u32,
    /// The settled pile has been posed once.
    rest_posed: bool,
    /// The vertices as last posed (the bind pose at the start); only awake pieces are redone.
    current: Vec<Vertex>,
    /// Per piece: its sleeping pose is in current.
    piece_done: Vec<bool>,
    template: std::sync::Arc<pieces::TemplatePieces>,
    piece_verts: std::sync::Arc<Vec<Vec<u32>>>,
    /// The pieces from this one on are not there: a site destroyed half built (DESTRUCT-01-BUILDUP).
    standing: usize,
    /// The mesh is [`crate::buildup`]'s and goes back there.
    lent: bool,
}

/// The collapse pass of a live scene: templates per kind, the active instances, and which
/// buildings have spawned already.
#[derive(Default)]
pub struct CollapseFx {
    kinds: BTreeMap<u8, Option<KindPieces>>,
    active: Vec<Instance>,
    seen: BTreeSet<u16>,
    /// Meshes of half built sites the collapse is done with: `(kind, mesh, node)`.
    returned: Vec<(u8, usize, usize)>,
    bench: BenchStats,
}

/// Whether the developer timing is on (OPENFORCE_COLLAPSE_LOG_DIR set): the wall time of the
/// frames with and without a collapse, and the CPU time of [`CollapseFx::updates`].
fn bench_on() -> bool {
    std::env::var_os("OPENFORCE_COLLAPSE_LOG_DIR").is_some()
}

/// The frames' wall time (the gap between two calls) while collapses run and while none does.
#[derive(Default)]
struct BenchStats {
    last: Option<std::time::Instant>,
    was_busy: bool,
    idle_frames: u32,
    idle_ms: f64,
    busy_frames: u32,
    busy_ms: f64,
    busy_cpu_ms: f64,
    busy_cpu_max: f64,
}

impl BenchStats {
    fn record(&mut self, at: std::time::Instant, cpu_ms: f64, busy: bool) {
        if let Some(last) = self.last {
            let wall = at.saturating_duration_since(last).as_secs_f64() * 1000.0;
            if busy || self.was_busy {
                self.busy_frames += 1;
                self.busy_ms += wall;
                self.busy_cpu_ms += cpu_ms;
                self.busy_cpu_max = self.busy_cpu_max.max(cpu_ms);
            } else {
                self.idle_frames += 1;
                self.idle_ms += wall;
            }
        }
        self.last = Some(at);
        if self.was_busy && !busy {
            let n = f64::from(self.busy_frames.max(1));
            log_line(&format!(
                "perf: collapse window {} frames, wall {:.3} ms/frame, updates cpu {:.4} ms/frame (max {:.3}); frames without a collapse so far {} at {:.3} ms/frame",
                self.busy_frames,
                self.busy_ms / n,
                self.busy_cpu_ms / n,
                self.busy_cpu_max,
                self.idle_frames,
                self.idle_ms / f64::from(self.idle_frames.max(1)),
            ));
            self.busy_frames = 0;
            self.busy_ms = 0.0;
            self.busy_cpu_ms = 0.0;
            self.busy_cpu_max = 0.0;
        }
        self.was_busy = busy;
    }
}

/// Developer bench (OPENFORCE_COLLAPSE_CLONES=N): every collapse spawns N more copies of itself
/// beside it (render-only), so ten collapsing buildings can be timed without ten sites.
fn bench_clones() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("OPENFORCE_COLLAPSE_CLONES")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0)
    })
}

/// A developer line to `collapse.log` in `OPENFORCE_COLLAPSE_LOG_DIR` (the timing summary; the
/// scenario harness swallows the game's stderr on a passing run).
fn log_line(line: &str) {
    let Ok(mut dir) = std::env::var("OPENFORCE_COLLAPSE_LOG_DIR") else {
        return;
    };
    dir.push_str("/collapse.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir)
    {
        use std::io::Write;
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let _ = writeln!(f, "U {unix} {line}");
    }
}

/// FNV-1a over bytes (the seeds: a kind's cut planes and an instance's fall).
fn fnv(seed: u64, bytes: &[u8]) -> u64 {
    let mut h = seed;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// A small deterministic RNG for the fall (xorshift64*), seeded on the building.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A pseudo-random value in [0, 1).
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1 << 24) as f32
    }
}

/// Whether a submesh draws a ground decal: its material's texture is named a decal (the same
/// test the draw order uses, `gpu::ground_decal_materials`).
fn is_ground_decal(scene: &Scene, material: usize) -> bool {
    let Some(m) = scene.materials.get(material) else {
        return false;
    };
    m.texture
        .and_then(|t| scene.textures.get(t))
        .is_some_and(|t| crate::objects::is_decal(&t.name.to_ascii_lowercase()))
        || m.name
            .as_deref()
            .is_some_and(|n| crate::objects::is_decal(&n.to_ascii_lowercase()))
}

/// The part of a placed building's mesh that breaks into debris: the mesh without its ground
/// decal's submeshes. The decal lies on the ground, belongs to the standing building and goes
/// with it (the body node hides at the fall, DESTRUCT-01 11); it is never a piece.
pub fn debris_source(scene: &Scene, source: &Mesh) -> Mesh {
    let mut mesh = source.clone();
    mesh.submeshes
        .retain(|sm| !is_ground_decal(scene, sm.material));
    mesh
}

impl CollapseFx {
    /// Spawn debris for the buildings that just fell, and forget the ones whose window is
    /// over. `true` when the scene gained nodes (the renderer must be rebuilt).
    pub fn sync<W: RenderWorld + ?Sized>(
        &mut self,
        scene: &mut Scene,
        base_transforms: &mut Vec<Mat4>,
        world: &W,
        spawns: &[CollapseSpawn],
        armed: &[CollapseSpawn],
    ) -> bool {
        // The window of a fallen id is over: forget it, so a rebuilt building can fall again.
        let gone: Vec<u16> = self
            .seen
            .iter()
            .copied()
            .filter(|id| world.demolition_due(u32::from(*id)).is_none())
            .collect();
        for id in gone {
            self.seen.remove(&id);
        }
        if !pieces() {
            return false;
        }
        let mut changed = false;
        for a in armed {
            changed |= self.arm(scene, base_transforms, a);
        }
        for spawn in spawns {
            if self.seen.contains(&spawn.id)
                || self.active.len() >= MAX_ACTIVE
                || world.demolition_due(u32::from(spawn.id)).is_none()
            {
                continue;
            }
            self.seen.insert(spawn.id);
            changed |= self.spawn(
                scene,
                base_transforms,
                world,
                spawn,
                Vec3::new(0.0, 0.0, 0.0),
            );
            // Developer bench (ours): more copies of the same collapse, to time ten at once.
            for n in 1..=bench_clones() {
                let (col, row) = ((n % 3) as f32 - 1.0, (n / 3) as f32 + 1.0);
                let shift = Vec3::new(col * 14.0, 0.0, row * 14.0);
                changed |= self.spawn(scene, base_transforms, world, spawn, shift);
            }
        }
        changed
    }

    /// A debris mesh and its (hidden) node in the scene.
    #[allow(clippy::too_many_arguments)]
    fn new_debris(
        scene: &mut Scene,
        base_transforms: &mut Vec<Mat4>,
        kind: u8,
        template: &pieces::TemplatePieces,
        bind: Vec<Vertex>,
        materials: Vec<crate::scene::Material>,
        textures: Vec<TextureData>,
        label: String,
    ) -> (usize, usize) {
        let instance_mesh = Mesh {
            name: format!("collapse {kind}"),
            vertices: bind,
            indices: template.indices.clone(),
            submeshes: template.submeshes.clone(),
            skin: None,
        };
        let mesh = scene.add_model(instance_mesh, materials, textures);
        scene.push_node(Node {
            mesh,
            transform: crate::live::hidden_transform(),
            kind: NodeKind::Debris,
            label,
            skinned: false,
        });
        base_transforms.push(crate::live::hidden_transform());
        (mesh, scene.nodes.len() - 1)
    }

    /// Get ready for a building that is nearly dead: build its kind's pieces and keep one
    /// hidden debris mesh in the pool, so the fall shows in the same frame (a new mesh needs
    /// a scene rebuild, half a second of nothing where the building stood). `true` when the
    /// scene gained a node.
    fn arm(
        &mut self,
        scene: &mut Scene,
        base_transforms: &mut Vec<Mat4>,
        spawn: &CollapseSpawn,
    ) -> bool {
        let label = format!(
            "building {} at {},{}",
            spawn.kind, spawn.cell.x, spawn.cell.y
        );
        let Some(body) = scene
            .nodes
            .iter()
            .find(|n| n.label == label)
            .map(|n| n.mesh)
        else {
            return false;
        };
        if !self.kinds.contains_key(&spawn.kind) {
            let built = match scene.meshes.get(body).cloned() {
                Some(source) => self.build_kind(scene, &source),
                None => None,
            };
            self.kinds.insert(spawn.kind, built);
        }
        let Some(Some(kind_pieces)) = self.kinds.get_mut(&spawn.kind) else {
            return false;
        };
        if !kind_pieces.pool.is_empty() {
            return false;
        }
        let template = kind_pieces.template.clone();
        let entry = Self::new_debris(
            scene,
            base_transforms,
            spawn.kind,
            &template,
            kind_pieces.bind.clone(),
            kind_pieces.materials.clone(),
            kind_pieces.textures.clone(),
            "collapse pool".into(),
        );
        kind_pieces.pool.push(entry);
        true
    }

    /// `(building, node, where it stood)` of every debris, for the fog of war.
    pub fn nodes(&self) -> impl Iterator<Item = (u16, usize, Vec3)> + '_ {
        self.active.iter().map(|i| {
            let [x, y, z, _] = i.base.0[3];
            (i.id, i.node, Vec3::new(x, y, z))
        })
    }

    /// Whether the debris of this building is on show: its body may hide (the app asks).
    pub fn drawn(&self, id: u16) -> bool {
        self.active.iter().any(|i| i.id == id && i.shown)
    }

    /// One collapse: the pieces mesh (pooled when one is free), the node, the solver.
    fn spawn<W: RenderWorld + ?Sized>(
        &mut self,
        scene: &mut Scene,
        base_transforms: &mut Vec<Mat4>,
        world: &W,
        spawn: &CollapseSpawn,
        shift: Vec3,
    ) -> bool {
        let Some(teardown) = world.demolition_due(u32::from(spawn.id)) else {
            return false;
        };
        let teardown = &teardown;
        let label = format!(
            "building {} at {},{}",
            spawn.kind, spawn.cell.x, spawn.cell.y
        );
        let Some(body) = scene
            .nodes
            .iter()
            .find(|n| n.label == label)
            .map(|n| n.mesh)
        else {
            return false; // No body mesh: nothing to break.
        };
        // The kind's template, built once (a failed build is remembered as `None`).
        if !self.kinds.contains_key(&spawn.kind) {
            let built = match scene.meshes.get(body).cloned() {
                Some(source) => self.build_kind(scene, &source),
                None => None,
            };
            self.kinds.insert(spawn.kind, built);
        }
        let Some(kind_pieces) = self.kinds.get_mut(&spawn.kind) else {
            return false;
        };
        let Some(kind_pieces) = kind_pieces.as_mut() else {
            return false;
        };
        let template = kind_pieces.template.clone();
        let piece_verts = kind_pieces.piece_verts.clone();
        let bind = kind_pieces.bind.clone();
        let materials = kind_pieces.materials.clone();
        let textures = kind_pieces.textures.clone();
        let base = Mat4::from_translation(shift)
            * building_transform(world, spawn.kind, spawn.cell, spawn.angle);
        let base_inv = base.inverse_rigid();
        let current = bind.clone();
        // The pooled mesh of a finished collapse of this kind, or a new one.
        let mut grew = false;
        let (mesh, node) = match kind_pieces.pool.pop() {
            Some((mesh, node)) => {
                // The node stays hidden until the first posed frame (`updates`).
                if let Some(n) = scene.nodes.get_mut(node) {
                    n.label = format!("collapse {}", spawn.id);
                }
                if let Some(m) = scene.meshes.get_mut(mesh).map(std::sync::Arc::make_mut) {
                    m.vertices.clone_from(&bind);
                }
                (mesh, node)
            }
            None => {
                grew = true;
                Self::new_debris(
                    scene,
                    base_transforms,
                    spawn.kind,
                    &template,
                    bind,
                    materials,
                    textures,
                    format!("collapse {}", spawn.id),
                )
            }
        };
        let solver = launch(&template, &base, spawn.id, spawn.kind);
        self.active.push(Instance {
            id: spawn.id,
            shown: false,
            ready_at: if grew {
                f64::from(u32::try_from(world.tick()).unwrap_or(0)) / SIM_HZ + 0.8
            } else {
                0.0
            },
            kind: spawn.kind,
            mesh,
            node,
            fall_time: f64::from(
                u32::try_from(teardown.saturating_sub(TEARDOWN_DELAY)).unwrap_or(0),
            ) / SIM_HZ,
            base,
            base_inv,
            solver,
            last_sink: 0.0,
            sink_rate: None,
            posed_time: -1.0,
            poses: 0,
            rest_posed: false,
            current,
            piece_done: Vec::new(),
            standing: template.piece_centroids.len(),
            template,
            piece_verts,
            lent: false,
        });
        grew
    }

    /// Let what stood of a half built site fall (DESTRUCT-01-BUILDUP): the site's own mesh, as it
    /// is posed now, goes on as the debris. The parts that had not come stay away.
    pub fn take_over<W: RenderWorld + ?Sized>(
        &mut self,
        scene: &Scene,
        world: &W,
        id: u16,
        fallen: crate::buildup::Fallen,
    ) {
        let Some(teardown) = world.demolition_due(u32::from(id)) else {
            self.returned.push((fallen.kind, fallen.mesh, fallen.node));
            return;
        };
        self.seen.insert(id);
        let template = fallen.template;
        let mut solver = launch(&template, &fallen.base, id, fallen.kind);
        for body in solver.bodies.iter_mut().skip(fallen.standing) {
            body.freeze();
        }
        self.active.push(Instance {
            id,
            shown: true,
            ready_at: 0.0,
            kind: fallen.kind,
            mesh: fallen.mesh,
            node: fallen.node,
            fall_time: f64::from(
                u32::try_from(teardown.saturating_sub(TEARDOWN_DELAY)).unwrap_or(0),
            ) / SIM_HZ,
            base: fallen.base,
            base_inv: fallen.base.inverse_rigid(),
            solver,
            last_sink: 0.0,
            sink_rate: None,
            posed_time: -1.0,
            poses: 0,
            rest_posed: false,
            current: scene
                .meshes
                .get(fallen.mesh)
                .map_or_else(Vec::new, |m| m.vertices.clone()),
            piece_done: Vec::new(),
            piece_verts: std::sync::Arc::new(piece_vertices(&template)),
            template,
            standing: fallen.standing,
            lent: true,
        });
    }

    /// The half built sites' meshes the collapse is done with: `(kind, mesh, node)`.
    pub fn take_returned(&mut self) -> Vec<(u8, usize, usize)> {
        std::mem::take(&mut self.returned)
    }

    /// The pieces of a kind from its source mesh, with the materials the source's submeshes
    /// draw with (rebased to the gathered lists so `Scene::add_model` can rebase again).
    fn build_kind(&self, scene: &mut Scene, source: &Mesh) -> Option<KindPieces> {
        let seed = fnv(0xCBF2_9CE4_8422_2325, source.name.as_bytes());
        // The placed building's node mesh carries its draped ground decal as submesh ranges
        // after the body (`DrawableCache::with_draped_decals`). That sheet is not a part of the
        // building: cut into pieces it tumbled (a flat plate turned on its edge, then sunk
        // with the debris - the owner's "decals rotate by 90 degrees and sink", O2-6).
        let source = debris_source(scene, source);
        let mut template = pieces::extract(&source, seed)?;
        let mut materials: Vec<crate::scene::Material> = Vec::new();
        let mut textures: Vec<TextureData> = Vec::new();
        let mut material_slot: BTreeMap<usize, usize> = BTreeMap::new();
        let mut texture_slot: BTreeMap<usize, usize> = BTreeMap::new();
        for sm in &mut template.submeshes {
            let scene_material = sm.material;
            let slot = match material_slot.get(&scene_material) {
                Some(slot) => *slot,
                None => {
                    let mut material = scene.materials.get(scene_material)?.clone();
                    if let Some(t) = material.texture {
                        let local_texture = match texture_slot.get(&t) {
                            Some(slot) => *slot,
                            None => {
                                let data = scene.textures.get(t).cloned().unwrap_or(TextureData {
                                    name: String::new(),
                                    width: 1,
                                    height: 1,
                                    pixels: TexturePixels::rgba(vec![255; 4]),
                                    verdicts: None,
                                });
                                textures.push(data);
                                let slot = textures.len() - 1;
                                texture_slot.insert(t, slot);
                                slot
                            }
                        };
                        material.texture = Some(local_texture);
                    }
                    materials.push(material);
                    let slot = materials.len() - 1;
                    material_slot.insert(scene_material, slot);
                    slot
                }
            };
            sm.material = slot;
        }
        let bind = template.vertices.clone();
        let piece_verts = piece_vertices(&template);
        Some(KindPieces {
            template: std::sync::Arc::new(template),
            piece_verts: std::sync::Arc::new(piece_verts),
            bind,
            materials,
            textures,
            pool: Vec::new(),
        })
    }

    /// Advance the solvers on the sim clock and pose the debris meshes. Called once a
    /// frame; returns the vertex updates.
    pub fn updates(
        &mut self,
        scene: &mut Scene,
        heights: &HeightGrid,
        base_transforms: &mut [Mat4],
        tick: u64,
        alpha: f32,
    ) -> Vec<MeshUpdate> {
        if !bench_on() {
            return self.updates_inner(scene, heights, base_transforms, tick, alpha);
        }
        let started = std::time::Instant::now();
        let out = self.updates_inner(scene, heights, base_transforms, tick, alpha);
        let cpu = started.elapsed().as_secs_f64() * 1000.0;
        let busy = !self.active.is_empty();
        self.bench.record(started, cpu, busy);
        out
    }

    fn updates_inner(
        &mut self,
        scene: &mut Scene,
        heights: &HeightGrid,
        base_transforms: &mut [Mat4],
        tick: u64,
        alpha: f32,
    ) -> Vec<MeshUpdate> {
        let now = (f64::from(u32::try_from(tick).unwrap_or(0)) + f64::from(alpha.clamp(0.0, 1.0)))
            / SIM_HZ;
        let mut out = Vec::new();
        let mut retire: Vec<usize> = Vec::new();
        for (i, instance) in self.active.iter_mut().enumerate() {
            let elapsed = (now - instance.fall_time) as f32;
            if elapsed < 0.0 || now < instance.ready_at {
                continue;
            }
            if elapsed >= DONE_TIME {
                retire.push(i);
                continue;
            }
            let sinking = elapsed >= SINK_START;
            if !sinking {
                instance.solver.advance(heights, elapsed.min(FALL_WINDOW));
                if elapsed >= FALL_WINDOW {
                    instance.solver.freeze_all();
                }
            }
            if sinking && instance.sink_rate.is_none() {
                // The pile where it rests: the speed that takes its highest point under.
                let template = instance.template.clone();
                pose_instance(instance, 0.0, true);
                instance.sink_rate = Some(sink_speed(pile_height(instance, &template, heights)));
            }
            let sink = if sinking {
                (elapsed - SINK_START) * instance.sink_rate.unwrap_or(SINK_RATE)
            } else {
                0.0
            };
            let stepped = instance.solver.time != instance.posed_time;
            let moving = !instance.shown
                || (!instance.solver.settled() && stepped)
                || (instance.solver.settled() && !instance.rest_posed)
                || (sinking && sink != instance.last_sink);
            instance.last_sink = sink;
            if !moving {
                continue;
            }
            instance.posed_time = instance.solver.time;
            instance.rest_posed = instance.solver.settled();
            pose_instance(instance, sink, sinking);
            let posed = instance.current.clone();
            // The scene's own copy (a rebuild uploads it) follows every eighth pose and the
            // last one of a settled pile; the renderer gets every pose through the update.
            instance.poses += 1;
            if instance.poses % 8 == 1 || instance.solver.settled() {
                if let Some(m) = scene
                    .meshes
                    .get_mut(instance.mesh)
                    .map(std::sync::Arc::make_mut)
                {
                    m.vertices.clone_from(&posed);
                }
            }
            out.push(MeshUpdate::vertices(instance.mesh, 0, posed));
            if !instance.shown {
                // The first posed frame: the node appears with its pose, in the same frame.
                if let Some(t) = base_transforms.get_mut(instance.node) {
                    *t = instance.base;
                }
                if let Some(n) = scene.nodes.get_mut(instance.node) {
                    n.transform = instance.base;
                }
                instance.shown = true;
            }
        }
        for i in retire.into_iter().rev() {
            let instance = self.active.swap_remove(i);
            if let Some(t) = base_transforms.get_mut(instance.node) {
                *t = crate::live::hidden_transform();
            }
            if let Some(n) = scene.nodes.get_mut(instance.node) {
                n.transform = crate::live::hidden_transform();
            }
            if instance.lent {
                self.returned
                    .push((instance.kind, instance.mesh, instance.node));
            } else if let Some(Some(kind)) = self.kinds.get_mut(&instance.kind) {
                if kind.pool.len() < MAX_POOL_PER_KIND {
                    kind.pool.push((instance.mesh, instance.node));
                }
            }
        }
        out
    }
}

/// The vertices of each piece.
fn piece_vertices(template: &pieces::TemplatePieces) -> Vec<Vec<u32>> {
    let mut piece_verts: Vec<Vec<u32>> = vec![Vec::new(); template.piece_centroids.len()];
    for (vi, p) in template.vertex_piece.iter().enumerate() {
        if let Some(list) = piece_verts.get_mut(usize::from(*p)) {
            list.push(u32::try_from(vi).unwrap_or(0));
        }
    }
    piece_verts
}

/// The falling pieces of building `id` standing at `base`.
fn launch(template: &pieces::TemplatePieces, base: &Mat4, id: u16, kind: u8) -> solver::Solver {
    // The bodies: one per piece, at the piece's own place, with a seeded shove.
    let centre = template
        .piece_centroids
        .iter()
        .fold(Vec3::new(0.0, 0.0, 0.0), |s, c| {
            s + base.transform_point(*c)
        })
        .scale(1.0 / template.piece_centroids.len().max(1) as f32);
    let mut rng = Rng::new(fnv(0x9E37_79B9_7F4A_7C15, &[id as u8, kind]));
    let mut solver = solver::Solver::default();
    for (p, centroid) in template.piece_centroids.iter().enumerate() {
        let centroid_w = base.transform_point(*centroid);
        let corners_src = template.piece_corners[p];
        let corners = corners_src.map(|c| base.transform_vector(c));
        let bounds = Vec3::new(
            2.0 * corners_src[1].x.abs(),
            2.0 * corners_src[1].y.abs(),
            2.0 * corners_src[1].z.abs(),
        );
        let mut body = solver::Body::new(p as u16, centroid_w, corners, bounds);
        // The shove: outward from the building's heart, a little up, a tumble. Smaller
        // pieces fly further; the seed is the building, so captures repeat.
        let outward = centroid_w - centre;
        let mut dir = Vec3::new(outward.x, 0.0, outward.z);
        let len = dir.length();
        dir = if len > 1e-4 {
            dir.scale(1.0 / len)
        } else {
            let a = rng.unit() * std::f32::consts::TAU;
            Vec3::new(a.cos(), 0.0, a.sin())
        };
        let size = bounds.x.max(bounds.y).max(bounds.z);
        // A building bursts apart: the push is strong (a few units a second) and fades
        // with the piece's size, so the walls lean out and the planks fly.
        let push = (2.0 + 3.0 * rng.unit()) / (1.0 + 0.12 * size);
        body.vel = Vec3::new(dir.x * push, 1.5 + rng.unit() * 3.0, dir.z * push);
        let axis = Vec3::new(rng.unit() - 0.5, rng.unit() - 0.5, rng.unit() - 0.5);
        let axis_len = axis.length();
        let spin = (2.0 + rng.unit() * 4.0) / (1.0 + 0.25 * size);
        if axis_len > 1e-4 {
            body.angvel = axis.scale(spin / axis_len);
        }
        solver.bodies.push(body);
    }
    solver
}

/// How far the posed pile's highest point stands over the terrain under it, world units.
fn pile_height(
    instance: &Instance,
    template: &pieces::TemplatePieces,
    heights: &HeightGrid,
) -> f32 {
    instance
        .current
        .iter()
        .zip(&template.vertex_piece)
        .filter(|(_, p)| **p != pieces::GUARD_PIECE)
        .map(|(v, _)| {
            let p = instance.base.transform_point(Vec3::from_array(v.position));
            p.y - heights.world_height(p.x, p.z)
        })
        .fold(0.0, f32::max)
}

/// The sink speed of a pile `height` tall: under the ground [`SUNK_BEFORE_DONE`] seconds before
/// the debris goes, never slower than [`SINK_RATE`].
fn sink_speed(height: f32) -> f32 {
    SINK_RATE.max((height + SUNK_MARGIN) / (DONE_TIME - SUNK_BEFORE_DONE - SINK_START))
}

/// Pose one instance's vertex buffer: per piece `base^-1 * T(pos - sink) * R * base * T(-c)`
/// applied to the bind vertex; the bounds guards (and anything without a body) keep the
/// bind pose. Only the pieces that moved since the last pose are redone (`all` poses every
/// piece: the sink moves them all). The vertices are always posed from the bind pose, never
/// from the last frame's pose, which would compound the motion.
fn pose_instance(instance: &mut Instance, sink: f32, all: bool) {
    let (template, piece_verts) = (instance.template.clone(), instance.piece_verts.clone());
    if instance.piece_done.len() != instance.solver.bodies.len() {
        instance.piece_done = vec![false; instance.solver.bodies.len()];
    }
    for (p, body) in instance
        .solver
        .bodies
        .iter()
        .enumerate()
        .take(instance.standing)
    {
        let (Some(centroid), Some(list)) = (template.piece_centroids.get(p), piece_verts.get(p))
        else {
            break;
        };
        if !all && body.asleep && instance.piece_done.get(p).copied().unwrap_or(false) {
            continue;
        }
        if let Some(done) = instance.piece_done.get_mut(p) {
            *done = body.asleep;
        }
        // The body turns about its own heart, which sits at the piece's world centroid
        // (the node's translation included): `base` carries the vertex to world, the offset
        // is taken off in world, and `base^-1` brings the posed vertex back to model space.
        let centre_w = instance.base.transform_point(*centroid);
        let pos = Vec3::new(body.pos.x, body.pos.y - sink, body.pos.z);
        let local = Mat4::from_translation_rotation(pos, body.rot);
        let to_centre = Mat4::from_translation(centre_w.scale(-1.0));
        let m = instance.base_inv * local * to_centre * instance.base;
        for &vi in list {
            let vi = vi as usize;
            let (Some(bind), Some(out)) = (template.vertices.get(vi), instance.current.get_mut(vi))
            else {
                continue;
            };
            out.position = m
                .transform_point(Vec3::from_array(bind.position))
                .to_array();
            out.normal = m.transform_vector(Vec3::from_array(bind.normal)).to_array();
        }
    }
}
