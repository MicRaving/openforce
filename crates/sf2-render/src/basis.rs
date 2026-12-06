// SPDX-License-Identifier: GPL-3.0-or-later
//! The one SpellForce 2 -> OpenForce axis and handedness conversion (`SF2-RENDER-BASIS`).
//!
//! Terrain, objects and figures all go through [`Sf2Basis`]; nothing else in the SF2 renderer may
//! flip, swap or scale an axis of its own.
//!
//! **World space.** An SF2 position `[x, y, z]` has `y` up and `x`/`z` on the ground, one grid cell
//! spanning [`CELL_SIZE`] world units, one height unit one world unit (`SF2-MAP-TERRAIN`,
//! `src: 0x005195F0 [decomp]`). The OpenForce renderer is the same frame (left-handed, `y` up), so
//! [`Sf2Basis::world`] is the identity: a map object stands on the drawn ground exactly where the
//! map says (`tests/corpus.rs`), and a mirrored or swapped frame does not.
//!
//! **Skinning space.** `sf-render`'s skinner takes mesh space with `z` up and writes
//! `(x cos - y sin, z, x sin + y cos)`: at a zero turn it swaps `y` and `z`. SF2 meshes are `y`
//! up, so vertices and palette matrices are pre-swapped with the same reflection `B`
//! ([`Sf2Basis::skin_input`], [`Sf2Basis::skin_matrix`]). `B` is its own inverse and the shader's
//! swap undoes it: the net mesh -> world map is the identity.
//!
//! **Handedness and winding** (figure facts measured in `SF2-ASSETS-WINDING`): figures face `-z`
//! with the right hand at `-x`, which is a left-handed space like the renderer's, so nothing is
//! mirrored. The stored normals lie along `(b - a) x (c - a)`, which in renderer space is the side
//! the culling pipeline keeps as front, so index order is kept too.

use sf_render::{Mat4, Vec3};

/// World units per terrain cell (`SF2-MAP-TERRAIN`: the extent is 1.4 times the sample count).
pub const CELL_SIZE: f32 = sf2_map::terrain::CELL_SIZE;

/// The SF2 -> OpenForce conversion. A namespace for the functions; it holds no state.
#[derive(Debug, Clone, Copy)]
pub struct Sf2Basis;

impl Sf2Basis {
    /// The way a figure faces in the world before it is turned (`SF2-ASSETS-WINDING`).
    pub const FIGURE_FORWARD: [f32; 3] = [0.0, 0.0, -1.0];

    /// Where a figure's right hand is before it is turned (`SF2-ASSETS-WINDING`).
    pub const FIGURE_RIGHT: [f32; 3] = [-1.0, 0.0, 0.0];

    /// The skinner's `(sin, cos)` turn that makes a figure face the ground direction
    /// `(x, z)`; a zero direction leaves it unturned.
    #[must_use]
    pub fn turn_for_heading(x: f32, z: f32) -> (f32, f32) {
        let length = x.hypot(z);
        if length > 0.0 && length.is_finite() {
            // At turn `t` the skinner carries `FIGURE_FORWARD` to `(sin t, 0, -cos t)`.
            (x / length, -z / length)
        } else {
            (0.0, 1.0)
        }
    }

    /// An SF2 world position (or direction) in renderer world space: unchanged.
    #[must_use]
    pub const fn world(p: [f32; 3]) -> [f32; 3] {
        p
    }

    /// [`Sf2Basis::world`] as the renderer's vector type.
    #[must_use]
    pub fn world_vec(p: [f32; 3]) -> Vec3 {
        Vec3::from_array(Self::world(p))
    }

    /// Where the height sample `(x, y)` of the terrain grid stands: grid `x` is world `x`, grid
    /// `y` is world `z`, the height is world `y`.
    #[must_use]
    pub fn sample(x: u32, y: u32, height: f32) -> [f32; 3] {
        Self::world([x as f32 * CELL_SIZE, height, y as f32 * CELL_SIZE])
    }

    /// An SF2 mesh-space point (`y` up) as the skinner's input (`z` up): the reflection `B`.
    #[must_use]
    pub const fn skin_input(p: [f32; 3]) -> [f32; 3] {
        [p[0], p[2], p[1]]
    }

    /// A bone or part matrix `M` in SF2 mesh space as the skinner's palette entry `B M B^-1`
    /// (`B^-1 = B`): rows 1 and 2 and columns 1 and 2 swapped.
    #[must_use]
    pub fn skin_matrix(m: Mat4) -> Mat4 {
        let columns = m.to_arrays();
        let [c0, c1, c2, c3] = columns.map(|[x, y, z, w]| [x, z, y, w]);
        Mat4([c0, c2, c1, c3])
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
    use sf_render::skinning::{SkinPose, SkinSource};
    use sf_render::{Camera, Quat, Vertex};

    const PROBES: [[f32; 3]; 4] = [
        [1.0, 2.0, 3.0],
        [-0.5, 1.75, 0.25],
        [0.0, 0.0, 1.0],
        [4.0, -2.0, -7.0],
    ];

    fn close(a: [f32; 3], b: [f32; 3]) {
        for (x, y) in a.into_iter().zip(b) {
            assert!((x - y).abs() < 1e-4, "{a:?} vs {b:?}");
        }
    }

    /// The skinner's own CPU rule, fed pre-swapped vertices at a zero turn, gives the SF2 point
    /// back: mesh space -> world is the identity.
    #[test]
    fn the_skinners_output_of_a_swapped_vertex_is_the_sf2_point() {
        let vertices: Vec<Vertex> = PROBES
            .iter()
            .map(|p| Vertex {
                position: Sf2Basis::skin_input(*p),
                normal: Sf2Basis::skin_input([0.0, 1.0, 0.0]),
                uv: [0.0; 2],
            })
            .collect();
        let source = SkinSource::new(&vertices, |_| (0, None), &[0]);
        let pose = SkinPose {
            source: source.into(),
            palette: Vec::new(),
            parts: Vec::new(),
            turn: (0.0, 1.0),
            scale: 1.0,
            cloth: None,
        };
        for (got, want) in pose.cpu_vertices().iter().zip(PROBES) {
            close(got.position, Sf2Basis::world(want));
            close(got.normal, [0.0, 1.0, 0.0]);
        }
    }

    /// `skin_matrix(M)` acting on swapped points is the swap of `M` acting on SF2 points.
    #[test]
    fn a_palette_matrix_commutes_with_the_swap() {
        let rotation = Quat::new(0.8, 0.2, -0.4, 0.4).normalize_or_identity();
        let m = Mat4::from_translation_rotation(Vec3::new(3.0, -1.0, 2.5), rotation);
        for p in PROBES {
            let direct = m.transform_point(Vec3::from_array(p)).to_array();
            let swapped = Sf2Basis::skin_matrix(m)
                .transform_point(Vec3::from_array(Sf2Basis::skin_input(p)))
                .to_array();
            close(swapped, Sf2Basis::skin_input(direct));
        }
    }

    fn skinned(p: [f32; 3], turn: (f32, f32)) -> [f32; 3] {
        let vertex = Vertex {
            position: Sf2Basis::skin_input(p),
            normal: [0.0, 0.0, 1.0],
            uv: [0.0; 2],
        };
        let pose = SkinPose {
            source: SkinSource::new(&[vertex], |_| (0, None), &[0]).into(),
            palette: Vec::new(),
            parts: Vec::new(),
            turn,
            scale: 1.0,
            cloth: None,
        };
        pose.cpu_vertices()[0].position
    }

    #[test]
    fn a_turned_figure_faces_its_heading_and_keeps_its_right_hand_on_the_right() {
        for (x, z) in [(1.0f32, 0.0f32), (0.0, 1.0), (0.0, -1.0), (-3.0, 4.0)] {
            let turn = Sf2Basis::turn_for_heading(x, z);
            let forward = skinned(Sf2Basis::FIGURE_FORWARD, turn);
            let length = x.hypot(z);
            close(forward, [x / length, 0.0, z / length]);
            // Left-handed: right = up x forward.
            let right = Vec3::Y.cross(Vec3::from_array(forward)).to_array();
            close(skinned(Sf2Basis::FIGURE_RIGHT, turn), right);
        }
        assert_eq!(Sf2Basis::turn_for_heading(0.0, 0.0), (0.0, 1.0));
    }

    /// No mirroring: seen from behind by the renderer's own camera, the figure's right hand is on
    /// the right of the screen.
    #[test]
    fn the_renderers_camera_shows_the_right_hand_on_the_right() {
        let forward = Sf2Basis::world_vec(Sf2Basis::FIGURE_FORWARD);
        let camera = Camera::look_at(forward.scale(-8.0), Vec3::ZERO, Vec3::Y);
        let hand = Sf2Basis::world_vec(Sf2Basis::FIGURE_RIGHT);
        let [x, _, _, w] = camera.view_projection(1.0).transform_point4(hand);
        assert!(x / w > 0.05, "{}", x / w);
    }

    /// No index flip: a triangle whose stored normal lies along `(b - a) x (c - a)` and faces the
    /// eye is clockwise on screen, the front face of the renderer's culling pipeline, through the
    /// world and through the skinner alike. The ground's triangles are wound the same way.
    #[test]
    fn the_stored_winding_is_the_renderers_front_face() {
        let tri = [[0.0f32, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]];
        let up = (Vec3::from_array(tri[1]) - Vec3::from_array(tri[0]))
            .cross(Vec3::from_array(tri[2]) - Vec3::from_array(tri[0]));
        assert!(up.y > 0.0);
        let camera = Camera::look_at(Vec3::new(0.3, 5.0, -2.0), Vec3::ZERO, Vec3::Y);
        for world in [
            tri.map(Sf2Basis::world),
            tri.map(|p| skinned(p, (0.0, 1.0))),
        ] {
            let ndc = world.map(|p| {
                let [x, y, _, w] = camera
                    .view_projection(1.0)
                    .transform_point4(Vec3::from_array(p));
                [x / w, y / w]
            });
            let area = (ndc[1][0] - ndc[0][0]) * (ndc[2][1] - ndc[0][1])
                - (ndc[1][1] - ndc[0][1]) * (ndc[2][0] - ndc[0][0]);
            assert!(area < 0.0, "clockwise on screen: {area}");
        }
        // The ground mesh: both parities of the diagonal.
        let ground = sf_render::terrain::grid_quad_indices(3, 3, |_, _| true);
        for t in ground.chunks(3) {
            let p: Vec<Vec3> = t
                .iter()
                .map(|i| Sf2Basis::world_vec(Sf2Basis::sample(i % 3, i / 3, 0.0)))
                .collect();
            assert!((p[1] - p[0]).cross(p[2] - p[0]).y > 0.0);
        }
    }

    #[test]
    fn a_terrain_sample_stands_on_its_cell_corner_with_y_up() {
        assert_eq!(Sf2Basis::sample(0, 0, 5.0), [0.0, 5.0, 0.0]);
        close(Sf2Basis::sample(10, 3, -2.0), [14.0, -2.0, 4.2]);
    }
}
