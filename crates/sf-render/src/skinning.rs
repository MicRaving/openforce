// SPDX-License-Identifier: GPL-3.0-or-later
//! GPU skinning of the figures (ours, perf4-r40; `docs/spec/PERF-01.md` "perf4-r40").
//!
//! A figure's pose used to be skinned on the CPU ([`crate::FigureModel::pose_blended_carry_rest`])
//! and every posed figure's whole vertex buffer sent to the GPU each frame. Now the model's bind
//! mesh and its skin binding go up **once** ([`SkinSource`]), and a pose sends only its bone
//! palette ([`SkinPose`]); a compute pass ([`GpuSkinner`]) writes the posed vertices into the
//! figure's own vertex buffer before the frame's passes run. Every pass that draws a figure (the
//! main pass, the sun's shadow map, the godray mask, the water's mirror, the silhouettes, the
//! translucent pass) reads that buffer as before, so none of them changes.
//!
//! The rule is the CPU path's, step for step (RENDER-06-FIGURES): per vertex the four weights
//! (the `.msb`'s bytes / 255) are summed, a vertex whose sum is not finite or at most `1e-6`
//! keeps its bind position, otherwise the position is `sum(w * M p) * (1 / sum)` over the
//! weights above zero whose bone the palette holds and the normal `normalize(sum(w * M n))`
//! (`+y` when degenerate); a part whose skeleton does not match the clip keeps its bind pose;
//! then the whole mesh turns to the drawn heading about the mesh's `z`, swaps to `y` up and is
//! scaled; the goods a worker does not carry collapse to the origin. A corpse's rest transform
//! (its grounding reads every posed vertex) stays on the CPU path.
//!
//! [`SkinPose::cpu_vertices`] is the same rule on the CPU: the reference the tests compare the
//! CPU path and the GPU against. (The renderer already needs compute shaders for the water.)

use crate::math::{Mat4, Vec3};
use crate::scene::Vertex;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// A part's mode bit: the part is skinned by the palette (else it keeps its bind pose).
pub const PART_SKINNED: u32 = 1;
/// A part's mode bit: the part is a good the worker does not carry, collapsed to the origin.
pub const PART_COLLAPSED: u32 = 2;
/// A vertex's flag bit: its weights are usable (their sum finite and above `1e-6`).
const VERTEX_SKINNED: u32 = 1 << 31;
/// The part index's bits in a vertex's flags.
const VERTEX_PART: u32 = 0xFFFF;
/// The vertices one compute workgroup skins.
const WORKGROUP: u32 = 64;
/// A job's header stride in the uniform buffer (the dynamic-offset alignment every adapter
/// accepts).
const JOB_STRIDE: u64 = 512;

/// One vertex of a [`SkinSource`], as the compute shader reads it (64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SourceVertex {
    /// Mesh space (z up), the bind pose.
    pub position: [f32; 3],
    /// The part index (low 16 bits) and [`VERTEX_SKINNED`].
    pub flags: u32,
    pub normal: [f32; 3],
    /// `1 / sum(weights)`, as the CPU path divides.
    pub inv_total: f32,
    /// Skeleton bone indices of the vertex's part.
    pub bones: [u32; 4],
    /// The weights; a bone the part's skeleton does not hold has its weight zeroed (the CPU
    /// path skips it, after summing it into the total).
    pub weights: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<SourceVertex>() == 64);

/// A model's bind mesh and skin binding, uploaded once per figure mesh.
#[derive(Debug)]
pub struct SkinSource {
    id: u64,
    vertices: Vec<SourceVertex>,
    /// The texture coordinates, for the CPU fallback's whole vertices.
    uvs: Vec<[f32; 2]>,
}

impl SkinSource {
    /// A source from the bind vertices and each vertex's part and skin entry (`None`: the
    /// vertex belongs to a part without a skin binding). `bone_counts[part]` is how many
    /// matrices the part's rig has.
    pub fn new(
        vertices: &[Vertex],
        part_of: impl Fn(usize) -> (u16, Option<crate::scene::SkinVertex>),
        bone_counts: &[usize],
    ) -> SkinSource {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut out = Vec::with_capacity(vertices.len());
        for (i, v) in vertices.iter().enumerate() {
            let (part, skin) = part_of(i);
            let mut sv = SourceVertex {
                position: v.position,
                flags: u32::from(part) & VERTEX_PART,
                normal: v.normal,
                inv_total: 0.0,
                bones: [0; 4],
                weights: [0.0; 4],
            };
            if let Some(skin) = skin {
                let total = skin.total_weight();
                if total.is_finite() && total > 1e-6 {
                    sv.flags |= VERTEX_SKINNED;
                    sv.inv_total = 1.0 / total;
                    let bones = bone_counts.get(usize::from(part)).copied().unwrap_or(0);
                    sv.bones = skin.bone;
                    for (w, (bone, weight)) in
                        sv.weights.iter_mut().zip(skin.bone.iter().zip(skin.weight))
                    {
                        *w = if (*bone as usize) < bones {
                            weight
                        } else {
                            0.0
                        };
                    }
                }
            }
            out.push(sv);
        }
        SkinSource {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            vertices: out,
            uvs: vertices.iter().map(|v| v.uv).collect(),
        }
    }

    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    pub fn vertices(&self) -> &[SourceVertex] {
        &self.vertices
    }
}

/// One part's entry of a pose: where its rig's matrices start in the palette, how many there
/// are, and its mode ([`PART_SKINNED`], [`PART_COLLAPSED`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartPose {
    pub palette: u32,
    pub bones: u32,
    pub mode: u32,
}

/// A figure's pose for the GPU: the bone palette (every rig the skinned parts use, each matrix
/// `world_pose * inverse(world_reference)`), the parts' entries and the turn and size.
#[derive(Clone, Debug)]
pub struct SkinPose {
    pub source: Arc<SkinSource>,
    pub palette: Vec<Mat4>,
    pub parts: Vec<PartPose>,
    /// `(sin, cos)` of the turn about the mesh's z (`yaw - MESH_FORWARD_YAW`).
    pub turn: (f32, f32),
    pub scale: f32,
    /// The model's cloth, when `cloth_physics` is on and the model has some
    /// ([`crate::cloth`]): simulated after this pose is skinned.
    pub cloth: Option<Arc<crate::cloth::ClothSource>>,
}

impl SkinPose {
    /// The posed vertices on the CPU: the rule the compute shader runs, written out the way the
    /// CPU skinning writes it, so it reproduces that path exactly.
    pub fn cpu_vertices(&self) -> Vec<Vertex> {
        self.cpu_vertices_with_face(None)
    }

    /// [`SkinPose::cpu_vertices`] with a face's shapes added to the bind positions before the
    /// palette (faceF1-r41, `face_morph.rs`): the rule the compute shader's morph hook runs.
    pub fn cpu_vertices_with_face(
        &self,
        face: Option<&crate::face_morph::FaceDraw>,
    ) -> Vec<Vertex> {
        let (sin, cos) = self.turn;
        let orient = |a: [f32; 3]| {
            let x = a[0] * cos - a[1] * sin;
            let y = a[0] * sin + a[1] * cos;
            [x, a[2], y]
        };
        self.source
            .vertices
            .iter()
            .enumerate()
            .map(|(i, sv)| {
                let index = sv.flags & VERTEX_PART;
                let mut part = self.parts.get(index as usize).copied().unwrap_or(PartPose {
                    palette: 0,
                    bones: 0,
                    mode: 0,
                });
                if let Some(f) = face {
                    part.mode = f.morph.part_mode(index, part.mode);
                }
                let (bind, bind_normal) = match face {
                    Some(f) => f
                        .morph
                        .morphed_vertex(i as u32, sv.position, sv.normal, &f.weights),
                    None => (sv.position, sv.normal),
                };
                let mut position = bind;
                let mut normal = bind_normal;
                if bind_normal != sv.normal {
                    normal = Vec3::from_array(bind_normal)
                        .normalize_or(Vec3::Y)
                        .to_array();
                }
                if part.mode & PART_SKINNED != 0 && sv.flags & VERTEX_SKINNED != 0 {
                    let mut p = Vec3::ZERO;
                    let mut n = Vec3::ZERO;
                    for (w, bone) in sv.weights.iter().zip(sv.bones) {
                        if *w <= 0.0 || bone >= part.bones {
                            continue;
                        }
                        let Some(m) = self.palette.get((part.palette + bone) as usize) else {
                            continue;
                        };
                        p = p + m.transform_point(Vec3::from_array(bind)).scale(*w);
                        n = n + m.transform_vector(Vec3::from_array(bind_normal)).scale(*w);
                    }
                    position = p.scale(sv.inv_total).to_array();
                    normal = n.normalize_or(Vec3::Y).to_array();
                }
                let mut position = orient(position).map(|c| c * self.scale);
                if part.mode & PART_COLLAPSED != 0 {
                    position = [0.0; 3];
                }
                Vertex {
                    position,
                    normal: orient(normal),
                    uv: self.source.uvs.get(i).copied().unwrap_or([0.0; 2]),
                }
            })
            .collect()
    }
}

/// The compute shader. `src` and `dst` are the figure's own buffers, `job` the pose's header
/// (vertex count, palette base, part base; sin, cos, scale), `palette` and `parts` the frame's.
const SKIN_WGSL: &str = r#"
struct SourceVertex {
    position: vec3<f32>,
    flags: u32,
    normal: vec3<f32>,
    inv_total: f32,
    bones: vec4<u32>,
    weights: vec4<f32>,
};
struct Job {
    head: vec4<u32>,
    turn: vec4<f32>,
    // The face (faceF1-r41, face2-ingame-r55): the morphed range's first vertex and count, and
    // where its per-vertex headers and its entries start in the source (in vec4s).
    morph: vec4<u32>,
    // The target weights, four a vec4 (`face_morph::MAX_TARGETS`).
    w: array<vec4<f32>, 16>,
};
// The source is read as raw words: the vertices (four vec4s each, as `SourceVertex`), then, when
// the mesh has a face, its morph: one header vec4 per morphed vertex `[first entry, count]` from
// `job.morph.z`, and the entries, two vec4s each (`[dx, dy, dz, target]`, `[nx, ny, nz, 0]`),
// from `job.morph.w`. One buffer, because the device allows four storage buffers per stage.
@group(0) @binding(0) var<storage, read> src: array<vec4<u32>>;
@group(0) @binding(1) var<storage, read_write> dst: array<f32>;

fn load_vertex(i: u32) -> SourceVertex {
    let a = src[i * 4u];
    let b = src[i * 4u + 1u];
    var v: SourceVertex;
    v.position = bitcast<vec3<f32>>(a.xyz);
    v.flags = a.w;
    v.normal = bitcast<vec3<f32>>(b.xyz);
    v.inv_total = bitcast<f32>(b.w);
    v.bones = src[i * 4u + 2u];
    v.weights = bitcast<vec4<f32>>(src[i * 4u + 3u]);
    return v;
}

@group(1) @binding(0) var<uniform> job: Job;
@group(1) @binding(1) var<storage, read> palette: array<mat4x4<f32>>;
@group(1) @binding(2) var<storage, read> parts: array<vec4<u32>>;

@compute @workgroup_size(64)
fn skin(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= job.head.x) {
        return;
    }
    let v = load_vertex(i);
    let index = v.flags & 0xFFFFu;
    var part = vec4<u32>(0u);
    if (index < job.head.w) {
        part = parts[job.head.z + index];
    }
    // The face hook: the shapes move the bind position and normal before the palette, summed in
    // the entries' order (`FaceMorph::morphed_vertex` is the same rule on the CPU).
    var base = v.position;
    var bind_n = v.normal;
    var turned = false;
    if (job.morph.y != 0u && i >= job.morph.x && i - job.morph.x < job.morph.y) {
        let h = src[job.morph.z + (i - job.morph.x)];
        for (var e = 0u; e < h.y; e = e + 1u) {
            let a = src[job.morph.w + (h.x + e) * 2u];
            let b = src[job.morph.w + (h.x + e) * 2u + 1u];
            let w = job.w[(a.w >> 2u) & 15u][a.w & 3u];
            base = base + bitcast<vec3<f32>>(a.xyz) * w;
            let dn = bitcast<vec3<f32>>(b.xyz) * w;
            bind_n = bind_n + dn;
            turned = turned || any(dn != vec3<f32>(0.0));
        }
    }
    var p = base;
    var n = v.normal;
    if (turned) {
        let len = sqrt(dot(bind_n, bind_n));
        n = select(vec3<f32>(0.0, 1.0, 0.0), bind_n / len, len > 1e-12);
    }
    if ((part.z & 1u) != 0u && (v.flags & 0x80000000u) != 0u) {
        var ap = vec3<f32>(0.0);
        var an = vec3<f32>(0.0);
        for (var k = 0u; k < 4u; k = k + 1u) {
            let w = v.weights[k];
            let bone = v.bones[k];
            if (w > 0.0 && bone < part.y) {
                let m = palette[job.head.y + part.x + bone];
                ap = ap + (m * vec4<f32>(base, 1.0)).xyz * w;
                an = an + (m * vec4<f32>(bind_n, 0.0)).xyz * w;
            }
        }
        p = ap * v.inv_total;
        let len = sqrt(dot(an, an));
        if (len > 1e-12 && len <= 3.4028235e38) {
            n = an * (1.0 / len);
        } else {
            n = vec3<f32>(0.0, 1.0, 0.0);
        }
    }
    let s = job.turn.x;
    let c = job.turn.y;
    var out_p = vec3<f32>(p.x * c - p.y * s, p.z, p.x * s + p.y * c) * job.turn.z;
    let out_n = vec3<f32>(n.x * c - n.y * s, n.z, n.x * s + n.y * c);
    if ((part.z & 2u) != 0u) {
        out_p = vec3<f32>(0.0);
    }
    let o = i * 8u;
    dst[o] = out_p.x;
    dst[o + 1u] = out_p.y;
    dst[o + 2u] = out_p.z;
    dst[o + 3u] = out_n.x;
    dst[o + 4u] = out_n.y;
    dst[o + 5u] = out_n.z;
}
"#;

/// The job header the shader's `Job` reads.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct JobHeader {
    head: [u32; 4],
    turn: [f32; 4],
    /// The morphed range's first vertex and count (0: no face), and where its headers and
    /// entries start in the source, in vec4s.
    morph: [u32; 4],
    weights: [[f32; 4]; crate::face_morph::MAX_TARGETS / 4],
}

const _: () = assert!(std::mem::size_of::<JobHeader>() as u64 <= JOB_STRIDE);

/// A figure's **posed vertex range** (perf5-r41): where in the GPU's shared figure buffers
/// the figure's posed vertices live. The skinning pass writes the range after the pose is
/// uploaded; a later pass over the same vertices (cloth, FIG-r41) targets the same range, once
/// the skinning is encoded and before any draw reads it.
#[derive(Clone, PartialEq)]
pub struct PosedRange {
    /// The buffer (usage `VERTEX | STORAGE | COPY_DST`).
    pub buffer: wgpu::Buffer,
    /// The range's first byte (a multiple of 256, the storage binding alignment) and its length.
    pub offset: u64,
    pub size: u64,
}

impl PosedRange {
    /// The range as a storage binding.
    pub fn binding(&self) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.buffer,
            offset: self.offset,
            size: std::num::NonZeroU64::new(self.size),
        })
    }

    /// How many vertices the range holds.
    pub fn vertices(&self) -> u64 {
        self.size / crate::scene::VERTEX_BYTES as u64
    }
}

/// A figure mesh's uploaded source and its bind group (source and the mesh's vertex buffer).
struct MeshSkin {
    source_id: u64,
    /// The vertex range the group writes (a moved range remakes the group).
    target: PosedRange,
    _source: wgpu::Buffer,
    group: wgpu::BindGroup,
    vertices: u32,
    /// faceF1-r41: the face morph the group binds (0: the empty one).
    morph_id: u64,
}

/// The frame's shared buffers and their bind group, grown as needed.
struct FrameBuffers {
    jobs: wgpu::Buffer,
    palette: wgpu::Buffer,
    parts: wgpu::Buffer,
    group: wgpu::BindGroup,
    capacity: (u64, u64, u64),
}

/// The poses waiting for the next frame's compute pass.
#[derive(Default)]
struct Pending {
    poses: BTreeMap<usize, SkinPose>,
}

/// The GPU side: the pipeline, each figure mesh's upload, the frame's buffers and the poses
/// waiting for the next frame.
pub struct GpuSkinner {
    pipeline: wgpu::ComputePipeline,
    mesh_layout: wgpu::BindGroupLayout,
    frame_layout: wgpu::BindGroupLayout,
    meshes: BTreeMap<usize, MeshSkin>,
    frame: Option<FrameBuffers>,
    pending: Pending,
    /// faceF1-r41: the meshes whose head is morphed now, with the shape weights.
    faced: BTreeMap<usize, (Arc<crate::face_morph::FaceMorph>, Vec<f32>)>,
    /// The one store of last poses: of each faced mesh (skinned again when only its face
    /// changed) and of each cloth figure (skinned again every frame, as its cloth steps).
    last: BTreeMap<usize, SkinPose>,
    /// The last pose of each plain humanoid (a cloth source without particles, RENDER-10-J): not
    /// skinned again, its capsules are posed only when a cloth figure is within reach.
    bodies: BTreeMap<usize, SkinPose>,
    /// Meshes whose face changed this frame and need their pose skinned again.
    refresh: std::collections::BTreeSet<usize>,
    /// The cloth pass (figure-r41).
    cloth: crate::cloth::GpuCloth,
}

impl GpuSkinner {
    pub fn new(device: &wgpu::Device) -> GpuSkinner {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render skinning"),
            source: wgpu::ShaderSource::Wgsl(SKIN_WGSL.into()),
        });
        let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let mesh_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render skinning mesh"),
            entries: &[storage(0, true), storage(1, false)],
        });
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render skinning frame"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<JobHeader>() as u64
                        ),
                    },
                    count: None,
                },
                storage(1, true),
                storage(2, true),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render skinning"),
            bind_group_layouts: &[Some(&mesh_layout), Some(&frame_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("sf-render skinning"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("skin"),
            compilation_options: Default::default(),
            cache: None,
        });
        GpuSkinner {
            faced: BTreeMap::new(),
            last: BTreeMap::new(),
            bodies: BTreeMap::new(),
            refresh: Default::default(),
            pipeline,
            mesh_layout,
            frame_layout,
            meshes: BTreeMap::new(),
            frame: None,
            pending: Pending::default(),
            cloth: crate::cloth::GpuCloth::new(device),
        }
    }

    /// Hold `pose` for `mesh` until the next frame (a later pose of the same mesh replaces it).
    pub fn queue(&mut self, mesh: usize, pose: SkinPose) {
        let on = crate::cloth::enabled();
        let cloth = pose.cloth.as_ref().filter(|_| on);
        let simulated = cloth.is_some_and(|c| !c.particles.is_empty());
        if self.faced.contains_key(&mesh) || simulated {
            self.last.insert(mesh, pose.clone());
        } else {
            self.last.remove(&mesh);
        }
        if cloth.is_some() && !simulated {
            self.bodies.insert(mesh, pose.clone());
        } else {
            self.bodies.remove(&mesh);
        }
        self.pending.poses.insert(mesh, pose);
    }

    /// faceF1-r41: morph `mesh`'s head by `weights` from the next frame's pass on (the pose
    /// last queued is skinned again with them when no new one comes).
    pub fn set_face(
        &mut self,
        mesh: usize,
        morph: &Arc<crate::face_morph::FaceMorph>,
        weights: &[f32],
    ) {
        let same = self
            .faced
            .get(&mesh)
            .is_some_and(|(m, w)| m.id() == morph.id() && w.as_slice() == weights);
        if !same {
            self.faced.insert(mesh, (morph.clone(), weights.to_vec()));
            self.refresh.insert(mesh);
            // A pose queued before the face came is the one to skin the morph into.
            if let Some(pose) = self.pending.poses.get(&mesh) {
                self.last.insert(mesh, pose.clone());
            }
        }
    }

    /// faceF1-r41: put `mesh`'s shipped head back.
    pub fn clear_face(&mut self, mesh: usize) {
        if self.faced.remove(&mesh).is_some() {
            self.refresh.insert(mesh);
        }
    }

    /// Forget the held poses of `mesh` (its vertices were just written whole).
    pub fn cancel(&mut self, mesh: usize) {
        self.pending.poses.remove(&mesh);
        self.last.remove(&mesh);
        self.bodies.remove(&mesh);
        self.refresh.remove(&mesh);
    }

    /// Whether any pose waits.
    pub fn has_pending(&self) -> bool {
        !self.pending.poses.is_empty()
            || !self.refresh.is_empty()
            || self
                .last
                .values()
                .any(|p| p.cloth.as_ref().is_some_and(|c| !c.particles.is_empty()))
    }

    /// The simulated cloth figures' meshes (empty with the cloth off).
    pub fn cloth_meshes(&self) -> impl Iterator<Item = usize> + '_ {
        let on = crate::cloth::enabled();
        self.last
            .iter()
            .filter(move |(_, p)| on && p.cloth.as_ref().is_some_and(|c| !c.particles.is_empty()))
            .map(|(mesh, _)| *mesh)
    }

    /// How the cloth figures are seen from now on ([`crate::cloth::ClothView`]).
    pub fn set_cloth_views(
        &mut self,
        views: std::collections::HashMap<usize, crate::cloth::ClothView>,
    ) {
        self.cloth.set_views(views);
    }

    /// Upload the held poses and encode the pass that skins them into the meshes' vertex
    /// buffers (`vertex_buffer(mesh)`). Returns how many meshes were skinned.
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        vertex_buffer: impl Fn(usize) -> Option<PosedRange>,
        position: impl Fn(usize) -> Option<[f32; 3]>,
    ) -> u32 {
        let mut poses = std::mem::take(&mut self.pending.poses);
        // faceF1-r41: a face that changed on a still figure skins its last pose again.
        for mesh in std::mem::take(&mut self.refresh) {
            if let Some(pose) = self.last.get(&mesh) {
                poses.entry(mesh).or_insert_with(|| pose.clone());
            }
        }
        // A cloth steps every frame: its last pose is skinned again. With the setting off, each
        // such pose is skinned plainly once more and loses its cloth.
        let cloth_on = crate::cloth::enabled();
        if !cloth_on {
            self.bodies.clear();
        }
        for (mesh, pose) in &mut self.last {
            if pose.cloth.as_ref().is_none_or(|c| c.particles.is_empty()) {
                continue;
            }
            if !cloth_on {
                pose.cloth = None;
            }
            poses.entry(*mesh).or_insert_with(|| pose.clone());
        }
        self.last.retain(|mesh, pose| {
            self.faced.contains_key(mesh)
                || pose.cloth.as_ref().is_some_and(|c| !c.particles.is_empty())
        });
        if poses.is_empty() {
            return 0;
        }
        // The frame's data: one header per job, the palettes and the parts end to end.
        let mut headers: Vec<u8> = Vec::new();
        let mut palette: Vec<[[f32; 4]; 4]> = Vec::new();
        let mut parts: Vec<[u32; 4]> = Vec::new();
        let mut jobs: Vec<(usize, u32, u32)> = Vec::new();
        let mut cloths: Vec<(
            usize,
            Arc<crate::cloth::ClothSource>,
            PosedRange,
            u32,
            SkinPose,
        )> = Vec::new();
        for (mesh, pose) in &poses {
            let Some(buffer) = vertex_buffer(*mesh) else {
                continue;
            };
            let face = self.faced.get(mesh).cloned();
            let Some(skin) = self.mesh_skin(
                device,
                queue,
                *mesh,
                &pose.source,
                &buffer,
                face.as_ref().map(|(m, _)| m),
            ) else {
                continue;
            };
            let count = skin.vertices;
            let mut weights = [[0.0f32; 4]; crate::face_morph::MAX_TARGETS / 4];
            if let Some((_, w)) = &face {
                for (k, v) in w.iter().take(crate::face_morph::MAX_TARGETS).enumerate() {
                    if let Some(slot) = weights.get_mut(k / 4).and_then(|q| q.get_mut(k % 4)) {
                        *slot = *v;
                    }
                }
            }
            let header = JobHeader {
                head: [
                    count,
                    palette.len() as u32,
                    parts.len() as u32,
                    pose.parts.len() as u32,
                ],
                turn: [pose.turn.0, pose.turn.1, pose.scale, 0.0],
                // The morph follows the vertices in the source (headers from vec4 `vertices * 4`,
                // then the entries); a mesh whose group holds none (head out of range) is not
                // morphed.
                morph: face.as_ref().map_or([0; 4], |(m, _)| {
                    let held = skin.morph_id == m.id()
                        && u64::from(m.first_vertex()) + u64::from(m.vertex_count())
                            <= u64::from(skin.vertices);
                    let headers = skin.vertices * 4;
                    [
                        m.first_vertex(),
                        if held { m.vertex_count() } else { 0 },
                        headers,
                        headers + m.vertex_count(),
                    ]
                }),
                weights,
            };
            let offset = headers.len() as u32;
            headers.extend_from_slice(bytemuck::bytes_of(&header));
            headers.resize(
                headers.len() + JOB_STRIDE as usize - std::mem::size_of::<JobHeader>(),
                0,
            );
            if let (Some(source), true) = (&pose.cloth, crate::cloth::enabled()) {
                let base = palette.len() as u32
                    + pose.parts.get(source.body_part).map_or(0, |p| p.palette);
                let mut light = pose.clone();
                light.palette = Vec::new();
                cloths.push((*mesh, source.clone(), buffer.clone(), base, light));
            }
            palette.extend(pose.palette.iter().map(|m| m.to_arrays()));
            // A head asset's morph shows its head and collapses the host triangles it replaces.
            parts.extend(pose.parts.iter().enumerate().map(|(k, p)| {
                let mode = face
                    .as_ref()
                    .map_or(p.mode, |(m, _)| m.part_mode(k as u32, p.mode));
                [p.palette, p.bones, mode, 0]
            }));
            jobs.push((*mesh, offset, count));
        }
        // The plain humanoids a cloth figure may meet (RENDER-10-J): their last pose's palette is
        // uploaded, nothing is skinned, and only when a cloth figure is within reach.
        if cloth_on {
            let cloth_at: Vec<[f32; 3]> = cloths
                .iter()
                .filter(|c| !c.1.particles.is_empty())
                .filter_map(|c| position(c.0))
                .collect();
            for (mesh, pose) in &self.bodies {
                let (Some(source), Some(at), Some(buffer)) =
                    (&pose.cloth, position(*mesh), vertex_buffer(*mesh))
                else {
                    continue;
                };
                if poses.contains_key(mesh) {
                    continue;
                }
                let near = cloth_at.iter().any(|c| {
                    let d = [c[0] - at[0], c[1] - at[1], c[2] - at[2]];
                    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() < crate::cloth::NEIGHBOUR_REACH
                });
                if !near {
                    continue;
                }
                let base = palette.len() as u32
                    + pose.parts.get(source.body_part).map_or(0, |p| p.palette);
                let mut light = pose.clone();
                light.palette = Vec::new();
                cloths.push((*mesh, source.clone(), buffer, base, light));
                palette.extend(pose.palette.iter().map(|m| m.to_arrays()));
            }
        }
        if jobs.is_empty() {
            return 0;
        }
        if palette.is_empty() {
            palette.push(Mat4::IDENTITY.to_arrays());
        }
        if parts.is_empty() {
            parts.push([0; 4]);
        }
        let sizes = (
            headers.len() as u64,
            (palette.len() * 64) as u64,
            (parts.len() * 16) as u64,
        );
        self.ensure_frame(device, sizes);
        let Some(frame) = self.frame.as_ref() else {
            return 0;
        };
        queue.write_buffer(&frame.jobs, 0, &headers);
        queue.write_buffer(&frame.palette, 0, bytemuck::cast_slice(&palette));
        queue.write_buffer(&frame.parts, 0, bytemuck::cast_slice(&parts));
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("sf-render skinning"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        let mut skinned = 0;
        for (mesh, offset, count) in jobs {
            let Some(skin) = self.meshes.get(&mesh) else {
                continue;
            };
            pass.set_bind_group(0, &skin.group, &[]);
            pass.set_bind_group(1, &frame.group, &[offset]);
            pass.dispatch_workgroups(count.div_ceil(WORKGROUP), 1, 1);
            skinned += 1;
        }
        if !cloths.is_empty() {
            let jobs: Vec<crate::cloth::ClothJob<'_>> = cloths
                .iter()
                .map(
                    |(mesh, source, buffer, base, pose)| crate::cloth::ClothJob {
                        mesh: *mesh,
                        source,
                        vertex_buffer: buffer.clone(),
                        palette_base: *base,
                        turn: pose.turn,
                        scale: pose.scale,
                        position: position(*mesh),
                    },
                )
                .collect();
            self.cloth
                .encode(device, queue, &mut pass, &frame.palette, &jobs);
        }
        skinned
    }

    /// The mesh's uploaded source, made (or remade, for a new model) as needed.
    fn mesh_skin(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: usize,
        source: &Arc<SkinSource>,
        vertex_buffer: &PosedRange,
        morph: Option<&Arc<crate::face_morph::FaceMorph>>,
    ) -> Option<&MeshSkin> {
        let morph_id = morph.map_or(0, |m| m.id());
        let fresh = self.meshes.get(&mesh).is_none_or(|m| {
            m.source_id != source.id || m.target != *vertex_buffer || m.morph_id != morph_id
        });
        if fresh {
            let capacity = vertex_buffer.vertices();
            let vertices = (source.vertices.len() as u64).min(capacity) as u32;
            if vertices == 0 {
                self.meshes.remove(&mesh);
                return None;
            }
            let data = source.vertices.get(..vertices as usize)?;
            // The vertices, then the face's morph when the mesh has one (the shader reads it
            // from vec4 `vertices * 4`; a head past the mesh's end is not morphed).
            let (headers, entries): (&[[u32; 4]], &[[u32; 4]]) = match morph {
                Some(m) if m.first_vertex() as u64 + m.vertex_count() as u64 <= vertices as u64 => {
                    m.gpu_words()
                }
                _ => (&[], &[]),
            };
            let deltas: Vec<[u32; 4]> = headers.iter().chain(entries).copied().collect();
            let bytes = (std::mem::size_of_val(data) + std::mem::size_of_val(&deltas[..])) as u64;
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sf-render skin source"),
                size: bytes,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buffer, 0, bytemuck::cast_slice(data));
            if !deltas.is_empty() {
                queue.write_buffer(
                    &buffer,
                    std::mem::size_of_val(data) as u64,
                    bytemuck::cast_slice(&deltas),
                );
            }
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sf-render skin mesh"),
                layout: &self.mesh_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: vertex_buffer.binding(),
                    },
                ],
            });
            self.meshes.insert(
                mesh,
                MeshSkin {
                    source_id: source.id,
                    target: vertex_buffer.clone(),
                    _source: buffer,
                    group,
                    vertices,
                    morph_id,
                },
            );
        }
        self.meshes.get(&mesh)
    }

    fn ensure_frame(&mut self, device: &wgpu::Device, (jobs, palette, parts): (u64, u64, u64)) {
        let fits = self.frame.as_ref().is_some_and(|f| {
            f.capacity.0 >= jobs && f.capacity.1 >= palette && f.capacity.2 >= parts
        });
        if fits {
            return;
        }
        let old = self.frame.as_ref().map_or((0, 0, 0), |f| f.capacity);
        let grow = |need: u64, had: u64| need.max(had).next_power_of_two().max(256);
        let capacity = (grow(jobs, old.0), grow(palette, old.1), grow(parts, old.2));
        let buffer = |label: &str, size: u64, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let jobs = buffer(
            "sf-render skin jobs",
            capacity.0,
            wgpu::BufferUsages::UNIFORM,
        );
        let palette = buffer(
            "sf-render skin palette",
            capacity.1,
            wgpu::BufferUsages::STORAGE,
        );
        let parts = buffer(
            "sf-render skin parts",
            capacity.2,
            wgpu::BufferUsages::STORAGE,
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render skin frame"),
            layout: &self.frame_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &jobs,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<JobHeader>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: palette.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: parts.as_entire_binding(),
                },
            ],
        });
        self.frame = Some(FrameBuffers {
            jobs,
            palette,
            parts,
            group,
            capacity,
        });
    }
}
