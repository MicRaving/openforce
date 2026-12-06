// SPDX-License-Identifier: GPL-3.0-or-later
//! The draw-ready form of a model: one flat mesh with normals, uv and skin weights, one record per
//! material. Plain arrays, no renderer type, and **no axis conversion**: positions and normals are
//! SF2 model space (y up) and the indices keep the file's winding
//! (`docs/spec/SF2-ASSETS.md`, SF2-ASSETS-DRAW and SF2-ASSETS-WINDING).
//!
//! * Positions come from each mesh's first vertex stream.
//! * Normals and uv come from that stream when its revision carries them (SF2-ASSETS-STREAMS).
//!   A stream without normals gets area-weighted face normals, welded by position bits so that uv
//!   seams do not show; a stream without a known uv gets `(0, 0)`. [`SubModel`] says which.
//! * Skin bone indices are **pose** indices, so a palette is indexed by pose without a remap.

use std::collections::HashMap;

use crate::drs::{Drs, Payload};
use crate::figure::Figure;
use crate::mesh::{Mesh, MeshFile, ROLE_COLOUR, ROLE_SPECULAR};
use crate::srrd::{ChunkPayload, Srrd};

/// Where a sub-mesh's normals came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NormalSource {
    /// Read from the vertex stream.
    Stored,
    /// Computed from the triangles.
    Computed,
}

/// Where a sub-mesh's uv came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UvSource {
    /// Two floats in the stream.
    Float,
    /// Two `i16` divided by 32767.
    Short,
    /// The stream's layout names none; every uv is `(0, 0)`.
    Unknown,
}

/// One mesh of the file inside the flat arrays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubModel {
    /// First vertex in [`ModelData::positions`].
    pub first_vertex: u32,
    /// Vertices of this mesh.
    pub vertex_count: u32,
    /// First entry in [`ModelData::indices`].
    pub first_index: u32,
    /// Indices of this mesh, three per triangle.
    pub index_count: u32,
    /// Index into [`ModelData::materials`].
    pub material: usize,
    /// The first stream's revision word.
    pub revision: u32,
    /// Where the normals came from.
    pub normals: NormalSource,
    /// Where the uv came from.
    pub uvs: UvSource,
}

/// The weights of one vertex: pose indices and their weights as stored. All weights zero means the
/// vertex is unskinned and stays where the bind pose has it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ModelSkin {
    /// Pose indices.
    pub bones: [u32; 4],
    /// Weights; a reader divides by their sum.
    pub weights: [f32; 4],
}

/// One material.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelMaterial {
    /// The `u16` material id, which picks the engine's shader (`0x6426` skinned figure, `0x6470`
    /// rigid part, ...).
    pub class: u16,
    /// The tail's block word (`0xFADED00x`).
    pub block: u32,
    /// The tail's flag word.
    pub flags: u32,
    /// The colour map's name, without extension.
    pub colour: Option<String>,
    /// The specular map's name; its alpha is the team-colour mask.
    pub specular: Option<String>,
    /// A listed texture whose name ends `_nor`.
    pub normal: Option<String>,
    /// The parameter blocks as `(tag in the engine's order, word)`, e.g. `(*b"spcl", 16.0f32 bits)`.
    pub params: Vec<([u8; 4], u32)>,
}

impl ModelMaterial {
    fn of(mesh: &Mesh) -> Self {
        let material = &mesh.material;
        let name = |role| material.texture(role).map(|t| t.name.clone());
        Self {
            class: material.id,
            block: material.block,
            flags: material.flags,
            colour: name(ROLE_COLOUR),
            specular: name(ROLE_SPECULAR),
            normal: material.normal_map().map(|t| t.name.clone()),
            params: material
                .materials
                .iter()
                .map(|block| {
                    let [a, b, c, d] = block.tag.to_le_bytes();
                    ([d, c, b, a], block.value)
                })
                .collect(),
        }
    }
}

/// A whole model, ready for a renderer.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelData {
    /// The caller's name for the model (its path).
    pub name: String,
    /// SF2 model space, y up, as stored.
    pub positions: Vec<[f32; 3]>,
    /// Unit normals, parallel to `positions`.
    pub normals: Vec<[f32; 3]>,
    /// Texture coordinates, parallel to `positions`.
    pub uvs: Vec<[f32; 2]>,
    /// Triangle list over the flat arrays, winding as stored.
    pub indices: Vec<u32>,
    /// One entry per drawn mesh.
    pub submeshes: Vec<SubModel>,
    /// Per vertex weights; `None` for a rigid model.
    pub skin: Option<Vec<ModelSkin>>,
    /// The materials, parallel to `submeshes` as built here.
    pub materials: Vec<ModelMaterial>,
    /// `(min, max)` over the positions.
    pub bounds: ([f32; 3], [f32; 3]),
    /// Triangles dropped because an index pointed past its mesh's vertices.
    pub dropped_triangles: usize,
    /// Skinned vertices whose position found no skin entry, or whose entry named no pose.
    pub unskinned_vertices: usize,
}

impl ModelData {
    /// A skinned figure.
    #[must_use]
    pub fn from_figure(name: &str, figure: &Figure) -> Self {
        let mut model = Self::from_mesh_file(name, &figure.mesh_file);
        let poses = figure.skeleton.len();
        let mut skin = Vec::with_capacity(model.positions.len());
        let mut unskinned = 0;
        for position in &model.positions {
            let entry = figure.skin_for_position(*position);
            let mut out = ModelSkin::default();
            let mut lost = entry.is_none();
            if let Some(entry) = entry {
                let slots = out.bones.iter_mut().zip(out.weights.iter_mut());
                for ((bone, weight), (from, share)) in
                    slots.zip(entry.bones.iter().zip(entry.weights.iter()))
                {
                    if !share.is_finite() || *share <= 0.0 {
                        continue;
                    }
                    match u32::try_from(*from) {
                        Ok(pose) if (pose as usize) < poses => {
                            *bone = pose;
                            *weight = *share;
                        }
                        _ => lost = true,
                    }
                }
            }
            if lost {
                unskinned += 1;
            }
            skin.push(out);
        }
        model.skin = Some(skin);
        model.unskinned_vertices = unskinned;
        model
    }

    /// A rigid model (a weapon, a shield, a building part) from a `.drs`; `None` when it has no
    /// mesh file.
    #[must_use]
    pub fn from_rigid(name: &str, drs: &Drs) -> Option<Self> {
        drs.nodes().iter().find_map(|node| match &node.payload {
            Payload::MeshFile(mesh_file) => Some(Self::from_mesh_file(name, mesh_file)),
            _ => None,
        })
    }

    /// A rigid model from the older `srrd` container.
    #[must_use]
    pub fn from_rigid_srrd(name: &str, srrd: &Srrd) -> Option<Self> {
        srrd.chunks().iter().find_map(|chunk| match &chunk.payload {
            ChunkPayload::MeshFile(mesh_file) => Some(Self::from_mesh_file(name, mesh_file)),
            _ => None,
        })
    }

    /// The flat form of a mesh file, without skin.
    #[must_use]
    pub fn from_mesh_file(name: &str, mesh_file: &MeshFile) -> Self {
        let mut model = Self {
            name: name.to_string(),
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
            materials: Vec::new(),
            bounds: ([0.0; 3], [0.0; 3]),
            dropped_triangles: 0,
            unskinned_vertices: 0,
        };
        for mesh in &mesh_file.meshes {
            model.push(mesh);
        }
        model.bounds = bounds_of(&model.positions);
        model
    }

    fn push(&mut self, mesh: &Mesh) {
        // The stream length was checked against the vertex count when it was read; a mesh without
        // a position stream has nothing to draw.
        let Some(stream) = mesh.position_stream() else {
            return;
        };
        let count = mesh.vertex_count as usize;
        let positions: Vec<[f32; 3]> = (0..count).map_while(|i| stream.position(i)).collect();
        if positions.len() != count {
            return;
        }
        let first_vertex = u32::try_from(self.positions.len()).unwrap_or(u32::MAX);
        let mut local = Vec::with_capacity(mesh.indices.len());
        for triangle in mesh.triangles() {
            if triangle.iter().all(|i| usize::from(*i) < count) {
                local.extend(triangle.iter().map(|i| u32::from(*i)));
            } else {
                self.dropped_triangles += 1;
            }
        }

        let layout = stream.layout();
        let (normals, normal_source) = if layout.normal.is_some() {
            let computed = computed_normals(&positions, &local);
            let stored = (0..count)
                .map(|i| {
                    // A degenerate stored normal takes the computed one.
                    stream
                        .normal(i)
                        .and_then(unit)
                        .or_else(|| computed.get(i).copied())
                        .unwrap_or(UP)
                })
                .collect();
            (stored, NormalSource::Stored)
        } else {
            (computed_normals(&positions, &local), NormalSource::Computed)
        };
        let uv_source = match layout.uv {
            Some(_) if layout.uv_short => UvSource::Short,
            Some(_) => UvSource::Float,
            None => UvSource::Unknown,
        };
        let uvs = (0..count).map(|i| {
            stream
                .uv(i)
                .filter(|uv| uv.iter().all(|v| v.is_finite()))
                .unwrap_or([0.0; 2])
        });

        let first_index = u32::try_from(self.indices.len()).unwrap_or(u32::MAX);
        self.submeshes.push(SubModel {
            first_vertex,
            vertex_count: mesh.vertex_count,
            first_index,
            index_count: u32::try_from(local.len()).unwrap_or(u32::MAX),
            material: self.materials.len(),
            revision: stream.revision,
            normals: normal_source,
            uvs: uv_source,
        });
        self.materials.push(ModelMaterial::of(mesh));
        self.uvs.extend(uvs);
        self.positions.extend(positions);
        self.normals.extend(normals);
        self.indices
            .extend(local.iter().map(|i| i.saturating_add(first_vertex)));
    }
}

/// The normal given to a vertex no triangle gives a direction.
const UP: [f32; 3] = [0.0, 1.0, 0.0];

fn unit(v: [f32; 3]) -> Option<[f32; 3]> {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (length.is_finite() && length > 1e-12).then(|| [v[0] / length, v[1] / length, v[2] / length])
}

/// `(b - a) x (c - a)`: twice the triangle's area along its normal. Shipped normals point along
/// this vector for the stored index order (SF2-ASSETS-WINDING).
#[must_use]
pub fn face_vector(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ]
}

/// Area-weighted vertex normals, summed over every vertex at the same position.
fn computed_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let key = |p: &[f32; 3]| [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()];
    let mut sums: HashMap<[u32; 3], [f32; 3]> = HashMap::with_capacity(positions.len());
    for triangle in indices.as_chunks::<3>().0 {
        let corner = |i: u32| positions.get(i as usize).copied();
        let (Some(a), Some(b), Some(c)) = (
            corner(triangle[0]),
            corner(triangle[1]),
            corner(triangle[2]),
        ) else {
            continue;
        };
        let face = face_vector(a, b, c);
        if !face.iter().all(|v| v.is_finite()) {
            continue;
        }
        for p in [a, b, c] {
            let sum = sums.entry(key(&p)).or_insert([0.0; 3]);
            for (slot, value) in sum.iter_mut().zip(face) {
                *slot += value;
            }
        }
    }
    positions
        .iter()
        .map(|p| sums.get(&key(p)).copied().and_then(unit).unwrap_or(UP))
        .collect()
}

fn bounds_of(positions: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    let mut finite = positions.iter().filter(|p| p.iter().all(|v| v.is_finite()));
    let Some(first) = finite.next() else {
        return ([0.0; 3], [0.0; 3]);
    };
    let mut min = *first;
    let mut max = *first;
    for p in finite {
        for ((low, high), v) in min.iter_mut().zip(max.iter_mut()).zip(p) {
            *low = low.min(*v);
            *high = high.max(*v);
        }
    }
    (min, max)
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
    use crate::mesh::{Bounds, Material, Stream, BLOCK_2};

    fn mesh(revision: u32, stride: u32, vertices: &[[f32; 3]], indices: &[u16]) -> Mesh {
        let mut data = Vec::new();
        for v in vertices {
            let start = data.len();
            for f in v {
                data.extend_from_slice(&f.to_le_bytes());
            }
            data.resize(start + stride as usize, 0);
        }
        Mesh {
            vertex_count: u32::try_from(vertices.len()).unwrap_or(0),
            indices: indices.to_vec(),
            streams: vec![Stream {
                revision,
                stride,
                data,
            }],
            bounds: Bounds::default(),
            material_id: 0x6470,
            material: Material {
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
        }
    }

    fn file(meshes: Vec<Mesh>) -> MeshFile {
        MeshFile {
            variant: crate::mesh::MeshVariant::PlainCount,
            bounds: Bounds::default(),
            meshes,
            tail: Vec::new(),
        }
    }

    #[test]
    fn missing_normals_are_welded_by_position_and_meshes_are_rebased() {
        let quad = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        // A second copy of vertex 0 (a uv seam) that only the second triangle uses.
        let seam = [quad[0], quad[1], quad[2], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let model = ModelData::from_mesh_file(
            "t",
            &file(vec![
                mesh(0x0002_8001, 24, &seam, &[0, 1, 2, 3, 2, 4, 0, 1, 9]),
                mesh(0x0000_0801, 24, &quad, &[0, 1, 2]),
            ]),
        );
        assert_eq!(model.dropped_triangles, 1);
        assert_eq!(model.submeshes.len(), 2);
        assert_eq!(model.submeshes[0].normals, NormalSource::Computed);
        assert_eq!(model.submeshes[0].uvs, UvSource::Float);
        assert_eq!(model.submeshes[1].uvs, UvSource::Unknown);
        assert_eq!(model.normals[0], model.normals[3], "welded");
        assert!(model.normals[0][2] > 0.5, "{:?}", model.normals[0]);
        assert_eq!(model.normals[5], [0.0, 0.0, 1.0]);
        assert_eq!(&model.indices[6..], &[5, 6, 7]);
        assert_eq!(model.bounds, ([0.0; 3], [1.0; 3]));
        assert!(model.skin.is_none());
    }

    #[test]
    fn a_figure_vertex_takes_its_pose_indices_and_a_bad_bone_is_counted() {
        use crate::classes::{Geometry, GeometryVertex, Skin, SkinVertex};
        let corners = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let skeleton = crate::skeleton::Skeleton {
            magic: crate::skeleton::SKELETON_MAGIC,
            version: 2,
            poses: vec![crate::skeleton::BindPose {
                points: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]],
                words: [-1, 0, 0, 0],
            }],
            bones: Vec::new(),
            tail: Vec::new(),
        };
        let weights = |bone| SkinVertex {
            weights: [1.0, 0.0, 0.0, 0.0],
            bones: [bone, 0, 0, 0],
        };
        let figure = Figure::new(
            file(vec![mesh(0x0002_0801, 32, &corners, &[0, 1, 2])]),
            skeleton,
            Skin {
                version: 1,
                vertices: vec![weights(0), weights(5)],
            },
            Geometry {
                version: 1,
                indices: Vec::new(),
                vertices: corners[..2]
                    .iter()
                    .map(|p| GeometryVertex {
                        position: *p,
                        extra: 0.0,
                    })
                    .collect(),
            },
        )
        .expect("figure");
        let model = ModelData::from_figure("f", &figure);
        let skin = model.skin.as_ref().expect("skinned");
        assert_eq!(skin[0].weights, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(skin[1].weights, [0.0; 4], "pose 5 does not exist");
        assert_eq!(skin[2].weights, [0.0; 4], "no entry");
        assert_eq!(model.unskinned_vertices, 2);
        // All stored normals are zero here, so the computed one stands in.
        assert_eq!(model.normals[0], [0.0, 0.0, 1.0]);
    }
}
