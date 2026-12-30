// SPDX-License-Identifier: GPL-3.0-or-later
//! Facial animation on the GPU (ours, faceF1-r41 and face2-ingame-r55; `docs/spec/FACE-01.md`
//! FACE-01-15, `docs/spec/FACE-02.md` FACE-02-20).
//!
//! The shipped heads never move: the mouth and eyes are paint. A speaking figure gets a face in
//! two parts:
//!
//! - **The shapes** ([`FaceMorph`]): a sparse, vertex-major morph over a vertex range of the
//!   figure's mesh - per vertex the targets that move it, each with a position and a normal
//!   delta in bind space. FACE-01's procedural head has six targets (jaw, lip wide/round/close/
//!   tuck, brow); a FACE-02 head asset up to [`MAX_TARGETS`] (the ARKit shapes). The skinning
//!   compute pass ([`crate::skinning`]) adds `sum(weight * delta)` to the bind position and
//!   normal **before** the bone palette, so the face deforms with the head bone. The renderer
//!   knows nothing of `sf-face`; the app hands over plain numbers.
//! - **The overlays** ([`FaceOverlay`]): the inside of the open mouth and the eyelids, painted
//!   over the face submesh's texture in the object fragment shader ([`FACE_WGSL`], the same
//!   formulas as `sf_face::overlay`), and for a head asset the darkening of its teeth and mouth
//!   with the jaw's opening. A speaking figure takes one of [`FACE_SLOTS`] uniform slots; its
//!   instance carries the slot in `params.w` (1 = a figure, `1 + slot` = a figure with a face)
//!   and the vertices the slot paints are marked by their index ranges.
//!
//! The pose is render-only: nothing here reads or writes the simulation.

use crate::scene::Vertex;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// The shapes per FACE-01 face (`sf_face::shapes::Shape::ALL`: jaw open, lip wide, round, close,
/// tuck, brow up).
pub const FACE_SHAPES: usize = 6;
/// The most morph targets one face carries (FACE-02-20: the head asset's ARKit shapes; the
/// compute pass's job header holds this many weights).
pub const MAX_TARGETS: usize = 64;
/// The faces drawn with overlays at once (a dialog has two; a crowd of idle faces does not
/// need the overlay).
pub const FACE_SLOTS: usize = 8;

/// One entry of a sparse, vertex-major morph: target `shape` moves the vertex by `position`
/// and turns its normal by `normal` at weight 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MorphEntry {
    pub shape: u32,
    pub position: [f32; 3],
    pub normal: [f32; 3],
}

/// Where the face is painted, in the face texture's UV space (`sf_face::rig::Overlays`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FaceOverlay {
    pub mouth_centre: [f32; 2],
    pub mouth_half_width: [f32; 2],
    pub mouth_down: [f32; 2],
    /// `(u, v, radius)` of each eye.
    pub eye_left: [f32; 3],
    pub eye_right: [f32; 3],
    /// The skin colour a lid is painted with and the lip colour the mouth's inside derives from,
    /// as stored in the texture (sRGB, 0..1).
    pub lid_colour: [f32; 3],
    pub lip_colour: [f32; 3],
}

/// One head's shapes and overlay: what the renderer needs to move and paint a face.
#[derive(Debug)]
pub struct FaceMorph {
    id: u64,
    /// The first vertex of the morphed range in the figure's mesh and how many it has.
    first: u32,
    count: u32,
    /// How many targets the morph has (the weights a draw gives).
    targets: u32,
    /// Per vertex of the range: `[first entry, entry count, 0, 0]`.
    headers: Vec<[u32; 4]>,
    /// The entries, two words-of-four each: `[dx, dy, dz, shape]`, `[nx, ny, nz, 0]` (floats as
    /// bits), vertex-major.
    entries: Vec<[u32; 4]>,
    /// The vertices of the face submesh the overlay paints (`start..end` in the figure's mesh).
    face_vertices: (u32, u32),
    overlay: Option<FaceOverlay>,
    /// A head asset's teeth and mouth vertices (`start..end`), darkened as the jaw closes.
    interior: Option<(u32, u32)>,
    /// How much light they keep with the jaw shut ([`INTERIOR_SHUT`] behind closed lips, 1 where
    /// the head bares its teeth at rest).
    interior_shut: f32,
    /// A head asset's parts in the model: `(head, hidden host copies)`; the compute pass shows
    /// the first and collapses the second while this morph is set (`crate::face_head`).
    head_parts: Option<(u32, u32)>,
}

impl FaceMorph {
    fn next_id() -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    /// A FACE-01 morph from sparse targets as `sf_face::shapes::BakedShapes` holds them:
    /// `targets[shape] = (part-local vertex, delta)`. Out-of-range vertices are dropped.
    pub fn from_sparse(
        first: u32,
        count: u32,
        targets: &[Vec<(u32, [f32; 3])>],
        face_vertices: (u32, u32),
        overlay: Option<FaceOverlay>,
    ) -> FaceMorph {
        let mut per_vertex: Vec<Vec<MorphEntry>> = vec![Vec::new(); count as usize];
        for (shape, target) in targets.iter().take(FACE_SHAPES).enumerate() {
            for &(v, d) in target {
                if let Some(list) = per_vertex.get_mut(v as usize) {
                    list.push(MorphEntry {
                        shape: shape as u32,
                        position: d,
                        normal: [0.0; 3],
                    });
                }
            }
        }
        let mut m = FaceMorph::from_vertices(first, &per_vertex, FACE_SHAPES as u32);
        m.face_vertices = face_vertices;
        m.overlay = overlay;
        m
    }

    /// A morph over `per_vertex.len()` vertices from `first` on, each with its entries (targets
    /// at or past `targets`, or past [`MAX_TARGETS`], are dropped; within a vertex the entries
    /// keep their order, which is the order they are summed in).
    pub fn from_vertices(first: u32, per_vertex: &[Vec<MorphEntry>], targets: u32) -> FaceMorph {
        let targets = targets.min(MAX_TARGETS as u32);
        let mut headers = Vec::with_capacity(per_vertex.len());
        let mut entries = Vec::new();
        for list in per_vertex {
            let start = (entries.len() / 2) as u32;
            let mut n = 0u32;
            for e in list.iter().filter(|e| e.shape < targets) {
                let [x, y, z] = e.position.map(f32::to_bits);
                let [a, b, c] = e.normal.map(f32::to_bits);
                entries.push([x, y, z, e.shape]);
                entries.push([a, b, c, 0]);
                n += 1;
            }
            headers.push([start, n, 0, 0]);
        }
        FaceMorph {
            id: FaceMorph::next_id(),
            first,
            count: per_vertex.len() as u32,
            targets,
            headers,
            entries,
            face_vertices: (0, 0),
            overlay: None,
            interior: None,
            interior_shut: INTERIOR_SHUT,
            head_parts: None,
        }
    }

    /// A head asset's parts: `head` is shown and `hidden` collapsed while the morph is set.
    pub fn with_head_parts(mut self, head: u32, hidden: u32) -> FaceMorph {
        self.head_parts = Some((head, hidden));
        self
    }

    pub fn head_parts(&self) -> Option<(u32, u32)> {
        self.head_parts
    }

    /// A part's skinning mode with this morph set: a head asset's head shown, its hidden host
    /// copies collapsed (the rule the compute pass and the CPU reference both apply).
    pub fn part_mode(&self, part: u32, mode: u32) -> u32 {
        match self.head_parts {
            Some((head, _)) if part == head => mode & !crate::skinning::PART_COLLAPSED,
            Some((_, hidden)) if part == hidden => mode | crate::skinning::PART_COLLAPSED,
            _ => mode,
        }
    }

    /// The head asset's teeth and mouth vertex range (darkened by the jaw in the shader).
    pub fn with_interior(mut self, range: Option<(u32, u32)>) -> FaceMorph {
        self.interior = range.filter(|(a, b)| b > a);
        self
    }

    /// The light the teeth and mouth keep with the jaw shut, for a head whose teeth show that
    /// much at rest (`0..1`, lane face166): an orc's painted snarl is bright, teeth behind closed
    /// lips lie in shadow.
    pub fn with_bared_teeth(mut self, bared: f32) -> FaceMorph {
        self.interior_shut = INTERIOR_SHUT + (1.0 - INTERIOR_SHUT) * bared.clamp(0.0, 1.0);
        self
    }

    /// The light of the head asset's teeth and mouth at a jaw opening (the shader's rule).
    pub fn interior_light(&self, mouth_open: f32) -> f32 {
        let t = (mouth_open / INTERIOR_OPEN).clamp(0.0, 1.0);
        self.interior_shut + (1.0 - self.interior_shut) * t * t * (3.0 - 2.0 * t)
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn first_vertex(&self) -> u32 {
        self.first
    }

    pub fn vertex_count(&self) -> u32 {
        self.count
    }

    pub fn target_count(&self) -> u32 {
        self.targets
    }

    /// How many (vertex, target) entries the morph holds.
    pub fn entry_count(&self) -> usize {
        self.entries.len() / 2
    }

    pub fn overlay(&self) -> Option<&FaceOverlay> {
        self.overlay.as_ref()
    }

    pub fn face_vertices(&self) -> (u32, u32) {
        self.face_vertices
    }

    pub fn interior(&self) -> Option<(u32, u32)> {
        self.interior
    }

    /// The words the compute pass reads after the vertices: the headers, then the entries.
    pub(crate) fn gpu_words(&self) -> (&[[u32; 4]], &[[u32; 4]]) {
        (&self.headers, &self.entries)
    }

    /// The bind position and normal of mesh vertex `i` with the shapes applied at `weights`
    /// (the rule the compute shader runs, summed in the same order; the reference the tests
    /// compare it with). The normal is not renormalised here: the palette's blend does it.
    pub fn morphed_vertex(
        &self,
        i: u32,
        position: [f32; 3],
        normal: [f32; 3],
        weights: &[f32],
    ) -> ([f32; 3], [f32; 3]) {
        let Some(local) = i.checked_sub(self.first).filter(|l| *l < self.count) else {
            return (position, normal);
        };
        let Some([start, n, _, _]) = self.headers.get(local as usize).copied() else {
            return (position, normal);
        };
        let mut p = position;
        let mut q = normal;
        for e in start..start + n {
            let (Some(a), Some(b)) = (
                self.entries.get(e as usize * 2),
                self.entries.get(e as usize * 2 + 1),
            ) else {
                continue;
            };
            let w = weights.get(a[3] as usize).copied().unwrap_or(0.0);
            for k in 0..3 {
                if let (Some(pk), Some(dk), Some(qk), Some(nk)) =
                    (p.get_mut(k), a.get(k), q.get_mut(k), b.get(k))
                {
                    *pk += f32::from_bits(*dk) * w;
                    *qk += f32::from_bits(*nk) * w;
                }
            }
        }
        (p, q)
    }

    /// [`FaceMorph::morphed_vertex`]'s position.
    pub fn morphed(&self, i: u32, position: [f32; 3], weights: &[f32]) -> [f32; 3] {
        self.morphed_vertex(i, position, [0.0; 3], weights).0
    }
}

/// A figure's face for this frame: its morph and the pose's numbers.
#[derive(Clone, Debug)]
pub struct FaceDraw {
    pub morph: Arc<FaceMorph>,
    /// Target weights (FACE-01: indexed as `sf_face::shapes::Shape`; a head asset: as its
    /// morph's targets). Missing entries are 0.
    pub weights: Vec<f32>,
    /// The mouth's opening, 0..1 (FACE-01's overlay; a head asset's interior light).
    pub mouth_open: f32,
    /// The lids' closure, left and right eye, 0 open .. 1 shut.
    pub blink: [f32; 2],
}

impl FaceDraw {
    /// Whether the face differs from the shipped one at all.
    pub fn is_active(&self) -> bool {
        self.morph.interior.is_some()
            || self.weights.iter().any(|w| w.abs() > 1e-4)
            || self.mouth_open > 0.01
            || self.blink.iter().any(|b| *b > 0.01)
    }

    fn paints(&self) -> bool {
        self.morph.interior.is_some()
            || (self.morph.overlay.is_some()
                && (self.mouth_open > 0.01 || self.blink.iter().any(|b| *b > 0.01)))
    }
}

/// A live view's face command for one figure mesh: set it, or put the shipped face back.
#[derive(Clone, Debug)]
pub enum FaceUpdate {
    Set(FaceDraw),
    Clear,
}

/// The vertex range of the face submesh: the vertices the part's `face_submesh`-th submesh's
/// indices reach (the submeshes of a part are contiguous in the mesh, in file order).
pub fn face_submesh_vertices(
    indices: &[u32],
    submeshes: &[crate::scene::SubMeshRange],
    part: std::ops::Range<usize>,
    face_submesh: usize,
) -> Option<(u32, u32)> {
    let in_part = submeshes.iter().filter(|s| {
        indices
            .get(s.first_index)
            .is_some_and(|i| part.contains(&(*i as usize)))
    });
    let sm = in_part.clone().nth(face_submesh)?;
    let slice = indices.get(sm.first_index..sm.first_index + sm.index_count)?;
    let lo = slice.iter().copied().min()?;
    let hi = slice.iter().copied().max()?;
    Some((lo, hi + 1))
}

/// Move `vertices` (a part of a figure's mesh) by a face; the CPU reference of the compute
/// pass, for the tests and for a CPU-skinned figure.
pub fn apply_morph(vertices: &mut [Vertex], bind: &[Vertex], face: &FaceDraw) {
    for (i, (out, b)) in vertices.iter_mut().zip(bind).enumerate() {
        let (p, n) = face
            .morph
            .morphed_vertex(i as u32, b.position, b.normal, &face.weights);
        out.position = p;
        if n != b.normal {
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if len > 1e-12 {
                out.normal = n.map(|c| c / len);
            }
        }
    }
}

/// One slot of the fragment shader's uniform (128 bytes, as `FaceSlot` in [`FACE_WGSL`]).
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct SlotUniform {
    range: [u32; 4],
    mouth: [f32; 4],
    down: [f32; 4],
    eye_left: [f32; 4],
    eye_right: [f32; 4],
    lid: [f32; 4],
    lip: [f32; 4],
    /// A head asset's interior vertices `[start, end)`, the jaw's opening, the light with the jaw shut.
    head: [f32; 4],
}

/// Bytes of the uniform buffer all slots live in.
pub const FACE_UNIFORM_BYTES: u64 = (FACE_SLOTS * std::mem::size_of::<SlotUniform>()) as u64;

/// The figures that paint a face this frame and the slot each took.
#[derive(Default)]
pub struct FaceSlots {
    slots: [Option<usize>; FACE_SLOTS],
    uniforms: [SlotUniform; FACE_SLOTS],
    dirty: bool,
}

impl FaceSlots {
    /// The shader slot of `mesh` (1-based, 0 = none), as the instance carries it.
    pub fn slot_of(&self, mesh: usize) -> u32 {
        self.slots
            .iter()
            .position(|s| *s == Some(mesh))
            .map_or(0, |i| i as u32 + 1)
    }

    /// Take or refresh a slot for `mesh` (a face that paints nothing frees it).
    pub fn set(&mut self, mesh: usize, face: &FaceDraw) {
        if !face.paints() {
            self.clear(mesh);
            return;
        }
        let overlay = face.morph.overlay.unwrap_or_default();
        // A head asset paints no overlay: its own geometry opens and closes.
        let (open, blink) = if face.morph.overlay.is_some() {
            (
                face.mouth_open.clamp(0.0, 1.0),
                face.blink.map(|b| b.clamp(0.0, 1.0)),
            )
        } else {
            (0.0, [0.0; 2])
        };
        let index = match self.slots.iter().position(|s| *s == Some(mesh)) {
            Some(i) => i,
            None => match self.slots.iter().position(Option::is_none) {
                Some(i) => i,
                None => return,
            },
        };
        if let Some(slot) = self.slots.get_mut(index) {
            *slot = Some(mesh);
        }
        let (first, end) = if face.morph.overlay.is_some() {
            face.morph.face_vertices
        } else {
            (0, 0)
        };
        let (inner_first, inner_end) = face.morph.interior.unwrap_or((0, 0));
        let uniform = SlotUniform {
            range: [first, end, inner_first, inner_end],
            mouth: [
                overlay.mouth_centre[0],
                overlay.mouth_centre[1],
                overlay.mouth_half_width[0],
                overlay.mouth_half_width[1],
            ],
            down: [overlay.mouth_down[0], overlay.mouth_down[1], open, blink[0]],
            eye_left: [
                overlay.eye_left[0],
                overlay.eye_left[1],
                overlay.eye_left[2],
                blink[1],
            ],
            eye_right: [
                overlay.eye_right[0],
                overlay.eye_right[1],
                overlay.eye_right[2],
                0.0,
            ],
            lid: [
                overlay.lid_colour[0],
                overlay.lid_colour[1],
                overlay.lid_colour[2],
                0.0,
            ],
            lip: [
                overlay.lip_colour[0],
                overlay.lip_colour[1],
                overlay.lip_colour[2],
                0.0,
            ],
            head: [
                0.0,
                0.0,
                face.mouth_open.clamp(0.0, 1.0),
                face.morph.interior_shut,
            ],
        };
        if let Some(u) = self.uniforms.get_mut(index) {
            *u = uniform;
        }
        self.dirty = true;
    }

    pub fn clear(&mut self, mesh: usize) {
        for (i, s) in self.slots.iter_mut().enumerate() {
            if *s == Some(mesh) {
                *s = None;
                if let Some(u) = self.uniforms.get_mut(i) {
                    *u = SlotUniform::default();
                }
                self.dirty = true;
            }
        }
    }

    /// The uniform bytes when they changed since the last call.
    pub fn take_dirty(&mut self) -> Option<Vec<u8>> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        Some(bytemuck::cast_slice(&self.uniforms).to_vec())
    }

    /// Meshes that hold a slot.
    pub fn meshes(&self) -> BTreeMap<usize, u32> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.map(|m| (m, i as u32 + 1)))
            .collect()
    }
}

/// The darkest a head asset's teeth and mouth get with the jaw shut, and the opening at which
/// they are fully lit (ours, FACE-02-20: the cavity is in shadow until the lips part).
pub const INTERIOR_SHUT: f32 = 0.30;
pub const INTERIOR_OPEN: f32 = 0.6;

/// The overlay code of the object shader: the uniform of the slots, the vertex flag and the
/// paint (`sf_face::overlay::{mouth, eyelid}` in WGSL). Colours in the uniform are sRGB as stored
/// in the texture; the shader works in linear. A vertex's flag is its slot (1..8) on a FACE-01
/// face submesh and `16 + slot` on a head asset's teeth and mouth.
pub const FACE_WGSL: &str = r#"
struct FaceSlot {
    // x, y: the face submesh's vertices [first, end) in the figure's mesh; z, w: a head asset's
    // teeth and mouth vertices.
    range: vec4<u32>,
    // mouth centre uv, half width uv.
    mouth: vec4<f32>,
    // down uv, the mouth's opening, the left lid's closure.
    down: vec4<f32>,
    // left eye (u, v, radius), the right lid's closure.
    eye_left: vec4<f32>,
    eye_right: vec4<f32>,
    lid: vec4<f32>,
    lip: vec4<f32>,
    // z: the jaw's opening, w: the light with the jaw shut (a head asset's interior).
    head: vec4<f32>,
};
@group(2) @binding(6) var<uniform> faces: array<FaceSlot, 8>;

// The paint code of a vertex: its slot (1-based) on the face submesh, 16 + slot on a head
// asset's interior, else 0. `figure` is the instance's params.w: 1 for a figure, 1 + slot for a
// figure with a face.
fn face_flag(figure: f32, vertex: u32) -> f32 {
    let slot = u32(max(figure - 1.0, 0.0) + 0.5);
    if (slot == 0u || slot > 8u) {
        return 0.0;
    }
    let f = faces[slot - 1u];
    if (vertex >= f.range.x && vertex < f.range.y) {
        return f32(slot);
    }
    if (vertex >= f.range.z && vertex < f.range.w) {
        return f32(16u + slot);
    }
    return 0.0;
}

fn face_lid(f: FaceSlot, eye: vec4<f32>, blink: f32, uv: vec2<f32>, rgb: vec3<f32>) -> vec3<f32> {
    if (blink <= 0.01 || eye.z <= 0.0) {
        return rgb;
    }
    let down = f.down.xy;
    let dl = length(down);
    if (dl < 1e-8) {
        return rgb;
    }
    let up = -down / dl;
    let side = vec2<f32>(up.y, -up.x);
    let r = eye.z * 1.15;
    let d = uv - eye.xy;
    let hx = dot(d, side) / r;
    let hy = dot(d, up) / (0.6 * r);
    let rr = sqrt(hx * hx + hy * hy);
    let edge = 1.0 - 2.0 * blink;
    if (rr > 1.0 || hy < edge) {
        return rgb;
    }
    let lash = clamp((hy - edge) / 0.25, 0.0, 1.0);
    let lid = pow(f.lid.rgb * (0.45 + 0.55 * lash), vec3<f32>(2.2));
    return mix(rgb, lid, clamp((1.0 - rr) / 0.2, 0.0, 1.0));
}

// The face's texel with the open mouth and the lids painted on it, or a head asset's interior
// darkened as the jaw closes.
fn face_paint(code: u32, uv: vec2<f32>, tex: vec4<f32>) -> vec4<f32> {
    if (code > 16u) {
        let h = faces[(code - 17u) & 7u].head;
        // INTERIOR_OPEN (the test pins it to the Rust constant).
        let k = mix(h.w, 1.0, smoothstep(0.0, 0.6, h.z));
        return vec4<f32>(tex.rgb * k, tex.a);
    }
    let f = faces[code - 1u];
    var rgb = tex.rgb;
    let open = f.down.z;
    if (open > 0.01) {
        let h = f.mouth.zw;
        let d = f.down.xy;
        let det = h.x * d.y - h.y * d.x;
        if (abs(det) > 1e-10) {
            let r = uv - f.mouth.xy;
            let a = (r.x * d.y - r.y * d.x) / det;
            let b = (h.x * r.y - h.y * r.x) / det;
            if (abs(a) < 1.0) {
                let shape = 1.0 - a * a;
                let lower = 1.5 * open * shape;
                let upper = 0.45 * open * shape;
                if (b <= lower && b >= -upper) {
                    let edge = min(lower - b, b + upper) / max(0.25 * (lower + upper), 1e-4);
                    let corner = 1.0 - smoothstep(0.7, 0.95, abs(a));
                    let alpha = clamp(edge, 0.0, 1.0) * clamp(open * 4.0, 0.0, 1.0) * corner;
                    let dark = f.lip.rgb * vec3<f32>(0.22, 0.12, 0.12);
                    let teeth = 0.55 * smoothstep(0.35, 0.6, open)
                        * (1.0 - smoothstep(0.25, 0.5, abs(a)))
                        * (1.0 - smoothstep(-0.6 * upper, -0.1 * upper, b));
                    let inside = mix(dark, vec3<f32>(0.80, 0.76, 0.68), teeth);
                    rgb = mix(rgb, pow(inside, vec3<f32>(2.2)), alpha);
                }
            }
        }
    }
    rgb = face_lid(f, f.eye_left, f.down.w, uv, rgb);
    rgb = face_lid(f, f.eye_right, f.eye_left.w, uv, rgb);
    return vec4<f32>(rgb, tex.a);
}
"#;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn morph() -> FaceMorph {
        let jaw = vec![(1u32, [0.0, 0.0, -0.1])];
        let wide = vec![(2u32, [0.05, 0.0, 0.0])];
        FaceMorph::from_sparse(
            10,
            4,
            &[jaw, wide, vec![], vec![], vec![], vec![]],
            (10, 14),
            Some(FaceOverlay::default()),
        )
    }

    #[test]
    fn morph_moves_only_head_vertices_linearly() {
        let m = morph();
        let w = [0.5, 1.0, 0.0, 0.0, 0.0, 0.0];
        assert_eq!(m.morphed(9, [1.0, 2.0, 3.0], &w), [1.0, 2.0, 3.0]);
        assert_eq!(m.morphed(14, [1.0, 2.0, 3.0], &w), [1.0, 2.0, 3.0]);
        let p = m.morphed(11, [0.0, 0.0, 1.0], &w);
        assert!((p[2] - 0.95).abs() < 1e-6);
        let q = m.morphed(12, [0.0; 3], &w);
        assert!((q[0] - 0.05).abs() < 1e-6);
        assert_eq!(m.entry_count(), 2);
    }

    #[test]
    fn many_targets_sum_in_order_and_move_normals() {
        let e = |shape: u32, d: f32| MorphEntry {
            shape,
            position: [d, 0.0, 0.0],
            normal: [0.0, d, 0.0],
        };
        let m = FaceMorph::from_vertices(0, &[vec![e(3, 1.0), e(63, 2.0), e(64, 9.0)]], 64);
        let mut w = vec![0.0; 64];
        w[3] = 0.5;
        w[63] = 0.25;
        let (p, n) = m.morphed_vertex(0, [0.0; 3], [0.0, 1.0, 0.0], &w);
        assert!((p[0] - 1.0).abs() < 1e-6);
        assert!((n[1] - 2.0).abs() < 1e-6);
        assert_eq!(m.entry_count(), 2, "target 64 is past the limit");
    }

    #[test]
    fn slots_are_taken_and_freed() {
        let m = Arc::new(morph());
        let mut slots = FaceSlots::default();
        let mut face = FaceDraw {
            morph: m,
            weights: vec![0.0; 6],
            mouth_open: 0.0,
            blink: [0.0; 2],
        };
        slots.set(7, &face);
        assert_eq!(slots.slot_of(7), 0, "a closed face paints nothing");
        face.mouth_open = 0.6;
        slots.set(7, &face);
        assert_eq!(slots.slot_of(7), 1);
        slots.set(9, &face);
        assert_eq!(slots.slot_of(9), 2);
        assert!(slots.take_dirty().is_some());
        assert!(slots.take_dirty().is_none());
        slots.clear(7);
        assert_eq!(slots.slot_of(7), 0);
        assert_eq!(slots.slot_of(9), 2);
    }

    #[test]
    fn a_head_asset_always_holds_a_slot() {
        let m =
            Arc::new(FaceMorph::from_vertices(0, &[Vec::new()], 59).with_interior(Some((4, 9))));
        let mut slots = FaceSlots::default();
        let face = FaceDraw {
            morph: m,
            weights: vec![0.0; 59],
            mouth_open: 0.0,
            blink: [0.0; 2],
        };
        assert!(face.is_active());
        slots.set(3, &face);
        assert_eq!(slots.slot_of(3), 1);
    }

    /// Lane face166: bared teeth stay lit with the jaw shut, teeth behind closed lips do not.
    #[test]
    fn bared_teeth_keep_their_light() {
        let m = || FaceMorph::from_vertices(0, &[Vec::new()], 59).with_interior(Some((4, 9)));
        let shut = m();
        assert!((shut.interior_light(0.0) - INTERIOR_SHUT).abs() < 1e-6);
        assert!((shut.interior_light(1.0) - 1.0).abs() < 1e-6);
        let bared = m().with_bared_teeth(1.0);
        assert!((bared.interior_light(0.0) - 1.0).abs() < 1e-6);
        let half = m().with_bared_teeth(0.5);
        assert!((half.interior_light(0.0) - 0.65).abs() < 1e-6);
    }

    #[test]
    fn face_wgsl_parses() {
        let source = FACE_WGSL;
        assert!(source.contains("fn face_paint"));
        assert!(source.contains(&format!(
            "mix(h.w, 1.0, smoothstep(0.0, {INTERIOR_OPEN:.1}, h.z))"
        )));
        assert_eq!(
            std::mem::size_of::<SlotUniform>(),
            128,
            "the WGSL FaceSlot is eight vec4s"
        );
    }
}
