// SPDX-License-Identifier: GPL-3.0-or-later
//! How a building's body mesh comes apart for its construction and in which order the parts stand
//! up (DESTRUCT-01-BUILDUP, ours).
//!
//! The parts are the mesh's own connected components (the weld and the union-find of
//! [`crate::collapse::pieces`]). Two things differ from the collapse's cut, because here a part is
//! looked at while it stands still:
//!
//! * a tall component (a tower's shaft, a wall shell, a roof) is cut into **courses** by level
//!   planes. The cut is exact - a triangle across the plane is clipped, its corners interpolated -
//!   and each course wears a rim as thick as a wall on its top and bottom, so a half built shell
//!   shows a wall's top and the room inside it, not an edge of paper;
//! * every vertex keeps its own texture coordinate and normal, so the finished parts are the
//!   building's surface to the last texel, and the parts of a back-face culled material get the
//!   inside of their surface as well (seen only while the roof is missing).
//!
//! The order is built on what carries what: two parts touch when their surfaces pass within
//! [`CELL`]-sized boxes of each other, and a part is carried by the touching parts that start
//! below it. A part comes only after all that carry it.
#![allow(clippy::indexing_slicing)]

use crate::collapse::pieces::{weld_mesh, TemplatePieces, UnionFind, GUARD_PIECE};
use crate::face_head::closest_point;
use crate::math::Vec3;
use crate::scene::{Mesh, SubMeshRange, Vertex};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The side of the boxes the touch test sorts the surfaces into, world units (a cell is 1.4).
const CELL: f32 = 0.16;
/// A part that starts this little over the ground stands on it.
const GROUND_SLACK: f32 = 0.3;
/// How much lower a part has to start to carry its neighbour.
const LOWER: f32 = 0.05;
/// A component this tall is laid in courses.
const COURSE_FROM: f32 = 1.7;
/// The height of a course, about; a tall building's are higher ([`course_height`]).
const COURSE: f32 = 0.45;
/// Courses of one component at most.
const MAX_COURSES: usize = 18;
/// A component narrower than this in both directions is a post or a beam: it comes whole.
const POST: f32 = 0.9;
/// A component smaller than this (its box's diagonal) comes with the part it touches.
const CHIP: f32 = 0.7;
/// A component with less surface than this per unit of its length is a rope or a chain.
const CORD: f32 = 0.3;
/// A component over the ground with a smaller share of its box's surface than this is a horn, a
/// tusk or a blade: slim and bent, so a course of it would be a sliver in the air.
const SLIM: f32 = 0.2;
/// The same for one that is flat: narrower than this one way. A flat wall fills half its box or
/// more.
const SLIM_THIN: f32 = 0.45;
const THIN: f32 = 0.5;
/// How thick a cut wall looks: the width of the rim on a half built shell.
const WALL: f32 = 0.18;
/// The parts of a building past which small touching ones come together.
const MAX_PARTS: usize = 110;
/// How big (its box's diagonal) such a group may get. A building of more parts than
/// [`MAX_PARTS`] keeps them where no two are this close: a lump would be worse.
const GROUP: f32 = 1.7;
/// How far a part has to stand out over another to stick up through it.
const OUT: f32 = 0.12;
/// A growing part gets its surface in layers about this thick, so only the topmost is squeezed.
const LAYER: f32 = 0.15;
/// Layers of one part at most.
const MAX_LAYERS: usize = 10;
/// A part whose supports reach over less than this share of its length does not stand on them: it
/// hangs, or it would tip.
const STEADY: f32 = 0.4;
/// A part flatter than this lies: a floor, a bar.
const FLAT: f32 = 0.4;
/// A bar touches the upper third of a cloth at this share of its height and above.
const CLOTH_TOP: f32 = 0.7;
/// How far into the last part's time the next one may already grow, as a share of its own.
const OVERLAP: f32 = 0.35;

/// One part of the building.
#[derive(Clone, Debug)]
pub struct Part {
    /// Its slice of [`BuildPlan::vertices`].
    pub first_vertex: usize,
    pub vertex_count: usize,
    pub lo: Vec3,
    pub hi: Vec3,
    /// The parts it stands on (indices into [`BuildPlan::parts`]); empty for one on the ground.
    pub carriers: Vec<u16>,
    /// The part starts at the ground.
    pub grounded: bool,
    /// Nothing in the data touches this part: it hangs in the air of the finished building too.
    pub loose: bool,
    /// The share of the work from which it grows.
    pub from: f32,
    /// The share of the work at which it is whole and settles.
    pub at: f32,
    /// The axis it grows along: up, or along its length for a beam or a plank.
    pub axis: usize,
    /// It grows from the axis' high end down (the end nearer to what carries it).
    pub reversed: bool,
}

impl Part {
    /// How far a point along the part's axis may reach when the share `grown` of it is there:
    /// the plane everything beyond is laid flat on.
    pub fn front(&self, grown: f32) -> f32 {
        let (lo, hi) = (self.lo.to_array()[self.axis], self.hi.to_array()[self.axis]);
        let grown = grown.clamp(0.0, 1.0);
        if self.reversed {
            hi + (lo - hi) * grown
        } else {
            lo + (hi - lo) * grown
        }
    }
}

/// The parts of a building body, in the order they come, and the mesh that draws them.
#[derive(Clone, Debug)]
pub struct BuildPlan {
    pub parts: Vec<Part>,
    /// Part after part, then eight vertices of the body's box that nothing draws (they keep the
    /// mesh's bounds the building's own whatever part of it stands).
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// One range per submesh of the body; `material` is the **submesh's number** in the body, the
    /// caller puts the scene's material there.
    pub submeshes: Vec<SubMeshRange>,
    /// The body's surface triangles, inside copies and caps among `indices`.
    pub surface_triangles: usize,
    /// Per submesh, how many of its indices (the first ones) are the body's surface.
    surface_indices: Vec<usize>,
    pub inside_triangles: usize,
    pub cap_triangles: usize,
    /// Components laid in courses.
    pub coursed: usize,
}

/// A triangle on its way: its submesh and its corners.
#[derive(Clone, Copy)]
struct Tri {
    submesh: usize,
    corners: [Vertex; 3],
    /// What it is: the body's surface, or a cap.
    cap: bool,
    /// It lines the inside of the component it belongs to ([`enclose`]).
    inner: bool,
}

/// A part before the order is known.
struct Raw {
    tris: Vec<Tri>,
    /// Where it was cut when a piece hangs down from it below that.
    cut_at: Option<f32>,
    /// The course below it in the same component.
    under: Option<usize>,
    /// One course of a taller component.
    course: bool,
    /// It moves in the building's own animation (a crane, a saw): it is set on the rest.
    moving: bool,
    /// A rope or a chain: it hangs, whatever its lower end lies on.
    cord: bool,
}

/// What the plan has to know about a submesh's material.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Skin {
    /// It draws only its front faces.
    pub culled: bool,
    /// Its texture has holes or is glass (a lattice, leaves, a crystal): a wall of it has no
    /// thickness to show where it is cut.
    pub sheer: bool,
}

fn area(tris: &[Tri]) -> f32 {
    tris.iter()
        .filter(|t| !t.cap)
        .map(|t| {
            let [a, b, c] = t.corners;
            (pos(&b) - pos(&a)).cross(pos(&c) - pos(&a)).length() * 0.5
        })
        .sum()
}

/// Whether a component is a rope or a chain: next to no surface for its length, or one narrow
/// upright card. A pole or a trestle that stands on the ground is none.
fn is_cord(tris: &[Tri], (lo, hi): (Vec3, Vec3), ground: f32) -> bool {
    let size = hi - lo;
    let card = size.x.min(size.z) < 0.03 && size.x.max(size.z) < 0.6 && size.y > 2.0;
    let pole = lo.y <= ground + GROUND_SLACK && size.y > 0.7 && size.x.max(size.z) > 0.15;
    size.length() > 0.7 && (card || !pole && area(tris) < CORD * size.length())
}

/// Whether a component is a rope with its load at the foot: a card where it is cut half way up.
fn holds_load(tris: &[Tri], (lo, hi): (Vec3, Vec3)) -> bool {
    let size = hi - lo;
    if size.y < 2.0 * size.x.max(size.z) || size.y < 2.0 {
        return false;
    }
    let (_, _, edges) = cut(tris.to_vec(), lo.y + 0.55 * size.y);
    let ends = || edges.iter().flat_map(|(_, a, b)| [a, b]);
    let wide = |axis: usize| {
        let at = || ends().map(|v| v.position[axis]);
        at().fold(f32::MIN, f32::max) - at().fold(f32::MAX, f32::min)
    };
    let (x, z) = (wide(0), wide(2));
    !edges.is_empty() && x.min(z) < 0.03 && x.max(z) < 0.6
}

/// Whether a component over the ground is a horn or a blade ([`SLIM`]).
fn is_slim(tris: &[Tri], (lo, hi): (Vec3, Vec3), ground: f32) -> bool {
    let s = hi - lo;
    let filled = area(tris) / (2.0 * (s.x * s.y + s.y * s.z + s.z * s.x)).max(f32::MIN_POSITIVE);
    let thin = s.x.min(s.z) < THIN;
    lo.y > ground + GROUND_SLACK && filled < if thin { SLIM_THIN } else { SLIM }
}

fn pos(v: &Vertex) -> Vec3 {
    Vec3::from_array(v.position)
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// The point of the edge `a`-`b` at height `y`. The edge is taken from its lower end whichever
/// way it is asked for, so the two triangles that share it get the same point.
fn cut_edge(a: &Vertex, b: &Vertex, y: f32) -> Vertex {
    let (a, b) = if a.position[1] <= b.position[1] {
        (a, b)
    } else {
        (b, a)
    };
    let span = b.position[1] - a.position[1];
    let t = if span > 1e-9 {
        ((y - a.position[1]) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut position = lerp3(a.position, b.position, t);
    position[1] = y;
    Vertex {
        position,
        normal: Vec3::from_array(lerp3(a.normal, b.normal, t))
            .normalize_or(Vec3::from_array(a.normal))
            .to_array(),
        uv: [
            a.uv[0] + (b.uv[0] - a.uv[0]) * t,
            a.uv[1] + (b.uv[1] - a.uv[1]) * t,
        ],
    }
}

/// Cut triangles at height `y`: what lies below, what lies above, and the cut's own segments.
fn cut(tris: Vec<Tri>, y: f32) -> (Vec<Tri>, Vec<Tri>, Vec<Edge>) {
    const EPS: f32 = 1e-4;
    let (mut below, mut above, mut segments) = (Vec::new(), Vec::new(), Vec::new());
    for tri in tris {
        let side = tri.corners.map(|c| {
            let d = c.position[1] - y;
            if d > EPS {
                1
            } else if d < -EPS {
                -1
            } else {
                0
            }
        });
        if side.iter().all(|s| *s <= 0) {
            below.push(tri);
            continue;
        }
        if side.iter().all(|s| *s >= 0) {
            above.push(tri);
            continue;
        }
        let (mut lower, mut upper): (Vec<Vertex>, Vec<Vertex>) = (Vec::new(), Vec::new());
        let mut on: Vec<Vertex> = Vec::new();
        for e in 0..3 {
            let (a, b) = (&tri.corners[e], &tri.corners[(e + 1) % 3]);
            let (sa, sb) = (side[e], side[(e + 1) % 3]);
            if sa <= 0 {
                lower.push(*a);
            }
            if sa >= 0 {
                upper.push(*a);
            }
            if sa == 0 {
                on.push(*a);
            }
            if sa * sb < 0 {
                let p = cut_edge(a, b, y);
                lower.push(p);
                upper.push(p);
                on.push(p);
            }
        }
        for (poly, out) in [(lower, &mut below), (upper, &mut above)] {
            for k in 1..poly.len().saturating_sub(1) {
                out.push(Tri {
                    corners: [poly[0], poly[k], poly[k + 1]],
                    ..tri
                });
            }
        }
        if let [a, b] = on[..] {
            segments.push((tri.submesh, a, b));
        }
    }
    (below, above, segments)
}

/// A cut's edge: the two points where the plane met a triangle, and the triangle's submesh.
type Edge = (usize, Vertex, Vertex);

fn flat(v: &Vertex) -> [f32; 2] {
    [v.position[0], v.position[2]]
}

/// Close the ends a cut through an open shell leaves: each loose end is joined to the nearest
/// other loose end.
fn close_ends(edges: &mut Vec<Edge>) {
    let key = |v: &Vertex| flat(v).map(|c| (c * 500.0).round() as i64);
    let mut ends: BTreeMap<[i64; 2], (usize, usize, Vertex)> = BTreeMap::new();
    for (submesh, a, b) in edges.iter() {
        for v in [a, b] {
            ends.entry(key(v)).or_insert((0, *submesh, *v)).0 += 1;
        }
    }
    let mut loose: Vec<(usize, Vertex)> = ends
        .into_values()
        .filter(|(n, ..)| n % 2 == 1)
        .map(|(_, s, v)| (s, v))
        .collect();
    while let Some((submesh, a)) = loose.pop() {
        let far = |v: &Vertex| (pos(v) - pos(&a)).length();
        let near = loose
            .iter()
            .enumerate()
            .min_by(|(_, p), (_, q)| far(&p.1).total_cmp(&far(&q.1)))
            .map(|(i, _)| i);
        let Some(i) = near else {
            break;
        };
        let (_, b) = loose.swap_remove(i);
        edges.push((submesh, a, b));
    }
}

/// How far the ray from `from` along `dir` runs until it meets an edge, and how many it meets.
fn meets(edges: &[Edge], from: [f32; 2], dir: [f32; 2]) -> (f32, usize) {
    let cross = |a: [f32; 2], b: [f32; 2]| a[0] * b[1] - a[1] * b[0];
    let mut hits: Vec<f32> = edges
        .iter()
        .filter_map(|(_, a, b)| {
            let (a, b) = (flat(a), flat(b));
            let along = [b[0] - a[0], b[1] - a[1]];
            let to = [a[0] - from[0], a[1] - from[1]];
            let det = cross(dir, along);
            if det.abs() < 1e-9 {
                return None;
            }
            let (t, u) = (cross(to, along) / det, cross(to, dir) / det);
            // Half open, so a corner two edges share counts once.
            (t > 0.0 && (0.0..1.0).contains(&u)).then_some(t)
        })
        .collect();
    hits.sort_by(f32::total_cmp);
    // Two sheets of the data in one place are one wall face.
    hits.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
    (hits.first().copied().unwrap_or(f32::MAX), hits.len())
}

/// The rim of a cut: the wall's top as a band [`WALL`] wide on the inside of the section's
/// outline, and the same band looking down for the course above. A thin part (a beam, a real
/// wall with two faces) is closed right across. The band wears the texels of the edge it was cut
/// at, so it has the wall's own colours.
fn caps(cut_y: f32, mut edges: Vec<Edge>, skins: &[Skin]) -> [Vec<Tri>; 2] {
    close_ends(&mut edges);
    let mut out = [Vec::new(), Vec::new()];
    let solid = |s: usize| !skins.get(s).is_some_and(|k| k.sheer);
    for (submesh, a, b) in edges.iter().filter(|e| solid(e.0)) {
        let (pa, pb) = (flat(a), flat(b));
        let (dx, dz) = (pb[0] - pa[0], pb[1] - pa[1]);
        let long = (dx * dx + dz * dz).sqrt();
        if long < 1e-4 {
            continue;
        }
        // The side that is inside, by counting the edges a ray crosses. The ray starts beside
        // the middle of the edge and leans a little, so it does not run through corners.
        let middle = [(pa[0] + pb[0]) * 0.5, (pa[1] + pb[1]) * 0.5];
        let inside = [[-dz / long, dx / long], [dz / long, -dx / long]]
            .into_iter()
            .filter_map(|n| {
                let from = [middle[0] + n[0] * 2e-3, middle[1] + n[1] * 2e-3];
                let lean = [n[0] + n[1] * 0.0137, n[1] - n[0] * 0.0137];
                let (gap, crossed) = meets(&edges, from, lean);
                (crossed % 2 == 1).then_some((n, gap))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((n, gap)) = inside else {
            continue;
        };
        let wide = if gap < 2.0 * WALL {
            gap * 0.5 + 2e-3
        } else {
            WALL
        };
        for (side, up) in [(0, 1.0), (1, -1.0)] {
            let v = |v: &Vertex, inward: f32| Vertex {
                position: [
                    v.position[0] + n[0] * inward,
                    cut_y,
                    v.position[2] + n[1] * inward,
                ],
                normal: [0.0, up, 0.0],
                uv: v.uv,
            };
            let quad = [v(a, 0.0), v(b, 0.0), v(b, wide), v(a, wide)];
            for corners in [[0, 1, 2], [0, 2, 3]] {
                out[side].push(facing(Tri {
                    submesh: *submesh,
                    corners: corners.map(|i: usize| quad[i]),
                    cap: true,
                    inner: false,
                }));
            }
        }
    }
    out
}

/// Wind a triangle so its front is the side its normal points to: the data's front faces have
/// `dot(normal, (b - a) x (c - a)) < 0` in the mesh files' axes, which the swap of y and z on the
/// way into the scene turns into `> 0` (`gpu::culling_primitive`).
fn facing(mut tri: Tri) -> Tri {
    let [a, b, c] = tri.corners;
    let n = (pos(&b) - pos(&a)).cross(pos(&c) - pos(&a));
    if n.dot(Vec3::from_array(a.normal)) < 0.0 {
        tri.corners = [a, c, b];
    }
    tri
}

fn bounds<'a>(tris: impl IntoIterator<Item = &'a Tri>) -> (Vec3, Vec3) {
    tris.into_iter()
        .flat_map(|t| t.corners.iter())
        .fold((Vec3::splat_max(), Vec3::splat_min()), |(lo, hi), v| {
            (lo.min(pos(v)), hi.max(pos(v)))
        })
}

/// The empty box's two corners.
trait Extremes {
    fn splat_max() -> Vec3;
    fn splat_min() -> Vec3;
}

impl Extremes for Vec3 {
    fn splat_max() -> Vec3 {
        Vec3::new(f32::MAX, f32::MAX, f32::MAX)
    }
    fn splat_min() -> Vec3 {
        Vec3::new(f32::MIN, f32::MIN, f32::MIN)
    }
}

/// The height of a course for a building this tall.
fn course_height(building: f32) -> f32 {
    COURSE.max(building / 16.0)
}

/// Whether a component is laid in courses: tall, and not a post.
fn takes_courses((lo, hi): (Vec3, Vec3)) -> bool {
    hi.y - lo.y >= COURSE_FROM && (hi.x - lo.x >= POST || hi.z - lo.z >= POST)
}

/// Give what stands wholly inside a coursed component (the dark lining behind a tower's arrow
/// slits) to that component, so it grows with the walls around it and never stands bare. Inside
/// is where the wall's section at the component's middle height stands on every side of all four
/// corners of its box.
fn enclose(mut groups: Vec<Vec<Tri>>) -> Vec<Vec<Tri>> {
    let boxes: Vec<(Vec3, Vec3)> = groups.iter().map(bounds).collect();
    let mut into: Vec<Option<usize>> = vec![None; groups.len()];
    for (i, (lo, hi)) in boxes.iter().enumerate() {
        let y = (lo.y + hi.y) * 0.5;
        into[i] = (0..groups.len()).find(|&w| {
            let (wlo, whi) = boxes[w];
            if w == i
                || !takes_courses(boxes[w])
                || wlo.x >= lo.x
                || wlo.z >= lo.z
                || whi.x <= hi.x
                || whi.z <= hi.z
                || wlo.y > lo.y + LOWER
                || whi.y < hi.y - LOWER
            {
                return false;
            }
            let (_, _, mut edges) = cut(groups[w].clone(), y);
            close_ends(&mut edges);
            [(lo.x, lo.z), (lo.x, hi.z), (hi.x, lo.z), (hi.x, hi.z)]
                .into_iter()
                .all(|(x, z)| {
                    // A wall on every side. Not a count of crossings: walls have slits and two
                    // faces.
                    [[1.0, 0.013], [-1.0, 0.013], [0.013, 1.0], [0.013, -1.0]]
                        .into_iter()
                        .all(|dir: [f32; 2]| {
                            // Two more beside it, past the slit it may look through.
                            [0.0, 0.4, -0.4].into_iter().any(|lean| {
                                let dir = [dir[0] + dir[1] * lean, dir[1] - dir[0] * lean];
                                meets(&edges, [x, z], dir).1 > 0
                            })
                        })
                })
        });
    }
    // A shell in a shell: to the outermost.
    for i in 0..groups.len() {
        let mut to = i;
        while let Some(w) = into[to] {
            to = w;
        }
        if to != i {
            let inner = std::mem::take(&mut groups[i]);
            groups[to].extend(inner.into_iter().map(|t| Tri { inner: true, ..t }));
        }
    }
    groups.retain(|g| !g.is_empty());
    groups
}

/// One component laid in courses, bottom to top, or whole.
struct Laid {
    levels: Vec<Vec<Tri>>,
    /// Per level, where it was cut when hanging pieces from under the cut came to it.
    cut_at: Vec<Option<f32>>,
    cord: bool,
}

/// Whether more than half the component's surface wears a sheer texture (holes).
fn holed(tris: &[Tri], skins: &[Skin]) -> bool {
    let sheer = |t: &&Tri| skins.get(t.submesh).is_some_and(|k| k.sheer);
    let sheer: Vec<Tri> = tris.iter().filter(sheer).copied().collect();
    area(&sheer) > 0.5 * area(tris)
}

/// Lay one component in courses, bottom to top, when it is tall and not a post, a rope or a horn,
/// nor a sheer cloth over the ground, nor one reaching the ground that a bar touches high up.
fn courses(tris: Vec<Tri>, step: f32, ground: f32, skins: &[Skin], bar_hang: bool) -> Laid {
    let (lo, hi) = bounds(&tris);
    let tall = hi.y - lo.y;
    let holed = holed(&tris, skins);
    let cord = is_cord(&tris, (lo, hi), ground) || holds_load(&tris, (lo, hi));
    // A sheer cloth over the ground is not laid in courses: a course of it would be a few scraps
    // in the air. One that reaches the ground is left whole when a bar touches its upper third,
    // so it hangs from the bar whole.
    let lace = holed && (lo.y > ground + GROUND_SLACK || bar_hang);
    if cord || lace || !takes_courses((lo, hi)) || is_slim(&tris, (lo, hi), ground) {
        return Laid {
            levels: vec![tris],
            cut_at: vec![None],
            cord,
        };
    }
    let n = ((tall / step).round() as usize).clamp(2, MAX_COURSES);
    let (mut rest, mut levels) = (tris, Vec::new());
    for k in 1..n {
        let y = lo.y + tall * k as f32 / n as f32;
        let (mut below, mut above, segments) = cut(rest, y);
        if below.is_empty() || above.is_empty() {
            rest = below;
            rest.append(&mut above);
            continue;
        }
        let [top, bottom] = caps(y, segments, skins);
        below.extend(top);
        above.extend(bottom);
        levels.push(below);
        rest = above;
    }
    levels.push(rest);
    Laid {
        cut_at: vec![None; levels.len()],
        levels,
        cord: false,
    }
}

/// A point as a key: the two sides of a cut have the same corners.
fn spot(v: &Vertex) -> [i32; 3] {
    v.position.map(|c| (c * 1000.0).round() as i32)
}

/// The box of the touch test a point lies in.
fn cell(p: Vec3) -> [i32; 3] {
    p.to_array().map(|c| (c / CELL).floor() as i32)
}

/// Points all over a triangle, closer than the boxes of the touch test.
fn sampled(t: &Tri, mut at: impl FnMut(Vec3)) {
    let [a, b, c] = t.corners.map(|v| pos(&v));
    let long = (b - a).length().max((c - a).length()).max((c - b).length());
    let n = ((long / (CELL * 0.8)).ceil() as usize).clamp(1, 400);
    for u in 0..=n {
        for v in 0..=(n - u) {
            at(a + (b - a).scale(u as f32 / n as f32) + (c - a).scale(v as f32 / n as f32));
        }
    }
}

/// The box itself and those around it.
fn around_cell(at: [i32; 3]) -> impl Iterator<Item = [i32; 3]> {
    (0..27).map(move |k| [at[0] + k % 3 - 1, at[1] + k / 3 % 3 - 1, at[2] + k / 9 - 1])
}

/// Whether something of this outline stands on supports that reach from `lo` to `hi`.
fn steady(outline: (Vec3, Vec3), (lo, hi): (Vec3, Vec3)) -> bool {
    let size = outline.1 - outline.0;
    let (long, reach) = if size.x >= size.z {
        (size.x, hi.x - lo.x)
    } else {
        (size.z, hi.z - lo.z)
    };
    reach + 2.0 * CELL >= STEADY * long
}

/// Whether the middle of an outline lies over what carries it, which reaches from `lo` to `hi`: a
/// roof leaf on the head of one post does not, nor half a roof on the posts of its own rim.
fn balanced(outline: (Vec3, Vec3), (lo, hi): (Vec3, Vec3)) -> bool {
    let middle = (outline.0 + outline.1).scale(0.5);
    let over = |at: f32, lo: f32, hi: f32| at >= lo - CELL && at <= hi + CELL;
    over(middle.x, lo.x, hi.x) && over(middle.z, lo.z, hi.z)
}

/// Whether a box is a post's: narrow both ways and taller than wide.
fn is_post((lo, hi): (Vec3, Vec3)) -> bool {
    let size = hi - lo;
    let wide = size.x.max(size.z);
    wide < POST && size.y > 1.5 * wide
}

/// Whether a box is a bar's: flat, slim and long.
fn is_bar((lo, hi): (Vec3, Vec3)) -> bool {
    let size = hi - lo;
    let (slim, long) = (size.x.min(size.z), size.x.max(size.z));
    size.y < FLAT && slim < FLAT && long > 2.0 * slim.max(size.y)
}

/// Whether a box is a floor's: flat and wide both ways.
fn is_floor((lo, hi): (Vec3, Vec3)) -> bool {
    let size = hi - lo;
    size.y < FLAT && size.x.min(size.z) > POST
}

/// The connected pieces of a course.
fn pieces_of(tris: Vec<Tri>) -> Vec<Vec<Tri>> {
    let mut sets = UnionFind::new(tris.len());
    let mut first: HashMap<[i32; 3], u32> = HashMap::new();
    for (i, t) in tris.iter().enumerate() {
        for v in &t.corners {
            let other = *first.entry(spot(v)).or_insert(i as u32);
            sets.union(i as u32, other);
        }
    }
    let mut out: BTreeMap<u32, Vec<Tri>> = BTreeMap::new();
    for (i, t) in tris.into_iter().enumerate() {
        out.entry(sets.find(i as u32)).or_default().push(t);
    }
    out.into_values().collect()
}

/// A piece of a course that neither stands on the ground, on the course under it nor on another
/// component comes with the course over it: the tip of a tusk that bends down, the eave of a roof
/// that reaches the wall only higher up. That course keeps the height of its cut for the order: by
/// its new lowest point a chimney's head would come before the neck round its flue.
fn settle(laid: &mut [Laid], ground: f32) {
    let lows: Vec<f32> = laid
        .iter()
        .map(|l| {
            let all = l.levels.iter().map(|t| bounds(t).0.y);
            all.fold(f32::MAX, f32::min)
        })
        .collect();
    let mut cells: HashMap<[i32; 3], Vec<u16>> = HashMap::new();
    for (i, l) in laid.iter().enumerate().filter(|(_, l)| !l.cord) {
        for t in l.levels.iter().flatten().filter(|t| !t.cap) {
            sampled(t, |p| {
                let here = cells.entry(cell(p)).or_default();
                if here.last() != Some(&(i as u16)) {
                    here.push(i as u16);
                }
            });
        }
    }
    let mut founded: Vec<bool> = lows.iter().map(|y| *y <= ground + GROUND_SLACK).collect();
    let stands = |founded: &[bool], i: usize, piece: &[&Tri]| {
        let outline = bounds(piece.iter().copied());
        let mut on: Option<(Vec3, Vec3)> = None;
        let carries = |j: &u16| {
            let j = usize::from(*j);
            j != i && founded[j] && lows[j] < outline.0.y - LOWER
        };
        for t in piece.iter().filter(|t| !t.cap) {
            sampled(t, |p| {
                let near = |at| cells.get(&at).is_some_and(|c| c.iter().any(carries));
                if around_cell(cell(p)).any(near) {
                    let (lo, hi) = on.unwrap_or((p, p));
                    on = Some((lo.min(p), hi.max(p)));
                }
            });
        }
        on.is_some_and(|reach| steady(outline, reach))
    };
    // Which components stand at all: a trim that hangs under an eave carries no eave.
    let mut rising: Vec<usize> = (0..laid.len()).filter(|i| !founded[*i]).collect();
    rising.sort_by(|a, b| lows[*a].total_cmp(&lows[*b]));
    for i in rising {
        let whole: Vec<&Tri> = laid[i].levels.iter().flatten().collect();
        founded[i] = stands(&founded, i, &whole);
    }
    for (i, part) in laid.iter_mut().enumerate() {
        let mut under: BTreeSet<[i32; 3]> = BTreeSet::new();
        for k in 0..part.levels.len() - 1 {
            let mut kept = Vec::new();
            for mut piece in pieces_of(std::mem::take(&mut part.levels[k])) {
                let corners = || piece.iter().flat_map(|t| t.corners.iter());
                if bounds(&piece).0.y <= ground + GROUND_SLACK
                    || piece.iter().all(|t| t.inner || t.cap)
                    || corners().any(|v| under.contains(&spot(v)))
                    || stands(&founded, i, &piece.iter().collect::<Vec<_>>())
                {
                    kept.append(&mut piece);
                    continue;
                }
                // The rims of the cut between the two go.
                let key = |t: &Tri| {
                    let mut k = t.corners.map(|v| spot(&v));
                    k.sort_unstable();
                    k
                };
                if part.cut_at[k + 1].is_none() {
                    part.cut_at[k + 1] = Some(bounds(&part.levels[k + 1]).0.y);
                }
                let above = &mut part.levels[k + 1];
                let rims = |of: &[Tri]| -> BTreeSet<[[i32; 3]; 3]> {
                    of.iter().filter(|t| t.cap).map(key).collect()
                };
                let both: BTreeSet<_> = rims(&piece).intersection(&rims(above)).copied().collect();
                above.append(&mut piece);
                above.retain(|t| !t.cap || !both.contains(&key(t)));
            }
            if !kept.is_empty() {
                under = kept
                    .iter()
                    .flat_map(|t| t.corners.iter().map(spot))
                    .collect();
            }
            part.levels[k] = kept;
        }
        let l = part;
        let mut full = l.levels.iter().map(|t| !t.is_empty());
        l.cut_at.retain(|_| full.next().unwrap_or(false));
        l.levels.retain(|t| !t.is_empty());
    }
}

/// The parts of a component: each course over the one before.
fn into_raw(laid: Laid, raw: &mut Vec<Raw>) {
    let course = laid.levels.len() > 1;
    let mut under = None;
    for (tris, cut_at) in laid.levels.into_iter().zip(laid.cut_at) {
        raw.push(Raw {
            tris,
            cut_at,
            under,
            course,
            moving: false,
            cord: laid.cord,
        });
        under = course.then_some(raw.len() - 1);
    }
}

/// Where two parts touch.
#[derive(Clone, Copy)]
struct Touch {
    boxes: u32,
    /// The mean height.
    height: f32,
    lo: Vec3,
    hi: Vec3,
}

/// Which parts touch.
fn touches(raw: &[Raw]) -> BTreeMap<(usize, usize), Touch> {
    let mut boxes: HashMap<[i32; 3], Vec<u16>> = HashMap::new();
    for (i, part) in raw.iter().enumerate() {
        let id = i as u16;
        for t in &part.tris {
            sampled(t, |p| {
                let here = boxes.entry(cell(p)).or_default();
                if here.last() != Some(&id) {
                    here.push(id);
                }
            });
        }
    }
    // Whole box numbers: the sums do not depend on the map's order.
    let mut out: BTreeMap<(usize, usize), Touch> = BTreeMap::new();
    for (at, ids) in &boxes {
        for beside in around_cell(*at) {
            let Some(others) = boxes.get(&beside) else {
                continue;
            };
            let middle = Vec3::from_array([0, 1, 2].map(|k| (at[k] + beside[k]) as f32));
            for &a in ids {
                for &b in others.iter().filter(|b| a < **b) {
                    let e = out.entry((a.into(), b.into())).or_insert(Touch {
                        boxes: 0,
                        height: 0.0,
                        lo: middle,
                        hi: middle,
                    });
                    e.boxes += 1;
                    e.height += middle.y;
                    e.lo = e.lo.min(middle);
                    e.hi = e.hi.max(middle);
                }
            }
        }
    }
    let world = |sum: f32| (sum + 1.0) * 0.5 * CELL;
    for e in out.values_mut() {
        e.height = world(e.height / e.boxes.max(1) as f32);
        e.lo = Vec3::from_array(e.lo.to_array().map(world));
        e.hi = Vec3::from_array(e.hi.to_array().map(world));
    }
    out
}

/// The distance from a point to an axis-aligned box, zero inside it.
fn point_box_gap(p: Vec3, (lo, hi): (Vec3, Vec3)) -> f32 {
    let axis = |at: f32, lo: f32, hi: f32| (lo - at).max(at - hi).max(0.0);
    Vec3::new(
        axis(p.x, lo.x, hi.x),
        axis(p.y, lo.y, hi.y),
        axis(p.z, lo.z, hi.z),
    )
    .length()
}

/// How far the chip's sampled points are from another part's surface, or `None` once no nearer
/// than `than`. The boxes would not do: a slanted beam's holds much air. The chip's points are
/// sampled once per chip; a triangle whose box lies clearly past the best gap so far is skipped.
fn surface_gap(points: &[Vec3], other: &[Tri], than: f32) -> Option<f32> {
    let mut best = than;
    let tris: Vec<([Vec3; 3], (Vec3, Vec3))> = other
        .iter()
        .filter(|o| !o.cap)
        .map(|o| {
            let p = o.corners.map(|v| pos(&v));
            let corners = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
            (p, corners)
        })
        .collect();
    for &p in points {
        for ([a, b, c], corners) in &tris {
            if point_box_gap(p, *corners) > best + 1e-4 {
                continue;
            }
            let d = (p - closest_point(p, *a, *b, *c).0).length();
            if d < best {
                best = d;
            }
        }
    }
    (best < than).then_some(best)
}

/// Join the chips to the neighbour they touch most; one that touches a rope alone hangs on it and
/// comes with it; one that touches nothing comes with the part whose surface is nearest, ropes
/// included. Past [`MAX_PARTS`] then the small parts that touch each other, the closest pair first.
fn join_chips(mut raw: Vec<Raw>) -> Vec<Raw> {
    let touching = touches(&raw);
    let mut boxes: Vec<(Vec3, Vec3)> = raw.iter().map(|r| bounds(&r.tris)).collect();
    let sizes: Vec<f32> = boxes.iter().map(|(lo, hi)| (*hi - *lo).length()).collect();
    let mut order: Vec<usize> = (0..raw.len())
        .filter(|i| !raw[*i].course && sizes[*i] < CHIP)
        .collect();
    order.sort_by(|a, b| sizes[*a].total_cmp(&sizes[*b]).then(a.cmp(b)));
    let mut into: Vec<usize> = (0..raw.len()).collect();
    let mut count = raw.len();
    for i in order {
        // Only a larger part takes one in, so the chain of joins ends.
        let takes = |j: usize| {
            raw[j].moving == raw[i].moving && (raw[j].course || (sizes[j], j) > (sizes[i], i))
        };
        let touched = touching
            .iter()
            .filter_map(|((a, b), touch)| match (*a == i, *b == i) {
                (true, _) => Some((*b, touch.boxes)),
                (_, true) => Some((*a, touch.boxes)),
                _ => None,
            })
            .filter(|(j, _)| takes(*j))
            .max_by_key(|(j, n)| (!raw[*j].cord, *n, usize::MAX - j))
            .map(|(j, _)| j);
        let near = || {
            let mut points = Vec::new();
            for t in raw[i].tris.iter().filter(|t| !t.cap) {
                sampled(t, |p| points.push(p));
            }
            let mut found = None;
            let mut best = f32::MAX;
            for j in (0..raw.len()).filter(|j| *j != i && takes(*j)) {
                // The boxes' gap is never more than the surfaces'.
                if box_gap(boxes[i], boxes[j]) >= best {
                    continue;
                }
                if let Some(gap) = surface_gap(&points, &raw[j].tris, best) {
                    (found, best) = (Some(j), gap);
                }
            }
            found
        };
        if let Some(j) = touched.or_else(near) {
            into[i] = j;
            count -= 1;
        }
    }
    let root = |into: &[usize], mut i: usize| {
        while into[i] != i {
            i = into[i];
        }
        i
    };
    let around = |a: (Vec3, Vec3), b: (Vec3, Vec3)| (a.0.min(b.0), a.1.max(b.1));
    for i in 0..raw.len() {
        let r = root(&into, i);
        if r != i {
            boxes[r] = around(boxes[r], boxes[i]);
        }
    }
    while count > MAX_PARTS {
        let closest = touching
            .keys()
            .filter_map(|(a, b)| {
                let (a, b) = (root(&into, *a), root(&into, *b));
                let whole = |i: usize| raw[i].course || raw[i].moving || raw[i].cord;
                if a == b || whole(a) || whole(b) {
                    return None;
                }
                let (lo, hi) = around(boxes[a], boxes[b]);
                Some(((hi - lo).length(), a.min(b), a.max(b)))
            })
            .min_by(|p, q| p.0.total_cmp(&q.0).then((p.1, p.2).cmp(&(q.1, q.2))));
        let Some((_, a, b)) = closest.filter(|(size, ..)| *size <= GROUP) else {
            break;
        };
        into[b] = a;
        boxes[a] = around(boxes[a], boxes[b]);
        count -= 1;
    }
    for i in 0..raw.len() {
        let r = root(&into, i);
        if r != i {
            let moved = std::mem::take(&mut raw[i].tris);
            raw[r].tris.extend(moved);
        }
    }
    // Close the gaps; a course keeps the course under it (courses never join anything).
    let mut new_index = vec![usize::MAX; raw.len()];
    let mut n = 0;
    for (i, r) in raw.iter().enumerate() {
        if !r.tris.is_empty() {
            new_index[i] = n;
            n += 1;
        }
    }
    raw.retain(|r| !r.tris.is_empty());
    for r in &mut raw {
        r.under = r.under.map(|u| new_index[u]);
    }
    raw
}

/// The top of a surface over each box of the ground plan.
type Tops = HashMap<[i32; 2], f32>;

fn tops<'a>(tris: impl Iterator<Item = &'a Tri>) -> Tops {
    let mut out = Tops::new();
    for t in tris.filter(|t| !t.cap) {
        sampled(t, |p| {
            let at = cell(p);
            let top = out.entry([at[0], at[2]]).or_insert(f32::MIN);
            *top = top.max(p.y);
        });
    }
    out
}

/// What stands in or on a roof waits for it: `(the part, the roof's parts)`. A turret's foot or a
/// dormer's back lies under the tiles, so by its lowest point alone it would come with the walls
/// and hang there until the roof is laid round it. A roof here is a component over the ground
/// that covers most of its outline; what is in it is a smaller component over the ground that
/// touches it and stands out over it where the two overlap. Of one laid in courses only those
/// from the roof's edge up wait: a turret's lower storey stands on the wall.
fn on_roofs(
    raw: &[Raw],
    touching: &BTreeMap<(usize, usize), Touch>,
    ground: f32,
) -> Vec<(usize, Vec<usize>)> {
    // The components again: a course belongs to the one that starts under it.
    let foot = |mut i: usize| {
        while let Some(u) = raw[i].under {
            i = u;
        }
        i
    };
    let mut whole: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..raw.len() {
        whole.entry(foot(i)).or_default().push(i);
    }
    let surface = |of: &usize| whole[of].iter().flat_map(|i| raw[*i].tris.iter());
    let over_ground: BTreeMap<usize, (Vec3, Vec3)> = whole
        .keys()
        .map(|k| {
            let all = surface(k).flat_map(|t| t.corners.iter());
            let start = (Vec3::splat_max(), Vec3::splat_min());
            (
                *k,
                all.fold(start, |(lo, hi), v| (lo.min(pos(v)), hi.max(pos(v)))),
            )
        })
        .filter(|(_, (lo, _))| lo.y > ground + GROUND_SLACK)
        .collect();
    // Where two of them touch at the lowest.
    let mut pairs: BTreeMap<(usize, usize), f32> = BTreeMap::new();
    for ((a, b), touch) in touching {
        let (a, b) = (foot(*a), foot(*b));
        if a != b && over_ground.contains_key(&a) && over_ground.contains_key(&b) {
            for pair in [(a, b), (b, a)] {
                let low = pairs.entry(pair).or_insert(f32::MAX);
                *low = low.min(touch.height);
            }
        }
    }
    let mut tops_of: BTreeMap<usize, Tops> = BTreeMap::new();
    let area = |(lo, hi): (Vec3, Vec3)| (hi.x - lo.x) * (hi.z - lo.z);
    let mut out = Vec::new();
    for ((it, roof), low) in pairs {
        let roof_area = area(over_ground[&roof]);
        if roof_area < 1.5 || area(over_ground[&it]) > 0.6 * roof_area {
            continue;
        }
        for k in [it, roof] {
            tops_of.entry(k).or_insert_with(|| tops(surface(&k)));
        }
        let (mine, tiles) = (&tops_of[&it], &tops_of[&roof]);
        if (tiles.len() as f32) < 0.5 * roof_area / (CELL * CELL) {
            continue;
        }
        let shared = mine
            .iter()
            .filter_map(|(at, top)| Some((top, tiles.get(at)?)));
        let (n, over) = shared.fold((0, 0), |(n, over), (top, tile)| {
            (n + 1, over + usize::from(*top > tile + OUT))
        });
        if n < 4 || over * 2 < n {
            continue;
        }
        for &part in &whole[&it] {
            if !raw[part].course || bounds(&raw[part].tris).0.y >= low - 0.5 * COURSE {
                out.push((part, whole[&roof].clone()));
            }
        }
    }
    out
}

/// The distance between two boxes.
fn box_gap(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> f32 {
    let axis = |alo: f32, ahi: f32, blo: f32, bhi: f32| (blo - ahi).max(alo - bhi).max(0.0);
    Vec3::new(
        axis(a.0.x, a.1.x, b.0.x, b.1.x),
        axis(a.0.y, a.1.y, b.0.y, b.1.y),
        axis(a.0.z, a.1.z, b.0.z, b.1.z),
    )
    .length()
}

/// One part's place in the order.
struct Placed {
    raw: usize,
    carriers: Vec<usize>,
    grounded: bool,
    loose: bool,
}

/// Whether `a` stands on `b`, however many parts lie between.
fn rests_on(carriers: &[Vec<usize>], a: usize, b: usize) -> bool {
    let (mut open, mut below) = (vec![a], vec![false; carriers.len()]);
    while let Some(k) = open.pop() {
        for &c in &carriers[k] {
            if !std::mem::replace(&mut below[c], true) {
                open.push(c);
            }
        }
    }
    below[b]
}

/// The order: again and again the lowest part whose carriers all stand.
fn order(raw: &[Raw], skins: &[Skin]) -> Vec<Placed> {
    let n = raw.len();
    let boxes: Vec<(Vec3, Vec3)> = raw.iter().map(|r| bounds(&r.tris)).collect();
    let ground = boxes
        .iter()
        .map(|b| b.0.y)
        .fold(f32::MAX, f32::min)
        .max(0.0);
    // Where a part starts for the order.
    let foot: Vec<f32> = raw
        .iter()
        .zip(&boxes)
        .map(|(r, b)| r.cut_at.map_or(b.0.y, |y| y.max(b.0.y)))
        .collect();
    let mut near: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut carriers: Vec<Vec<usize>> = vec![Vec::new(); n];
    let touching = touches(raw);
    for (&(a, b), touch) in &touching {
        let height = touch.height;
        near[a].push(b);
        near[b].push(a);
        for (upper, lower) in [(a, b), (b, a)] {
            let (lo, hi) = (foot[upper], boxes[upper].1.y);
            // Carried where it is touched low down, by something that starts lower.
            // Of a beam and a course that start at one height the beam is first.
            let beam = raw[upper].course && !raw[lower].course && foot[lower] < lo + LOWER;
            if (foot[lower] < lo - LOWER || beam) && height <= lo + 0.45 * (hi - lo) + CELL {
                carriers[upper].push(lower);
            }
        }
    }
    for (i, r) in raw.iter().enumerate() {
        if let Some(u) = r.under {
            if !carriers[i].contains(&u) {
                carriers[i].push(u);
            }
        }
    }
    // What itself hangs (a sign under an eave) carries nothing: only a chain down to the ground
    // does.
    let mut rising: Vec<usize> = (0..n).collect();
    rising.sort_by(|a, b| foot[*a].total_cmp(&foot[*b]));
    let mut founded = vec![false; n];
    for &i in &rising {
        carriers[i].retain(|c| founded[*c]);
        founded[i] = boxes[i].0.y <= ground + GROUND_SLACK || !carriers[i].is_empty();
    }
    // What only ropes would carry and what touches something that stands without them waits for that.
    let mut firm = vec![false; n];
    for &i in &rising {
        let on = carriers[i].iter().any(|c| firm[*c]);
        firm[i] = !raw[i].cord && (boxes[i].0.y <= ground + GROUND_SLACK || on);
    }
    for i in 0..n {
        if !raw[i].cord && !firm[i] && near[i].iter().any(|j| firm[*j]) {
            carriers[i].retain(|c| !raw[*c].cord);
        }
    }
    // What touches its supports over too little of its length hangs, or leans on more than they:
    // it comes when all it touches is there (a hide on its rack, a bundle under a beam). From what
    // stands outwards, so a bundle on a string comes after the string.
    let touch = |i: usize, j: usize| touching.get(&(i.min(j), i.max(j)));
    let stands_on = |i: usize, on: &[usize]| {
        let start = (Vec3::splat_max(), Vec3::splat_min());
        let posts = on.iter().all(|c| !raw[*c].course && is_post(boxes[*c]));
        let on = on.iter().filter_map(|c| touch(i, *c));
        let reach = on.fold(start, |(lo, hi), t| (lo.min(t.lo), hi.max(t.hi)));
        // On posts alone it has to be balanced too; a post on a post stands as it did.
        steady(boxes[i], reach) && (!posts || is_post(boxes[i]) || balanced(boxes[i], reach))
    };
    let mut waits: Vec<usize> = (0..n)
        .filter(|&i| {
            boxes[i].0.y > ground + GROUND_SLACK
                && !raw[i].course
                && !raw[i].cord
                && !raw[i].moving
                && (carriers[i].is_empty() || !stands_on(i, &carriers[i]))
        })
        .collect();
    // It carries nothing that stands without it.
    for &i in &waits {
        for j in 0..n {
            let rest: Vec<usize> = carriers[j].iter().copied().filter(|c| *c != i).collect();
            let grounded = boxes[j].0.y <= ground + GROUND_SLACK;
            if rest.len() < carriers[j].len()
                && (grounded || raw[j].under.is_some() || !rest.is_empty() && stands_on(j, &rest))
            {
                carriers[j] = rest;
            }
        }
    }
    while !waits.is_empty() {
        let (now, later): (Vec<usize>, Vec<usize>) = waits
            .iter()
            .partition(|&&i| founded[i] || near[i].iter().any(|j| founded[*j]));
        if now.is_empty() {
            break;
        }
        let was = founded.clone();
        for i in now {
            for &j in &near[i] {
                if was[j]
                    && !raw[j].cord
                    && !raw[j].moving
                    && !carriers[i].contains(&j)
                    && !rests_on(&carriers, j, i)
                {
                    carriers[i].push(j);
                }
            }
            founded[i] = true;
        }
        waits = later;
    }
    // A rope hangs: it carries nothing that stands on something else, and it comes when all it
    // is tied to is there.
    for i in (0..n).filter(|i| raw[*i].cord) {
        for j in 0..n {
            let stays = |c: &usize| *c != i;
            let grounded = boxes[j].0.y <= ground + GROUND_SLACK;
            if grounded || carriers[j].iter().any(stays) {
                carriers[j].retain(stays);
            }
        }
    }
    for i in (0..n).filter(|i| raw[*i].cord) {
        for &j in &near[i] {
            if founded[j]
                && !raw[j].cord
                && !raw[j].moving
                && !carriers[i].contains(&j)
                && !rests_on(&carriers, j, i)
            {
                carriers[i].push(j);
            }
        }
    }
    // A hide or a cloth that hangs down to the ground hangs all the same: it waits for the bar at
    // its top, and the bar does not lie on it.
    let cloth =
        |i: usize| !raw[i].course && !raw[i].cord && !raw[i].moving && holed(&raw[i].tris, skins);
    // A post over the ground stands on the floor at its foot, not on the wall it brushes.
    for i in 0..n {
        let (lo, hi) = boxes[i];
        let hangs = lo.y <= ground + GROUND_SLACK && hi.y - lo.y > FLAT && cloth(i);
        let stood = lo.y > ground + GROUND_SLACK
            && !raw[i].course
            && !raw[i].cord
            && !raw[i].moving
            && is_post(boxes[i]);
        if !hangs && !stood {
            continue;
        }
        for &j in &near[i] {
            let Some(at) = touch(i, j).map(|t| t.height) else {
                continue;
            };
            let holds = if hangs {
                is_bar(boxes[j]) && at >= lo.y + CLOTH_TOP * (hi.y - lo.y)
            } else {
                is_floor(boxes[j]) && at <= lo.y + 2.0 * CELL && boxes[j].0.y <= lo.y + CELL
            };
            if !holds || !founded[j] || raw[j].cord || raw[j].moving || raw[j].course {
                continue;
            }
            let rest: Vec<usize> = carriers[j].iter().copied().filter(|c| *c != i).collect();
            if !rest.is_empty() && stands_on(j, &rest) {
                carriers[j] = rest;
            }
            if !carriers[i].contains(&j) && !rests_on(&carriers, j, i) {
                carriers[i].push(j);
            }
        }
    }
    // What stands in or on a roof waits for it, and the roof does not wait for that.
    for (i, roof) in on_roofs(raw, &touching, ground) {
        for r in roof.into_iter().filter(|r| founded[*r]) {
            carriers[r].retain(|c| *c != i);
            // Not where the roof stands on it in the end: then the data has the last word.
            if !rests_on(&carriers, r, i) && !carriers[i].contains(&r) {
                carriers[i].push(r);
            }
        }
    }
    let mut stands = vec![false; n];
    let mut out: Vec<Placed> = Vec::with_capacity(n);
    // Low first; of two at one height the one whose middle is lower.
    let rank = |i: usize| foot[i] + 0.35 * (boxes[i].1.y - foot[i]);
    let lowest = |of: &mut dyn Iterator<Item = usize>| {
        of.min_by(|a, b| rank(*a).total_cmp(&rank(*b)).then(a.cmp(b)))
    };
    while out.len() < n {
        // The moving parts come when the still ones stand.
        let still = (0..n).any(|i| !stands[i] && !raw[i].moving);
        let waits = |i: usize| stands[i] || (still && raw[i].moving);
        let grounded = |i: usize| boxes[i].0.y <= ground + GROUND_SLACK;
        let ready = lowest(&mut (0..n).filter(|&i| {
            !waits(i)
                && carriers[i].iter().all(|&c| stands[c])
                && (grounded(i) || !carriers[i].is_empty())
        }));
        // Else a part that hangs on what stands (a sign under a beam), else one the data leaves
        // in the air: it comes after the part nearest to it.
        let hanging = || {
            lowest(&mut (0..n).filter(|&i| {
                !waits(i)
                    && carriers[i].iter().all(|&c| stands[c])
                    && near[i].iter().any(|&j| stands[j])
            }))
        };
        let (i, on, loose) = if let Some(i) = ready {
            (i, std::mem::take(&mut carriers[i]), false)
        } else if let Some(i) = hanging() {
            let on = near[i].iter().copied().filter(|&j| stands[j]).collect();
            (i, on, false)
        } else {
            let Some(i) = lowest(
                &mut (0..n).filter(|&i| !waits(i) && carriers[i].iter().all(|&c| stands[c])),
            )
            // Something still that lies on a moving part: it does not wait for it.
            .or_else(|| lowest(&mut (0..n).filter(|&i| !waits(i)))) else {
                break;
            };
            carriers[i].retain(|&c| stands[c]);
            if !carriers[i].is_empty() {
                stands[i] = true;
                out.push(Placed {
                    raw: i,
                    carriers: std::mem::take(&mut carriers[i]),
                    grounded: grounded(i),
                    loose: false,
                });
                continue;
            }
            let on = (0..n).filter(|&j| stands[j]).min_by(|a, b| {
                box_gap(boxes[i], boxes[*a])
                    .total_cmp(&box_gap(boxes[i], boxes[*b]))
                    .then(a.cmp(b))
            });
            (i, on.into_iter().collect(), true)
        };
        stands[i] = true;
        out.push(Placed {
            raw: i,
            carriers: on,
            grounded: grounded(i),
            loose,
        });
    }
    out
}

/// The axis a part grows along: a wall and a post grow up, a beam, a plank and a floor along their
/// longer side.
fn growth_axis(size: Vec3, course: bool) -> usize {
    if course || size.y >= 0.3 * size.x.max(size.z) {
        1
    } else if size.x >= size.z {
        0
    } else {
        2
    }
}

/// Cut a part's triangles into layers across `axis`. The surface stays what it is.
fn layered(tris: &[Tri], axis: usize, lo: f32, hi: f32) -> Vec<Tri> {
    let n = (((hi - lo) / LAYER).ceil() as usize).clamp(1, MAX_LAYERS);
    let turn = |mut tri: Tri| {
        for v in &mut tri.corners {
            v.position.swap(1, axis);
        }
        tri
    };
    let mut rest: Vec<Tri> = tris.iter().map(|t| turn(*t)).collect();
    let mut out = Vec::new();
    for k in 1..n {
        let (below, above, _) = cut(rest, lo + (hi - lo) * k as f32 / n as f32);
        out.extend(below);
        rest = above;
    }
    out.extend(rest);
    out.into_iter().map(turn).collect()
}

/// When each part grows, `(from, whole)` in shares of the work: a bigger part takes longer, the
/// next one starts while the last still grows unless it stands on it, and there is no share of the
/// work in which nothing grows.
fn times(raw: &[Raw], order: &[Placed], place: &[u16]) -> Vec<(f32, f32)> {
    let sizes: Vec<f32> = order
        .iter()
        .map(|p| area(&raw[p.raw].tris).sqrt())
        .collect();
    let mean = (sizes.iter().sum::<f32>() / sizes.len() as f32).max(1e-6);
    let sizes: Vec<f32> = sizes.iter().map(|s| (s / mean).clamp(0.35, 4.0)).collect();
    let total: f32 = sizes.iter().sum();
    let mut out: Vec<(f32, f32)> = Vec::with_capacity(order.len());
    let mut done = 0.0;
    for (k, (p, size)) in order.iter().zip(&sizes).enumerate() {
        let (before, last) = out.last().copied().unwrap_or((0.0, 0.0));
        done += size;
        let whole = if k + 1 == order.len() {
            1.0
        } else {
            done / total
        };
        let carried = p
            .carriers
            .iter()
            .map(|c| out[usize::from(place[*c])].1)
            .fold(before, f32::max);
        out.push(((last - OVERLAP * (whole - last)).max(carried), whole));
    }
    out
}

/// The build plan of a body mesh. `skins` is per submesh, `moving` per vertex whether the body's own animation moves it (empty: none does).
/// `None` when the mesh draws nothing.
pub fn plan(mesh: &Mesh, skins: &[Skin], moving: &[bool]) -> Option<BuildPlan> {
    let (lo, hi) = mesh.bounds()?;
    if mesh.indices.is_empty() || mesh.submeshes.is_empty() {
        return None;
    }
    // The components.
    let welded = weld_mesh(mesh);
    let mut sets = UnionFind::new(mesh.vertices.len());
    for t in &welded.canonical {
        sets.union(t[0], t[1]);
        sets.union(t[1], t[2]);
    }
    let mut groups: BTreeMap<u32, Vec<Tri>> = BTreeMap::new();
    let mut movers: BTreeSet<u32> = BTreeSet::new();
    let mut n = 0;
    for (s, sm) in mesh.submeshes.iter().enumerate() {
        let end = (sm.first_index + sm.index_count).min(mesh.indices.len());
        for t in mesh.indices.get(sm.first_index..end)?.as_chunks::<3>().0 {
            let corners = [t[0], t[1], t[2]].map(|i| mesh.vertices[i as usize]);
            let root = sets.find(welded.canonical[n][0]);
            n += 1;
            if t.iter().any(|i| moving.get(*i as usize) == Some(&true)) {
                movers.insert(root);
            }
            groups.entry(root).or_default().push(Tri {
                submesh: s,
                corners,
                cap: false,
                inner: false,
            });
        }
    }
    // Courses, chips, order.
    let step = course_height(hi.y - lo.y.max(0.0));
    let ground = lo.y.max(0.0);
    let mut raw = Vec::new();
    let mut coursed = 0;
    let (movers, still): (Vec<_>, Vec<_>) = groups
        .into_iter()
        .partition(|(root, _)| movers.contains(root));
    let still = enclose(still.into_iter().map(|(_, g)| g).collect());
    // A sheer cloth reaching the ground stays whole when a bar touches its upper third: that
    // must be known before the cut, or no cloth reaches the rule of the order.
    let boxes: Vec<(Vec3, Vec3)> = still.iter().map(bounds).collect();
    let sheer: Vec<bool> = still.iter().map(|t| holed(t, skins)).collect();
    let bars: Vec<bool> = boxes.iter().map(|b| is_bar(*b)).collect();
    let bar_hang: Vec<bool> = if sheer.iter().any(|h| *h) && bars.iter().any(|b| *b) {
        let whole: Vec<Raw> = still
            .iter()
            .map(|tris| Raw {
                tris: tris.clone(),
                cut_at: None,
                under: None,
                course: false,
                moving: false,
                cord: false,
            })
            .collect();
        let touching = touches(&whole);
        boxes
            .iter()
            .enumerate()
            .map(|(i, &(lo, hi))| {
                sheer[i]
                    && bars.iter().enumerate().any(|(j, bar)| {
                        *bar && i != j
                            && touching
                                .get(&(i.min(j), i.max(j)))
                                .is_some_and(|t| t.height >= lo.y + CLOTH_TOP * (hi.y - lo.y))
                    })
            })
            .collect()
    } else {
        vec![false; still.len()]
    };
    let mut laid: Vec<Laid> = still
        .into_iter()
        .zip(bar_hang)
        .map(|(tris, bar_hang)| courses(tris, step, ground, skins, bar_hang))
        .collect();
    settle(&mut laid, ground);
    for l in laid {
        coursed += usize::from(l.levels.len() > 1);
        into_raw(l, &mut raw);
    }
    raw.extend(movers.into_iter().map(|(_, tris)| Raw {
        tris,
        cut_at: None,
        under: None,
        course: false,
        moving: true,
        cord: false,
    }));
    let raw = join_chips(raw);
    if raw.is_empty() || raw.len() >= usize::from(GUARD_PIECE) {
        return None;
    }
    let order = order(&raw, skins);
    let mut place = vec![0u16; raw.len()];
    for (k, p) in order.iter().enumerate() {
        place[p.raw] = k as u16;
    }

    // The mesh: each part its own run of vertices, the triangles grouped by submesh.
    let mut parts = Vec::with_capacity(order.len());
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut by_submesh: Vec<[Vec<u32>; 3]> = vec![Default::default(); mesh.submeshes.len()];
    let times = times(&raw, &order, &place);
    for (k, p) in order.iter().enumerate() {
        let part = &raw[p.raw];
        let (lo, hi) = bounds(&part.tris);
        let axis = growth_axis(hi - lo, part.course);
        let (low, high) = (lo.to_array()[axis], hi.to_array()[axis]);
        // From the end that lies nearer to what carries it.
        let reversed = axis != 1 && !p.carriers.is_empty() && {
            let sum: f32 = p
                .carriers
                .iter()
                .map(|c| {
                    let (a, b) = bounds(&raw[*c].tris);
                    (a.to_array()[axis] + b.to_array()[axis]).mul_add(0.5, 0.0)
                })
                .sum();
            sum / p.carriers.len() as f32 > (low + high) * 0.5
        };
        let first_vertex = vertices.len();
        let mut seen: HashMap<[u32; 8], u32> = HashMap::new();
        let mut index = |vertices: &mut Vec<Vertex>, v: &Vertex| {
            let bits = bytemuck::cast::<Vertex, [u32; 8]>(*v);
            *seen.entry(bits).or_insert_with(|| {
                vertices.push(*v);
                vertices.len() as u32 - 1
            })
        };
        for t in &layered(&part.tris, axis, low, high) {
            let run = if t.cap { 2 } else { 0 };
            for v in &t.corners {
                let i = index(&mut vertices, v);
                by_submesh[t.submesh][run].push(i);
            }
            if !t.cap && skins.get(t.submesh).is_some_and(|s| s.culled) {
                let [a, b, c] = t.corners;
                for v in [a, c, b] {
                    let inside = Vertex {
                        normal: [-v.normal[0], -v.normal[1], -v.normal[2]],
                        ..v
                    };
                    let i = index(&mut vertices, &inside);
                    by_submesh[t.submesh][1].push(i);
                }
            }
        }
        parts.push(Part {
            first_vertex,
            vertex_count: vertices.len() - first_vertex,
            lo,
            hi,
            carriers: p.carriers.iter().map(|c| place[*c]).collect(),
            grounded: p.grounded,
            loose: p.loose,
            from: times[k].0,
            at: times[k].1,
            axis,
            reversed,
        });
    }
    for i in 0..8 {
        let pick = |bit: usize, a: f32, b: f32| if i & bit == 0 { a } else { b };
        vertices.push(Vertex {
            position: [
                pick(1, lo.x, hi.x),
                pick(2, lo.y, hi.y),
                pick(4, lo.z, hi.z),
            ],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0, 0.0],
        });
    }
    let mut indices = Vec::new();
    let mut submeshes = Vec::new();
    let mut counts = [0usize; 3];
    let surface_indices = by_submesh.iter().map(|runs| runs[0].len()).collect();
    for (s, runs) in by_submesh.iter().enumerate() {
        let first_index = indices.len();
        for (run, n) in runs.iter().zip(&mut counts) {
            indices.extend_from_slice(run);
            *n += run.len() / 3;
        }
        submeshes.push(SubMeshRange {
            first_index,
            index_count: indices.len() - first_index,
            material: s,
        });
    }
    let [surface_triangles, inside_triangles, cap_triangles] = counts;
    Some(BuildPlan {
        parts,
        vertices,
        indices,
        submeshes,
        surface_triangles,
        surface_indices,
        inside_triangles,
        cap_triangles,
        coursed,
    })
}

impl BuildPlan {
    /// How many parts are whole at this share of the work: the first so many of
    /// [`BuildPlan::parts`]. All of them when the work is done.
    pub fn standing(&self, progress: f32) -> usize {
        if progress >= 1.0 {
            return self.parts.len();
        }
        self.parts.partition_point(|p| p.at <= progress)
    }

    /// How many parts are whole or growing at this share of the work.
    pub fn begun(&self, progress: f32) -> usize {
        self.parts.partition_point(|p| p.from < progress)
    }

    /// How many of a submesh's indices, from its first on, draw the body's own surface (the rest
    /// are its inside and the caps).
    pub fn surface_of(&self, submesh: usize) -> usize {
        self.surface_indices.get(submesh).copied().unwrap_or(0)
    }

    /// The same parts as the collapse's table, for a site that is destroyed half built.
    pub fn debris(&self) -> TemplatePieces {
        let mut vertex_piece = vec![GUARD_PIECE; self.vertices.len()];
        let (mut piece_centroids, mut piece_corners) = (Vec::new(), Vec::new());
        for (i, p) in self.parts.iter().enumerate() {
            let range = p.first_vertex..p.first_vertex + p.vertex_count;
            for v in &mut vertex_piece[range] {
                *v = i as u16;
            }
            let half = (p.hi - p.lo).scale(0.5);
            piece_centroids.push(p.lo + half);
            piece_corners.push(std::array::from_fn(|k| {
                let sign = |bit: usize| if k & bit == 0 { -1.0 } else { 1.0 };
                Vec3::new(half.x * sign(1), half.y * sign(2), half.z * sign(4))
            }));
        }
        TemplatePieces {
            vertices: self.vertices.clone(),
            vertex_piece,
            piece_centroids,
            piece_corners,
            indices: self.indices.clone(),
            submeshes: self.submeshes.clone(),
            cap_triangles: self.cap_triangles,
            cuts: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn area(tri: &Tri) -> f32 {
        let [a, b, c] = tri.corners;
        (pos(&b) - pos(&a)).cross(pos(&c) - pos(&a)).length() * 0.5
    }

    /// A box shell of quads, winding outward, with or without a floor.
    fn shell(mesh: &mut Mesh, lo: [f32; 3], hi: [f32; 3], floor: bool) {
        let first_index = mesh.indices.len();
        let mut quad = |p: [[f32; 3]; 4], normal: [f32; 3]| {
            let base = mesh.vertices.len() as u32;
            for position in p {
                mesh.vertices.push(Vertex {
                    position,
                    normal,
                    uv: [position[0] * 0.1, position[1] * 0.1],
                });
            }
            for t in [[0, 1, 2], [0, 2, 3]] {
                let tri = facing(Tri {
                    submesh: 0,
                    corners: t.map(|i: usize| mesh.vertices[base as usize + i]),
                    cap: false,
                    inner: false,
                });
                for c in tri.corners {
                    let i = (0..4)
                        .find(|i| mesh.vertices[base as usize + i] == c)
                        .unwrap();
                    mesh.indices.push(base + i as u32);
                }
            }
        };
        let [x0, y0, z0] = lo;
        let [x1, y1, z1] = hi;
        quad(
            [[x0, y0, z0], [x1, y0, z0], [x1, y1, z0], [x0, y1, z0]],
            [0.0, 0.0, -1.0],
        );
        quad(
            [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
            [0.0, 0.0, 1.0],
        );
        quad(
            [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]],
            [-1.0, 0.0, 0.0],
        );
        quad(
            [[x1, y0, z0], [x1, y0, z1], [x1, y1, z1], [x1, y1, z0]],
            [1.0, 0.0, 0.0],
        );
        for (y, up) in [(y1, 1.0), (y0, -1.0)] {
            if up < 0.0 && !floor {
                break;
            }
            quad(
                [[x0, y, z0], [x1, y, z0], [x1, y, z1], [x0, y, z1]],
                [0.0, up, 0.0],
            );
        }
        mesh.submeshes.push(SubMeshRange {
            first_index,
            index_count: mesh.indices.len() - first_index,
            material: mesh.submeshes.len(),
        });
    }

    /// A tower of 4 x 8 x 4, a slab lying on it, a sign hanging under the slab's edge, and a well
    /// beside them.
    fn culled(culled: bool) -> Skin {
        Skin {
            culled,
            sheer: false,
        }
    }

    fn bare() -> Mesh {
        Mesh {
            name: "hamlet".into(),
            vertices: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            skin: None,
        }
    }

    fn hamlet() -> Mesh {
        let mut mesh = bare();
        shell(&mut mesh, [0.0, 0.0, 0.0], [4.0, 8.0, 4.0], false);
        shell(&mut mesh, [-1.5, 8.05, -1.5], [5.5, 9.0, 5.5], true);
        shell(&mut mesh, [-1.4, 7.0, -1.4], [-0.6, 8.0, -0.6], false);
        shell(&mut mesh, [9.0, 0.0, 0.0], [10.0, 1.0, 1.0], false);
        mesh
    }

    fn surface_area(vertices: &[Vertex], indices: &[u32]) -> f32 {
        indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                area(&Tri {
                    submesh: 0,
                    corners: [0, 1, 2].map(|k| vertices[t[k] as usize]),
                    cap: false,
                    inner: false,
                })
            })
            .sum()
    }

    #[test]
    fn the_parts_are_the_whole_surface_once() {
        let mesh = hamlet();
        let plan = plan(&mesh, &[true, false, true, true].map(culled), &[]).unwrap();
        let mut surface = 0.0;
        for (sm, source) in plan.submeshes.iter().zip(&mesh.submeshes) {
            let range = |s: &SubMeshRange| s.first_index..s.first_index + s.index_count;
            // The surface run comes first; the inside copies and the caps face other ways.
            let want = surface_area(&mesh.vertices, &mesh.indices[range(source)]);
            let run = sm.first_index..sm.first_index + plan.surface_of(sm.material);
            let got = surface_area(&plan.vertices, &plan.indices[run]);
            assert!((got - want).abs() < 1e-2, "{got} of {want}");
            surface += got;
        }
        let whole = surface_area(&mesh.vertices, &mesh.indices);
        assert!((surface - whole).abs() < 1e-1);
        assert!(plan.coursed >= 1, "the tower is laid in courses");
        assert!(plan.cap_triangles > 0);
        assert!(plan.inside_triangles > 0);
    }

    /// A cut course wears a rim along its whole outline, on its top and on its bottom, inside it.
    #[test]
    fn a_course_wears_a_rim_round_its_whole_section() {
        let mut mesh = hamlet();
        mesh.submeshes.truncate(1);
        let plan = plan(&mesh, &[culled(true)], &[]).unwrap();
        let of_caps = &plan.indices[plan.indices.len() - plan.cap_triangles * 3..];
        let cuts = plan.parts.len() - 1;
        let want = 2.0 * cuts as f32 * 16.0 * WALL;
        let got = surface_area(&plan.vertices, of_caps);
        assert!((got - want).abs() < 0.1, "{got} of {want}");
        for i in of_caps {
            let p = plan.vertices[*i as usize].position;
            assert!((-1e-3..=4.001).contains(&p[0]) && (-1e-3..=4.001).contains(&p[2]));
        }
    }

    #[test]
    fn nothing_comes_before_what_carries_it() {
        let plan = plan(&hamlet(), &[], &[]).unwrap();
        for (i, p) in plan.parts.iter().enumerate() {
            assert!(p.grounded || !p.carriers.is_empty(), "part {i} floats");
            assert!(p.carriers.iter().all(|c| usize::from(*c) < i), "part {i}");
            assert!(!p.loose);
        }
        // The slab lies on the last course; the sign hangs on it and comes after it.
        let slab = plan.parts.iter().position(|p| p.hi.x > 5.0 && p.lo.x < 0.0);
        let sign = plan.parts.iter().position(|p| p.hi.x < 0.0);
        assert!(slab.unwrap() < sign.unwrap());
    }

    #[test]
    fn something_grows_at_every_share_of_the_work_and_a_big_part_takes_longer() {
        let plan = plan(&hamlet(), &[], &[]).unwrap();
        assert_eq!(plan.standing(0.0), 0, "the scaffold stands alone first");
        assert_eq!(plan.begun(0.0), 0);
        assert_eq!(plan.standing(1.0), plan.parts.len());
        assert!(plan.parts[0].from <= 0.0);
        for w in plan.parts.windows(2) {
            assert!(w[1].from <= w[0].at, "a gap");
            assert!(w[1].from >= w[0].from && w[1].at > w[0].at);
        }
        for p in &plan.parts {
            for c in &p.carriers {
                assert!(
                    plan.parts[usize::from(*c)].at <= p.from,
                    "before its carrier"
                );
            }
        }
        let size = |p: &Part| (p.hi - p.lo).length();
        let took = |k: usize| plan.parts[k].at - if k == 0 { 0.0 } else { plan.parts[k - 1].at };
        let by = |a: &usize, b: &usize| size(&plan.parts[*a]).total_cmp(&size(&plan.parts[*b]));
        let (small, big) = (
            (0..plan.parts.len()).min_by(by).unwrap(),
            (0..plan.parts.len()).max_by(by).unwrap(),
        );
        assert!(took(big) > took(small));
    }

    #[test]
    fn a_rope_comes_after_what_it_hangs_from() {
        let mut mesh = bare();
        // Two posts, a beam across them, a rope from the beam to the ground.
        shell(&mut mesh, [0.0, 0.0, 0.0], [0.3, 3.0, 0.3], false);
        shell(&mut mesh, [3.0, 0.0, 0.0], [3.3, 3.0, 0.3], false);
        shell(&mut mesh, [-0.1, 3.01, -0.1], [3.4, 3.3, 0.4], false);
        shell(&mut mesh, [1.5, 0.0, 0.1], [1.55, 3.0, 0.15], false);
        let plan = plan(&mesh, &[], &[]).unwrap();
        let widths: Vec<f32> = plan.parts.iter().map(|p| p.hi.x - p.lo.x).collect();
        let beam = widths.iter().rposition(|w| *w > 3.0).unwrap();
        let posts = widths.iter().rposition(|w| (0.2..0.4).contains(w)).unwrap();
        let rope = widths.iter().position(|w| *w < 0.1).unwrap();
        assert!(posts < beam && beam < rope, "{widths:?}");
    }

    /// Two posts, a hide between them that touches one low down, the bar it hangs from, a bundle
    /// under the bar's middle: the hide and the bundle come after the bar.
    #[test]
    fn what_hangs_comes_after_what_it_hangs_from() {
        let mut mesh = bare();
        shell(&mut mesh, [0.0, 0.0, 0.0], [0.3, 3.0, 0.3], false);
        shell(&mut mesh, [6.0, 0.0, 0.0], [6.3, 3.0, 0.3], false);
        shell(&mut mesh, [-0.1, 3.01, -0.1], [6.4, 3.3, 0.4], false);
        shell(&mut mesh, [0.31, 0.6, 0.1], [2.9, 3.0, 0.2], false);
        shell(&mut mesh, [4.0, 2.2, 0.0], [4.6, 3.0, 0.4], false);
        let plan = plan(&mesh, &[], &[]).unwrap();
        let place = |x: f32, y: f32| {
            let mut found = plan.parts.iter();
            let at = |p: &Part| (p.lo.x - x).abs() < 0.02 && p.hi.y > y;
            found.position(at).unwrap()
        };
        assert!(place(-0.1, 3.2) < place(0.31, 2.9));
        assert!(place(-0.1, 3.2) < place(4.0, 2.9));
    }

    /// A line between two posts with a ham on it, a stone under the ham: the ham touches the line
    /// alone and comes with it, not with the stone that is nearer than the posts.
    #[test]
    fn a_small_piece_on_a_rope_comes_with_the_rope() {
        let mut mesh = bare();
        shell(&mut mesh, [0.0, 0.0, 0.0], [0.3, 3.0, 0.3], false);
        shell(&mut mesh, [4.0, 0.0, 0.0], [4.3, 3.0, 0.3], false);
        shell(&mut mesh, [0.3, 2.5, 0.1], [4.0, 2.53, 0.13], false);
        shell(&mut mesh, [2.0, 2.05, 0.0], [2.2, 2.47, 0.2], false);
        shell(&mut mesh, [2.0, 0.0, 0.0], [2.9, 1.0, 0.9], false);
        let plan = plan(&mesh, &[], &[]).unwrap();
        assert_eq!(plan.parts.len(), 4);
        let line = plan.parts.last().unwrap();
        assert!(line.hi.x - line.lo.x > 3.0 && line.lo.y < 2.1, "{line:?}");
        assert!(plan.parts.iter().any(|p| (p.hi.y - 1.0).abs() < 0.01));
    }

    /// A slanted pole on the ground, a bar on a block, and a cap in the air before the bar's end.
    /// The cap lies inside the pole's box, but the bar's surface is nearer: it comes with the bar.
    #[test]
    fn a_small_piece_in_the_air_comes_with_the_nearest_surface() {
        let mut mesh = bare();
        shell(&mut mesh, [0.0, 0.0, 0.0], [0.2, 1.6, 0.2], false);
        for v in &mut mesh.vertices {
            v.position[0] += 2.0 * v.position[1];
        }
        shell(&mut mesh, [4.5, 0.0, 0.0], [5.0, 0.44, 0.6], false);
        shell(&mut mesh, [3.7, 0.45, 0.0], [6.0, 0.6, 0.2], true);
        shell(&mut mesh, [3.0, 0.4, 0.0], [3.2, 0.6, 0.2], true);
        let plan = plan(&mesh, &[], &[]).unwrap();
        assert_eq!(plan.parts.len(), 3);
        let bar = plan.parts.iter().find(|p| p.hi.x > 5.9).unwrap();
        assert!((bar.lo.x - 3.0).abs() < 0.01, "{bar:?}");
    }

    /// A small moving part in the air still comes after everything that stands still.
    #[test]
    fn a_small_moving_part_stays_last() {
        let mut mesh = hamlet();
        let still = mesh.vertices.len();
        shell(&mut mesh, [9.2, 3.0, 0.2], [9.5, 3.3, 0.5], true);
        let moving: Vec<bool> = (0..mesh.vertices.len()).map(|i| i >= still).collect();
        let plan = plan(&mesh, &[], &moving).unwrap();
        let last = plan.parts.last().unwrap();
        assert!(
            (last.lo.y - 3.0).abs() < 0.01 && last.hi.y < 3.4,
            "{last:?}"
        );
    }

    /// The place in the order of the part whose box starts at `lo`.
    fn place_of(plan: &BuildPlan, lo: [f32; 3]) -> usize {
        let at = |p: &Part| (p.lo - Vec3::from_array(lo)).length() < 0.03;
        plan.parts.iter().position(at).expect("a part starts there")
    }

    /// A roof leaf that reaches from the head of one post to a hood comes after the hood; a flat
    /// roof on four posts does not wait for what else touches it (kinds 56, 68 and 96).
    #[test]
    fn a_leaf_on_one_post_waits_for_the_hood_it_leans_on() {
        let mut mesh = bare();
        // The post, the leaf from its head to the hood, the hood on its pillar.
        shell(&mut mesh, [0.0, 0.0, 0.0], [0.2, 2.0, 0.2], false);
        shell(&mut mesh, [-0.1, 2.01, -0.3], [2.0, 2.2, 0.5], false);
        shell(&mut mesh, [2.05, 0.0, -0.5], [3.4, 1.6, 0.8], false);
        shell(&mut mesh, [2.01, 1.9, -0.6], [3.5, 3.4, 0.9], false);
        shell(&mut mesh, [2.6, 1.55, 0.0], [2.9, 2.0, 0.3], false);
        let leaning = plan(&mesh, &[], &[]).unwrap();
        let leaf = place_of(&leaning, [-0.1, 2.01, -0.3]);
        assert!(place_of(&leaning, [2.01, 1.9, -0.6]) < leaf);

        let mut mesh = bare();
        for (x, z) in [(0.0, 0.0), (2.0, 0.0), (0.0, 2.0), (2.0, 2.0)] {
            shell(&mut mesh, [x, 0.0, z], [x + 0.2, 2.0, z + 0.2], false);
        }
        shell(&mut mesh, [-0.1, 2.01, -0.1], [2.3, 2.2, 2.3], false);
        // A vane on the roof's edge, higher up.
        shell(&mut mesh, [2.2, 2.21, 1.0], [2.4, 3.6, 1.2], false);
        let steady = plan(&mesh, &[], &[]).unwrap();
        assert!(place_of(&steady, [-0.1, 2.01, -0.1]) < place_of(&steady, [2.2, 2.21, 1.0]));
    }

    /// A hide that reaches down to the ground comes after the bar it hangs from (kind 9), a solid
    /// panel in its place before the bar.
    #[test]
    fn a_hide_that_reaches_the_ground_comes_after_its_bar() {
        let mut mesh = bare();
        shell(&mut mesh, [0.0, 0.0, 0.0], [0.2, 2.0, 0.2], false);
        shell(&mut mesh, [3.0, 0.0, 0.0], [3.2, 2.0, 0.2], false);
        shell(&mut mesh, [-0.1, 2.01, 0.0], [3.3, 2.2, 0.2], false);
        shell(&mut mesh, [0.8, 0.1, 0.05], [2.2, 2.0, 0.12], false);
        let order = |sheer: bool| {
            let mut skins = vec![Skin::default(); 4];
            skins[3].sheer = sheer;
            let plan = plan(&mesh, &skins, &[]).unwrap();
            let hide = place_of(&plan, [0.8, 0.1, 0.05]);
            hide > place_of(&plan, [-0.1, 2.01, 0.0])
        };
        assert!(order(true), "the hide before its bar");
        assert!(!order(false), "a panel is no hide");
    }

    /// A pole that stands on an upper floor comes after the floor, not with the wall it brushes
    /// (kind 12's crane).
    #[test]
    fn a_pole_on_a_floor_comes_after_the_floor() {
        let mut mesh = bare();
        // Two walls, the floor across them, the pole on the floor beside the taller wall.
        shell(&mut mesh, [0.0, 0.0, 0.0], [0.3, 1.6, 3.0], false);
        shell(&mut mesh, [3.0, 0.0, 0.0], [3.3, 1.2, 3.0], false);
        shell(&mut mesh, [0.0, 1.22, 0.0], [3.3, 1.4, 3.0], false);
        shell(&mut mesh, [0.35, 1.2, 1.4], [0.55, 3.4, 1.6], false);
        let plan = plan(&mesh, &[], &[]).unwrap();
        let floor = place_of(&plan, [0.0, 1.22, 0.0]);
        assert!(floor < place_of(&plan, [0.35, 1.2, 1.4]));
    }

    /// A tusk's tip that bends down under its root comes with the course that joins them, not
    /// before it.
    #[test]
    fn a_tip_that_hangs_comes_with_the_course_that_holds_it() {
        let plan = plan(&hook(), &[], &[]).unwrap();
        assert!(plan.coursed == 1 && plan.parts.len() > 3);
        let (last, rest) = plan.parts.split_last().unwrap();
        assert!(rest.iter().all(|p| p.hi.x < 1.0), "a leg in the air");
        assert!(last.lo.x < 1.0 && last.hi.x > 2.9);
    }

    /// The same with a chimney round the tip: the head comes after the whole chimney, however far
    /// down in it the tip ends.
    #[test]
    fn a_head_comes_after_the_neck_round_its_flue() {
        let mut mesh = hook();
        shell(&mut mesh, [2.4, 0.0, -0.6], [3.6, 3.9, 2.6], false);
        let plan = plan(&mesh, &[], &[]).unwrap();
        assert_eq!(plan.coursed, 2);
        let last = plan.parts.last().unwrap();
        assert!(last.lo.x < 1.0 && last.lo.y < 1.6 && last.hi.x > 2.9);
    }

    /// An upside down U whose second leg ends over the ground: one connected surface.
    fn hook() -> Mesh {
        let mut mesh = bare();
        let row: Vec<[f32; 2]> = vec![[0.0, 0.0], [0.0, 4.0], [3.0, 4.0], [3.0, 1.5]];
        for z in [0.0, 2.0] {
            for p in &row {
                mesh.vertices.push(Vertex {
                    position: [p[0], p[1], z],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                });
            }
        }
        for k in 0..3u32 {
            mesh.indices.extend([k, k + 1, k + 5, k, k + 5, k + 4]);
        }
        mesh.submeshes.push(SubMeshRange {
            first_index: 0,
            index_count: mesh.indices.len(),
            material: 0,
        });
        mesh
    }

    #[test]
    fn a_cut_through_a_lattice_shows_no_rim() {
        let mut mesh = bare();
        shell(&mut mesh, [0.0, 0.0, 0.0], [3.0, 3.0, 3.0], false);
        let rims = |sheer| {
            let skins = vec![
                Skin {
                    culled: false,
                    sheer
                };
                mesh.submeshes.len()
            ];
            plan(&mesh, &skins, &[]).unwrap().cap_triangles
        };
        assert!(rims(false) > 0);
        assert_eq!(rims(true), 0);
    }

    #[test]
    fn the_plan_is_the_same_every_time() {
        let (a, b) = (
            plan(&hamlet(), &[], &[]).unwrap(),
            plan(&hamlet(), &[], &[]).unwrap(),
        );
        assert_eq!(a.indices, b.indices);
        assert_eq!(a.vertices, b.vertices);
        let on = |p: &BuildPlan| {
            p.parts
                .iter()
                .map(|p| p.carriers.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(on(&a), on(&b));
    }
}
