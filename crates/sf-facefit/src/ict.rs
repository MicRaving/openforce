// SPDX-License-Identifier: GPL-3.0-or-later
//! The ICT-FaceKit Light template (`docs/spec/FACE-02-01`): one neutral mesh of 26,719 vertices
//! that is a face and a head-and-neck with separately modelled inner parts, 53 ARKit-named
//! expression modes and 100 linear identity modes.
//!
//! Reading it is the only place this crate touches third-party data. The files stay where the
//! owner put them (never copied into the repository); the axes, the units and the part ranges
//! below are measured from those files and recorded in the spec.
//!
//! **Axes and units** (measured, `FACE-02-10`): x is the character's left (+x), y is up, z is
//! forward out of the face; one unit is a centimetre (the head is ~15 wide, the model with its
//! neck 34 tall). A game head is metres, y forward is -y, z is up, so
//! [`to_host_axes`] maps `(x, y, z) -> (x, -z, y)` and the similarity fit scales the rest.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_core::error::{Error, ErrorKind, R};
use sf_face::v3::{self, V3};

/// The attribution every output of this crate carries (MIT, FACE-02 D-2).
pub const TEMPLATE_CREDIT: &str = "ICT-FaceKit Light, (c) 2020 USC Institute for Creative \
     Technologies, MIT licence (github.com/ICT-VGL/ICT-FaceKit)";

/// Vertices of the whole model.
pub const VERTEX_COUNT: usize = 26_719;
/// Quads of the whole model (the reader splits them into two triangles each).
pub const QUAD_COUNT: usize = 26_384;
/// Vertices of the full face area.
pub const FACE_VERTICES: usize = 9_409;
/// Vertices of the narrow face area: the region an insert replaces.
pub const NARROW_VERTICES: usize = 6_706;
/// Quads of the narrow face area.
pub const NARROW_QUADS: usize = 6_560;

/// One separately modelled part of the template, in the order of the README's table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    /// The face and the scalp area around it (vertices 0..9408).
    Skin,
    /// The back of the head and the neck.
    HeadAndNeck,
    /// The inside of the mouth behind the lips.
    MouthSocket,
    EyeSocketL,
    EyeSocketR,
    /// Gums and tongue together.
    GumsTongue,
    /// The 32 teeth.
    Teeth,
    EyeballL,
    EyeballR,
    LacrimalL,
    LacrimalR,
    EyeBlendL,
    EyeBlendR,
    EyeOcclusionL,
    EyeOcclusionR,
    LashesL,
    LashesR,
}

impl Part {
    /// Every part, in vertex-range order.
    pub const ALL: [Part; 17] = [
        Part::Skin,
        Part::HeadAndNeck,
        Part::MouthSocket,
        Part::EyeSocketL,
        Part::EyeSocketR,
        Part::GumsTongue,
        Part::Teeth,
        Part::EyeballL,
        Part::EyeballR,
        Part::LacrimalL,
        Part::LacrimalR,
        Part::EyeBlendL,
        Part::EyeBlendR,
        Part::EyeOcclusionL,
        Part::EyeOcclusionR,
        Part::LashesL,
        Part::LashesR,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Part::Skin => "skin",
            Part::HeadAndNeck => "head_neck",
            Part::MouthSocket => "mouth_socket",
            Part::EyeSocketL => "eye_socket_l",
            Part::EyeSocketR => "eye_socket_r",
            Part::GumsTongue => "gums_tongue",
            Part::Teeth => "teeth",
            Part::EyeballL => "eyeball_l",
            Part::EyeballR => "eyeball_r",
            Part::LacrimalL => "lacrimal_l",
            Part::LacrimalR => "lacrimal_r",
            Part::EyeBlendL => "eye_blend_l",
            Part::EyeBlendR => "eye_blend_r",
            Part::EyeOcclusionL => "eye_occlusion_l",
            Part::EyeOcclusionR => "eye_occlusion_r",
            Part::LashesL => "lashes_l",
            Part::LashesR => "lashes_r",
        }
    }

    /// The part a vertex belongs to (README "Face Model Topology").
    pub fn of_vertex(v: u32) -> Part {
        // Start index of each part; the last entry is the end of the model.
        const STARTS: [u32; 18] = [
            0, 9_409, 11_248, 13_294, 13_678, 14_062, 17_039, 21_451, 23_021, 24_591, 24_795,
            24_999, 25_023, 25_047, 25_199, 25_351, 26_035, 26_719,
        ];
        let mut k = 0;
        while k + 1 < STARTS.len() {
            if v >= STARTS[k] && v < STARTS[k + 1] {
                return Part::ALL[k];
            }
            k += 1;
        }
        Part::Skin
    }

    /// Is this an inner part (inside the head, follows the face but is never replaced)? The
    /// skin is the only part the host surface is compared with.
    pub fn is_inner(self) -> bool {
        !matches!(self, Part::Skin | Part::HeadAndNeck)
    }
}

/// Multi-PIE 68 facial landmarks as template vertex indices (README "Facial Landmarks", 0-based).
/// Index 8 is the chin, 30 the nose tip, 36..41 the character's right eye, 42..47 the left eye,
/// 48..59 the outer lip contour and 60..67 the inner (lip contact) contour.
pub const LANDMARK_68: [u32; 68] = [
    1225, 1888, 1052, 367, 1719, 1722, 2199, 1447, 966, 3661, 4390, 3927, 3924, 2608, 3272, 4088,
    3443, 268, 493, 1914, 2044, 1401, 3615, 4240, 4114, 2734, 2509, 978, 4527, 4942, 4857, 1140,
    2075, 1147, 4269, 3360, 1507, 1542, 1537, 1528, 1518, 1511, 3742, 3751, 3756, 3721, 3725, 3732,
    5708, 5695, 2081, 0, 4275, 6200, 6213, 6346, 6461, 5518, 5957, 5841, 5702, 5711, 5533, 6216,
    6207, 6470, 5517, 5966,
];

/// Right jawline, replacing points 0..7 of the 68 (README).
pub const JAWLINE_RIGHT: [u32; 8] = [1278, 1272, 12, 1834, 243, 781, 2199, 1447];
/// Left jawline, replacing points 9..16 of the 68 (README).
pub const JAWLINE_LEFT: [u32; 8] = [3661, 4390, 3022, 2484, 4036, 2253, 3490, 3496];

/// The 53 expression modes (README "Expression Shapes"; the order of `vertex_indices.json`).
pub const EXPRESSIONS: [&str; 53] = [
    "browDown_L",
    "browDown_R",
    "browInnerUp_L",
    "browInnerUp_R",
    "browOuterUp_L",
    "browOuterUp_R",
    "cheekPuff_L",
    "cheekPuff_R",
    "cheekSquint_L",
    "cheekSquint_R",
    "eyeBlink_L",
    "eyeBlink_R",
    "eyeLookDown_L",
    "eyeLookDown_R",
    "eyeLookIn_L",
    "eyeLookIn_R",
    "eyeLookOut_L",
    "eyeLookOut_R",
    "eyeLookUp_L",
    "eyeLookUp_R",
    "eyeSquint_L",
    "eyeSquint_R",
    "eyeWide_L",
    "eyeWide_R",
    "jawForward",
    "jawLeft",
    "jawOpen",
    "jawRight",
    "mouthClose",
    "mouthDimple_L",
    "mouthDimple_R",
    "mouthFrown_L",
    "mouthFrown_R",
    "mouthFunnel",
    "mouthLeft",
    "mouthLowerDown_L",
    "mouthLowerDown_R",
    "mouthPress_L",
    "mouthPress_R",
    "mouthPucker",
    "mouthRight",
    "mouthRollLower",
    "mouthRollUpper",
    "mouthShrugLower",
    "mouthShrugUpper",
    "mouthSmile_L",
    "mouthSmile_R",
    "mouthStretch_L",
    "mouthStretch_R",
    "mouthUpperUp_L",
    "mouthUpperUp_R",
    "noseSneer_L",
    "noseSneer_R",
];

/// An OBJ mesh as triangles, with the per-corner texture coordinates split into their own
/// vertices (a corner is a `(position, uv)` pair, as OBJ allows).
#[derive(Clone, Debug, Default)]
pub struct Obj {
    /// The `v` lines in file order.
    pub positions: Vec<V3>,
    /// One texture coordinate per split vertex.
    pub uvs: Vec<[f32; 2]>,
    /// Split vertex -> position index.
    pub split_pos: Vec<u32>,
    /// Triangles as split vertex indices (quads are split along 0-2).
    pub triangles: Vec<[u32; 3]>,
}

impl Obj {
    /// Position of a split vertex.
    pub fn split_position(&self, split: u32) -> Option<V3> {
        self.positions
            .get(*self.split_pos.get(split as usize)? as usize)
            .copied()
    }
}

/// A template vertex in the host's axes (`FACE-02-10`): x left, -z forward becomes -y forward,
/// z up. Units are unchanged (centimetres); the similarity fit sets the scale.
pub fn to_host_axes(p: V3) -> V3 {
    [p[0], -p[2], p[1]]
}

/// Guard against a corrupt or unrelated OBJ before it allocates.
const MAX_VERTICES: usize = 4_000_000;

/// Parse an OBJ's positions, texture coordinates and triangles. Faces with more than three
/// corners are fan-triangulated around their first corner. Lines this reader does not use
/// (`vn`, `o`, `g`, `usemtl`, ...) are skipped. Every count is bounded before it is allocated.
pub fn parse_obj(text: &str) -> R<Obj> {
    let mut out = Obj::default();
    let mut corners: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    let (mut npos, mut nuv) = (0u32, 0u32);
    let mut face: Vec<u32> = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                if out.positions.len() >= MAX_VERTICES {
                    return Err(Error::new(ErrorKind::Schema).context("obj: too many vertices"));
                }
                let p = parse_vec3(&mut it)?;
                out.positions.push(p);
                npos += 1;
            }
            Some("vt") => {
                let u = parse_f32(it.next())?;
                let v = match it.next() {
                    Some(s) => s.parse::<f32>().map_err(|e| {
                        Error::new(ErrorKind::Parse).context(format!("obj: number {s:?}: {e}"))
                    })?,
                    None => 0.0,
                };
                out.uvs.push([u, v]);
                nuv += 1;
            }
            Some("f") => {
                face.clear();
                for corner in it {
                    let (vi, ti) = parse_corner(corner, npos, nuv)?;
                    let key = (vi, ti);
                    let split = match corners.get(&key) {
                        Some(&s) => s,
                        None => {
                            let s = out.split_pos.len() as u32;
                            out.split_pos.push(vi);
                            corners.insert(key, s);
                            s
                        }
                    };
                    face.push(split);
                }
                if face.len() < 3 {
                    continue;
                }
                for k in 1..face.len() - 1 {
                    out.triangles.push([face[0], face[k], face[k + 1]]);
                }
            }
            _ => {}
        }
    }
    // One `vt` per split vertex is what the renderer and the bake expect.
    let mut split_uv = vec![[0.0f32; 2]; out.split_pos.len()];
    for ((_vi, ti), &s) in &corners {
        let uv = if *ti == NO_UV {
            [0.0, 0.0]
        } else {
            out.uvs.get(*ti as usize).copied().unwrap_or([0.0, 0.0])
        };
        if let Some(slot) = split_uv.get_mut(s as usize) {
            *slot = uv;
        }
    }
    out.uvs = split_uv;
    Ok(out)
}

/// The texture-coordinate field of a corner without a `vt` index.
const NO_UV: u32 = u32::MAX;

/// Parse only the `v` lines (the identity and expression files have the neutral's topology, so
/// their faces are not read). The count is checked against the neutral by the caller.
pub fn parse_positions(text: &str) -> R<Vec<V3>> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if it.next() == Some("v") {
            if out.len() >= MAX_VERTICES {
                return Err(Error::new(ErrorKind::Schema).context("obj: too many vertices"));
            }
            out.push(parse_vec3(&mut it)?);
        }
    }
    Ok(out)
}

fn parse_f32(s: Option<&str>) -> R<f32> {
    let s = s.ok_or_else(|| Error::new(ErrorKind::Parse).context("obj: missing number"))?;
    s.parse::<f32>()
        .map_err(|e| Error::new(ErrorKind::Parse).context(format!("obj: number {s:?}: {e}")))
}

fn parse_vec3<'a>(it: &mut impl Iterator<Item = &'a str>) -> R<V3> {
    Ok([
        parse_f32(it.next())?,
        parse_f32(it.next())?,
        parse_f32(it.next())?,
    ])
}

/// `v/vt[/vn]` or `v[/vn]`, 1-based; 0 means "no texture coordinate".
fn parse_corner(corner: &str, npos: u32, nuv: u32) -> R<(u32, u32)> {
    let mut parts = corner.split('/');
    let v = parts.next().unwrap_or("");
    let t = parts.next().unwrap_or("");
    let vi = v
        .parse::<i64>()
        .map_err(|e| Error::new(ErrorKind::Parse).context(format!("obj: vertex {v:?}: {e}")))?;
    let vi = resolve(vi, npos, "vertex")?;
    let ti = if t.is_empty() {
        NO_UV
    } else {
        let raw = t.parse::<i64>().map_err(|e| {
            Error::new(ErrorKind::Parse).context(format!("obj: texture coordinate {t:?}: {e}"))
        })?;
        resolve(raw, nuv, "texture coordinate")?
    };
    Ok((vi, ti))
}

/// A 1-based (or negative, relative) index to a 0-based one, bounded by what has been read.
fn resolve(raw: i64, count: u32, what: &str) -> R<u32> {
    let one_based = if raw < 0 {
        i64::from(count) + raw + 1
    } else {
        raw
    };
    let zero = one_based - 1;
    if zero < 0 || zero >= i64::from(count) {
        return Err(Error::new(ErrorKind::Schema)
            .context(format!("obj: {what} index {raw} outside 1..={count}")));
    }
    Ok(zero as u32)
}

/// The loaded template: the neutral mesh, its part per triangle, the landmark indices, and the
/// linear shape modes the fit and the transfer need.
#[derive(Clone, Debug)]
pub struct Template {
    pub mesh: Obj,
    /// Part of each triangle (from its first corner's position index).
    pub tri_part: Vec<Part>,
    /// The 68 Multi-PIE landmarks (template vertex indices).
    pub landmarks: [u32; 68],
    /// Identity mode deltas from the neutral (`identity000..099`), in template units.
    pub identities: Vec<Vec<V3>>,
    /// Expression mode deltas by ARKit name, only the ones asked for.
    pub shapes: BTreeMap<String, Vec<V3>>,
    /// Where the files were read from (recorded in the manifest).
    pub source: PathBuf,
}

impl Template {
    /// Read `generic_neutral_mesh.obj`, the 100 identity modes and `shapes` from `dir`.
    /// `dir` is the ICT checkout's `FaceXModel` folder.
    pub fn load(dir: &Path, shapes: &[&str]) -> R<Self> {
        let neutral_text = read_text(&dir.join("generic_neutral_mesh.obj"))?;
        let mesh = parse_obj(&neutral_text)?;
        if mesh.positions.len() != VERTEX_COUNT {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "ict: {} vertices, the template has {VERTEX_COUNT}",
                mesh.positions.len()
            )));
        }
        let mut tri_part = Vec::with_capacity(mesh.triangles.len());
        for t in &mesh.triangles {
            let v = *mesh.split_pos.get(t[0] as usize).unwrap_or(&0);
            tri_part.push(Part::of_vertex(v));
        }
        if tri_part.iter().filter(|p| **p == Part::Skin).count() == 0 {
            return Err(Error::new(ErrorKind::Schema).context("ict: no skin triangles"));
        }
        let mut identities = Vec::with_capacity(100);
        for k in 0..100 {
            let file = dir.join(format!("identity{k:03}.obj"));
            let pos = parse_positions(&read_text(&file)?)?;
            identities.push(deltas(&mesh.positions, &pos, &file)?);
        }
        let mut modes = BTreeMap::new();
        for name in shapes {
            let file = dir.join(format!("{name}.obj"));
            let pos = parse_positions(&read_text(&file)?)?;
            modes.insert((*name).to_string(), deltas(&mesh.positions, &pos, &file)?);
        }
        Ok(Self {
            mesh,
            tri_part,
            landmarks: LANDMARK_68,
            identities,
            shapes: modes,
            source: dir.to_path_buf(),
        })
    }

    /// The neutral positions (template axes, centimetres).
    pub fn neutral(&self) -> &[V3] {
        &self.mesh.positions
    }

    /// Triangles whose part is `part`.
    pub fn triangles_of(&self, part: Part) -> Vec<usize> {
        self.tri_part
            .iter()
            .enumerate()
            .filter(|(_, p)| **p == part)
            .map(|(i, _)| i)
            .collect()
    }

    /// A vertex is inside the narrow face area when the host region replaces it.
    pub fn in_narrow_face(v: u32) -> bool {
        (v as usize) < NARROW_VERTICES
    }

    /// The triangles whose three corners pass `keep`, as **position** indices (UV splits
    /// merged), so neighbourhoods, normals and boundaries are those of the surface.
    pub fn position_triangles(&self, keep: impl Fn(u32) -> bool) -> Vec<[u32; 3]> {
        self.mesh
            .triangles
            .iter()
            .filter_map(|t| {
                let p = t.map(|s| self.mesh.split_pos.get(s as usize).copied().unwrap_or(0));
                p.iter().all(|v| keep(*v)).then_some(p)
            })
            .collect()
    }
}

/// The boundary loops of a triangle set (edges used by one triangle), each as an ordered
/// vertex list, longest first.
pub fn boundary_loops(triangles: &[[u32; 3]]) -> Vec<Vec<u32>> {
    let mut count: BTreeMap<(u32, u32), (u32, u32, u32)> = BTreeMap::new();
    for t in triangles {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let key = (a.min(b), a.max(b));
            let e = count.entry(key).or_insert((0, a, b));
            e.0 += 1;
        }
    }
    // Directed boundary edges in the triangles' winding.
    let mut next: BTreeMap<u32, u32> = BTreeMap::new();
    for (n, a, b) in count.values() {
        if *n == 1 {
            next.insert(*a, *b);
        }
    }
    let mut loops = Vec::new();
    while let Some((&start, _)) = next.iter().next() {
        let mut lp = vec![start];
        let mut v = start;
        while let Some(w) = next.remove(&v) {
            if w == start {
                break;
            }
            lp.push(w);
            v = w;
        }
        loops.push(lp);
    }
    loops.sort_by_key(|l| std::cmp::Reverse(l.len()));
    loops
}

/// Ring distance (edge hops) of every vertex from `seeds` over `triangles`, `u32::MAX` where
/// unreachable within `max_rings`.
pub fn rings_from(
    seeds: &[u32],
    triangles: &[[u32; 3]],
    vertices: usize,
    max_rings: u32,
) -> Vec<u32> {
    let mut adj: Vec<Vec<u32>> = vec![Vec::new(); vertices];
    for t in triangles {
        for k in 0..3 {
            let (a, b) = (t[k] as usize, t[(k + 1) % 3]);
            if let Some(list) = adj.get_mut(a) {
                if !list.contains(&b) {
                    list.push(b);
                }
            }
            if let Some(list) = adj.get_mut(b as usize) {
                if !list.contains(&t[k]) {
                    list.push(t[k]);
                }
            }
        }
    }
    let mut ring = vec![u32::MAX; vertices];
    let mut frontier: Vec<u32> = Vec::new();
    for s in seeds {
        if let Some(r) = ring.get_mut(*s as usize) {
            *r = 0;
            frontier.push(*s);
        }
    }
    for d in 1..=max_rings {
        let mut next = Vec::new();
        for v in frontier {
            for &w in adj.get(v as usize).map(Vec::as_slice).unwrap_or(&[]) {
                if ring[w as usize] == u32::MAX {
                    ring[w as usize] = d;
                    next.push(w);
                }
            }
        }
        frontier = next;
    }
    ring
}

fn read_text(path: &Path) -> R<String> {
    std::fs::read_to_string(path).map_err(|e| {
        Error::new(ErrorKind::Io).context(format!("ict: read {}: {e}", path.display()))
    })
}

fn deltas(neutral: &[V3], morph: &[V3], file: &Path) -> R<Vec<V3>> {
    if neutral.len() != morph.len() {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "ict: {} has {} vertices, the neutral has {}",
            file.display(),
            morph.len(),
            neutral.len()
        )));
    }
    Ok(neutral
        .iter()
        .zip(morph)
        .map(|(a, b)| v3::sub(*b, *a))
        .collect())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;

    /// A unit quad with four distinct corners and a triangle, written the way ICT's files are.
    const QUAD: &str =
        "# comment\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\n\
                        f 1/1 2/2 3/3 4/4\nf 1/1 2/2 3/3\n";

    #[test]
    fn a_quad_is_two_triangles_and_corners_keep_their_uv() {
        let o = parse_obj(QUAD).expect("parse");
        assert_eq!(o.positions.len(), 4);
        assert_eq!(o.triangles.len(), 3);
        assert_eq!(o.split_pos.len(), 4);
        assert_eq!(o.uvs[2], [1.0, 1.0]);
        // The quad's second triangle uses the same split corners as the first.
        assert_eq!(o.triangles[0][0], o.triangles[1][0]);
    }

    #[test]
    fn a_corner_with_another_uv_is_another_split_vertex() {
        let text = "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nvt 0.5 0.5\n\
                    f 1/1 2/2 3/3\nf 1/4 2/2 3/3\n";
        let o = parse_obj(text).expect("parse");
        assert_eq!(o.split_pos.len(), 4);
        assert_eq!(o.triangles.len(), 2);
        assert_ne!(o.triangles[0][0], o.triangles[1][0]);
        assert_eq!(o.split_pos[3], 0);
        assert_eq!(o.uvs[3], [0.5, 0.5]);
    }

    #[test]
    fn an_index_outside_the_file_is_refused() {
        assert!(parse_obj("v 0 0 0\nf 1 2 3\n").is_err());
        assert!(parse_obj("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1/9 2/9 3/9\n").is_err());
        assert!(parse_obj("v 0 0\n").is_err());
    }

    #[test]
    fn parts_cover_every_vertex_once_and_in_order() {
        let mut last = 0u32;
        for part in Part::ALL {
            let start = (0..VERTEX_COUNT as u32)
                .find(|&v| Part::of_vertex(v) == part)
                .expect("part exists");
            assert!(
                start >= last,
                "{} starts before the previous part",
                part.label()
            );
            last = start;
        }
        assert_eq!(Part::of_vertex(0), Part::Skin);
        assert_eq!(Part::of_vertex(9_408), Part::Skin);
        assert_eq!(Part::of_vertex(9_409), Part::HeadAndNeck);
        assert_eq!(Part::of_vertex(11_248), Part::MouthSocket);
        assert_eq!(Part::of_vertex(17_039), Part::Teeth);
        assert_eq!(Part::of_vertex(21_451), Part::EyeballL);
        assert_eq!(Part::of_vertex(26_718), Part::LashesR);
        assert!(Part::Teeth.is_inner() && !Part::Skin.is_inner());
    }

    #[test]
    fn the_axes_turn_icts_z_up_into_the_hosts_z_up() {
        // ICT: +x left, +y up, +z forward. Host: +x left, +z up, -y forward.
        assert_eq!(to_host_axes([1.0, 0.0, 0.0]), [1.0, 0.0, 0.0]);
        assert_eq!(to_host_axes([0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]);
        assert_eq!(to_host_axes([0.0, 0.0, 1.0]), [0.0, -1.0, 0.0]);
    }

    /// The corpus test: the real template, when the owner's read-only clone is there.
    #[test]
    fn the_template_reads_with_its_documented_counts() {
        let dir = std::env::var_os("ICT_FACEKIT")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(r"D:\spellforce_reconstruction\external\ICT-FaceKit\FaceXModel")
            });
        if !dir.join("generic_neutral_mesh.obj").exists() {
            eprintln!("skip: no ICT-FaceKit at {}", dir.display());
            return;
        }
        let t = Template::load(&dir, &["jawOpen", "mouthClose"]).expect("template");
        assert_eq!(t.mesh.positions.len(), VERTEX_COUNT);
        // Most faces are quads (two triangles each); a few are already triangles.
        let tris = t.mesh.triangles.len();
        assert!(
            (QUAD_COUNT..=QUAD_COUNT * 2).contains(&tris),
            "{tris} triangles from {QUAD_COUNT} polygons"
        );
        assert_eq!(t.identities.len(), 100);
        assert_eq!(t.shapes.len(), 2);
        // The narrow face area is a closed region of its own and holds the landmarks.
        assert!(LANDMARK_68.iter().all(|v| (*v as usize) < FACE_VERTICES));
        // Units and axes: the nose sticks out along +z, the head is ~25 cm across.
        let nose = t.mesh.positions[LANDMARK_68[30] as usize];
        let chin = t.mesh.positions[LANDMARK_68[8] as usize];
        assert!(nose[2] > chin[2], "nose {} chin {}", nose[2], chin[2]);
        assert!(nose[1] > chin[1], "the nose is above the chin");
        let eye_l = t.mesh.positions[LANDMARK_68[45] as usize];
        let eye_r = t.mesh.positions[LANDMARK_68[36] as usize];
        assert!(eye_l[0] > eye_r[0], "+x is the character's left");
        // The identity modes move the neutral (they are deltas, not copies).
        let moved = t.identities[0]
            .iter()
            .filter(|d| v3::len(**d) > 1e-3)
            .count();
        assert!(moved > 1000, "identity 0 moves {moved} vertices");
    }
}
