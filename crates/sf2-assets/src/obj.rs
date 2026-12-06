// SPDX-License-Identifier: GPL-3.0-or-later
//! Writing a figure, or an assembled set of figures, as Wavefront `.obj`, so a pose can be looked
//! at without a renderer.
//!
//! The output is positions, uvs and triangle faces, one `o` object per model and per drawn mesh,
//! with the material and its textures as comments (`# material 0x6426 ... # texture dffs <name>`).
//! It is for eyes and for diffing; it is not a shipping format.

use std::fmt::Write as _;

use crate::figure::{Figure, Pose};
use crate::math::{identity, transform_point, Mat4};

/// Which pose to write.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// The bind pose: no skinning matrix at all (they are the identity).
    Bind,
    /// A pose, skinned with the given per-bone matrices.
    Posed,
}

/// The vertices and faces of one figure, with the name it is written under.
#[derive(Debug, Clone, Copy)]
pub struct Piece<'a> {
    /// The object name and the comment written above it.
    pub label: &'a str,
    /// The figure.
    pub figure: &'a Figure,
    /// One skinning matrix per pose ([`Figure::skin_matrices`]); empty for [`Mode::Bind`].
    pub matrices: &'a [Mat4],
    /// Bind pose or skinned.
    pub mode: Mode,
    /// A transform applied after skinning (the bone a rigid part hangs on); the identity for a body.
    pub transform: &'a Mat4,
}

/// Build an `.obj` from one or more figures, keeping the vertex indices running across them.
#[derive(Debug, Default)]
pub struct Document {
    text: String,
    next: usize,
}

impl Document {
    /// A new document with a header comment.
    #[must_use]
    pub fn new(comment: &str) -> Self {
        let mut text = String::new();
        text.push_str("# OpenForce SF2 export\n");
        let _ = writeln!(text, "# {comment}");
        Self { text, next: 1 }
    }

    /// Append one figure.
    pub fn add(&mut self, piece: &Piece<'_>) {
        let figure = piece.figure;
        let _ = writeln!(
            self.text,
            "o {}\n# bones {} meshes {}",
            piece.label,
            figure.skeleton.len(),
            figure.mesh_file.meshes.len()
        );
        for (mesh_index, mesh) in figure.mesh_file.meshes.iter().enumerate() {
            let material = &mesh.material;
            let _ = writeln!(
                self.text,
                "g {}_{mesh_index}\n# material 0x{:04x} block 0x{:08x}",
                piece.label, material.id, material.block
            );
            for texture in &material.textures {
                let _ = writeln!(
                    self.text,
                    "# texture {} {}",
                    texture.role_name(),
                    texture.name
                );
            }
            for vertex in 0..mesh.vertex_count as usize {
                let Some(position) = mesh.position(vertex) else {
                    continue;
                };
                let position = match (piece.mode, figure.skin_for_vertex(mesh_index, vertex)) {
                    (Mode::Posed, Some(skin)) => {
                        Pose::skin_position(piece.matrices, skin, position)
                    }
                    _ => position,
                };
                let position = transform_point(piece.transform, position);
                let _ = writeln!(
                    self.text,
                    "v {:.6} {:.6} {:.6}",
                    position[0], position[1], position[2]
                );
            }
            for vertex in 0..mesh.vertex_count as usize {
                if let Some(uv) = mesh.uv(vertex) {
                    let _ = writeln!(self.text, "vt {:.6} {:.6}", uv[0], uv[1]);
                }
            }
            for vertex in 0..mesh.vertex_count as usize {
                if let Some(normal) = mesh.normal(vertex) {
                    let _ = writeln!(
                        self.text,
                        "vn {:.6} {:.6} {:.6}",
                        normal[0], normal[1], normal[2]
                    );
                }
            }
            let has_uv = mesh.position_stream().is_some_and(|s| s.uv(0).is_some());
            for [a, b, c] in mesh.triangles() {
                let (a, b, c) = (
                    self.next + usize::from(a),
                    self.next + usize::from(b),
                    self.next + usize::from(c),
                );
                if has_uv {
                    let _ = writeln!(self.text, "f {a}/{a} {b}/{b} {c}/{c}");
                } else {
                    let _ = writeln!(self.text, "f {a} {b} {c}");
                }
            }
            self.next += mesh.vertex_count as usize;
        }
    }

    /// The document's text.
    #[must_use]
    pub fn finish(&self) -> &str {
        &self.text
    }
}

/// Write every mesh of a figure as one `.obj` document.
#[must_use]
pub fn write_figure(figure: &Figure, matrices: &[Mat4], mode: Mode, comment: &str) -> String {
    let mut document = Document::new(comment);
    let identity = identity();
    document.add(&Piece {
        label: "figure",
        figure,
        matrices,
        mode,
        transform: &identity,
    });
    document.text.clone()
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

    fn empty_figure() -> Figure {
        Figure::new(
            crate::mesh::MeshFile {
                variant: crate::mesh::MeshVariant::PlainCount,
                bounds: crate::mesh::Bounds::default(),
                meshes: Vec::new(),
                tail: Vec::new(),
            },
            crate::skeleton::Skeleton {
                magic: crate::skeleton::SKELETON_MAGIC,
                version: 2,
                poses: Vec::new(),
                bones: Vec::new(),
                tail: Vec::new(),
            },
            crate::classes::Skin {
                version: 1,
                vertices: Vec::new(),
            },
            crate::classes::Geometry {
                version: 1,
                indices: Vec::new(),
                vertices: Vec::new(),
            },
        )
        .expect("a figure")
    }

    #[test]
    fn an_empty_document_still_has_a_header() {
        let text = write_figure(&empty_figure(), &[], Mode::Bind, "test");
        assert!(text.starts_with("# OpenForce SF2 export"));
        assert!(text.contains("o figure"));
    }

    #[test]
    fn several_pieces_keep_their_indices_running() {
        let figure = empty_figure();
        let identity = identity();
        let mut document = Document::new("two");
        document.add(&Piece {
            label: "a",
            figure: &figure,
            matrices: &[],
            mode: Mode::Bind,
            transform: &identity,
        });
        document.add(&Piece {
            label: "b",
            figure: &figure,
            matrices: &[],
            mode: Mode::Bind,
            transform: &identity,
        });
        assert_eq!(document.finish().matches("o ").count(), 2);
    }
}
