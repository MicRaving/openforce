// SPDX-License-Identifier: GPL-3.0-or-later
//! The assembled face insert: the fitted narrow face and inner parts in one vertex list, their
//! carried shapes, the baked skin and eyes, and the stitch into the host (the content G2 will
//! write into a `.faceinsert`).

use std::collections::BTreeMap;

use sf_face::v3::{self, V3};

use crate::bake::{self, Bake, Decision, Target};
use crate::check::crossings;
use crate::eyepaint;
use crate::features;
use crate::fit::{self, Fit, FitOptions};
use crate::host::{Host, HostSource, HostVersion, Image};
use crate::ict::{Part, Template, LANDMARK_68, NARROW_VERTICES};
use crate::lidblend;
use crate::lidpaint;
use crate::lids::{self, EyeballFix, LidSeal};
use crate::mouthpaint;
use crate::render;
use crate::solve::closest_on_triangle;
use crate::stitch::{stitch, Chart, Stitch};
use crate::surface::{orient, vertex_normals, Surface, TriGrid};
use crate::transfer::transfer_all;

/// The parts an insert draws (the lacrimal and eye-blend shells, the occlusion shells and the
/// lashes wait for G2's shaders).
pub const INSERT_PARTS: [Part; 8] = [
    Part::Skin,
    Part::MouthSocket,
    Part::GumsTongue,
    Part::Teeth,
    Part::EyeSocketL,
    Part::EyeSocketR,
    Part::EyeballL,
    Part::EyeballR,
];

/// The baked texture size (FACE-02-02 step 10).
pub const BAKE_SIZE: u32 = 1024;

/// The membrane is solved out to this distance (the vertices beyond hold the host's paint)
/// and the host is sampled out to the second (ours).
const BLEND_FREE: f32 = 0.8;
const BLEND_SAMPLED: f32 = 1.0;
/// The moving upper lid's least brightness, as a share of the cheek's (ours).
const LID_FLOOR: f32 = 0.7;
/// ... but no brighter than this share of the painted socket around it (the upper ring's skin,
/// FACE-02-16, ours: the male hero's closed lid was lifted to 0.51 inside a 0.34 socket).
const LID_SOCKET_MATCH: f32 = 1.1;
/// The lower lid's margin is lifted to no more than this share of the skin below the lid (the
/// lower ring's, FACE-02-63, ours: red_ponytail's margin needs the cheek's brightness beside a
/// socket shadow, a hooded face has no such light).
const LID_BELOW_MATCH: f32 = 1.25;
/// The drawn iris's fibre pattern's mean (`0.88 + 0.12 * sin * sin`, ours, heroface81).
const IRIS_FIBRE_MEAN: f32 = 0.88;
/// The nostrils' insides (FACE-02-16, ours): within `NOSTRIL_REGION` x the nostrils' reach of
/// the nose base, skin whose normal faces up (`NOSTRIL_UP`: dot with up, from / whole), that
/// lies above the nose base (`NOSTRIL_ABOVE`, head widths) and, FACE-02-30, within
/// `NOSTRIL_SIDE` of the base's width from its middle (whole to / gone from) darkens to
/// `NOSTRIL_SHADE` of its colour; the nose must lie over it within `NOSTRIL_COVER` (hw).
const NOSTRIL_REGION: f32 = 2.0;
const NOSTRIL_UP: (f32, f32) = (0.1, 0.5);
const NOSTRIL_ABOVE: (f32, f32) = (-0.004, 0.006);
const NOSTRIL_SIDE: (f32, f32) = (0.45, 0.6);
const NOSTRIL_COVER: f32 = 0.1;
/// ... darkens to this share of its colour at the cavity's centre. 0.4 (facepolish79): at
/// 0.1 the cavity core took the harmonic fill of its dark neighbours times 0.1 - two pure
/// black slots in Rohen's bake (`figure_boss_rohen`), where the shipped paint's nostril dots
/// are a dark brown at about a third of the nose skin's brightness.
const NOSTRIL_SHADE: f32 = 0.4;
/// A painted nostril (FACE-02-30, ours): paint darker than this share of the nose's skin,
/// above this share of the way from the nose's base down to the mouth.
const NOSTRIL_PAINT_DARK: f32 = 0.75;
const NOSTRIL_PAINT_BELOW: f32 = 0.4;
/// A host triangle with more host surface facing its way between these distances behind it
/// (head widths) is a layer over it and gives no paint (FACE-02-16, ours).
const LAYER_GAP: (f32, f32) = (0.003, 0.08);
/// ... grown by this many triangle rings (the flap's free edge, ours).
const LAYER_GROW: u32 = 3;
/// ... found only this far beside the nose's line (head widths, ours: beard_brown's hair
/// flaps hang from 0.3 hw out; the nose's wings reach 0.15).
const LAYER_SIDE: f32 = 0.22;
/// ... or this far above the eyes' centres (head widths, FACE-02-30, ours: over the brows; the
/// nose's wings lie below the eyes).
const LAYER_ABOVE: f32 = 0.1;
/// A painted-eye find counts for an eyeball within this of it in the face plane (head widths,
/// FACE-02-30, ours: the eye unit's shift onto its paint is under 0.06).
const PAINTED_EYE_REACH: f32 = 0.08;
/// The lip map (FACE-02-31, ours): whole within / gone beyond these elliptical distances from
/// the insert's lip line in lip units (each lip's height up or down, the half-width across).
const LIP_MAP_FADE: (f32, f32) = (1.15, 1.6);
/// ... used only when each painted extent is within this ratio of the insert's either way and
/// the painted line lies within `LIP_MAP_GAP` head widths of the insert's (a fit that missed
/// the mouth maps nothing).
const LIP_MAP_RATIO: f32 = 3.0;
const LIP_MAP_GAP: f32 = 0.03;

/// FACE-02-31: the insert's lips against the host's painted lips. Extents are head widths from
/// each one's lip line: the upper lip's top (up, > 0), the lower lip's bottom (< 0) and the
/// half-width to the corners.
#[derive(Clone, Copy, Debug)]
struct LipMap {
    /// The painted line's middle (bind space; the paint is read along forward from here).
    host_line: V3,
    insert: [f32; 3],
    paint: [f32; 3],
    /// How far the painted line is from the insert's along up, head widths.
    line_gap: f32,
}

impl LipMap {
    fn usable(&self) -> bool {
        let [iu, id, ix] = self.insert;
        let [pu, pd, px] = self.paint;
        let within = |p: f32, i: f32| {
            let r = p / i;
            r.is_finite() && (1.0 / LIP_MAP_RATIO..=LIP_MAP_RATIO).contains(&r)
        };
        iu > 0.0
            && id < 0.0
            && ix > 0.0
            && within(pu, iu)
            && within(pd, id)
            && within(px, ix)
            && self.line_gap <= LIP_MAP_GAP
    }

    /// The painted place for the insert point `across`, `up` from the insert's line (head
    /// widths), from the painted line, and how much of its paint the point takes: the lips
    /// scale onto the painted lips, the skin beyond an edge keeps its distance from it, and
    /// the map fades out by [`LIP_MAP_FADE`].
    fn map(&self, across: f32, up: f32) -> (f32, f32, f32) {
        let [iu, id, ix] = self.insert;
        let [pu, pd, px] = self.paint;
        let a = across * px / ix;
        let (edge_i, edge_p) = if up >= 0.0 { (iu, pu) } else { (id, pd) };
        let t = up / edge_i;
        let u = if t <= 1.0 {
            t * edge_p
        } else {
            edge_p + (up - edge_i)
        };
        let r = (across / ix).hypot(t);
        (
            a,
            u,
            1.0 - v3::smoothstep(LIP_MAP_FADE.0, LIP_MAP_FADE.1, r),
        )
    }
}
/// The lip-line band (FACE-02-16, ours): whole to / gone from these distances from the lip
/// line (mouth half-widths), whole to / gone from these turns toward the front (dot of the
/// normal with forward), and the host paint's brightness against the lips' from which it
/// starts / is wholly replaced.
const LIP_BAND: (f32, f32) = (0.4, 0.55);
const LIP_TURN: (f32, f32) = (0.35, 0.55);
/// ... and on the lips' front: within these distances of the lip line, paint brighter than
/// the lips by these ratios goes to the lips' tone (ours).
const LIP_LINE: (f32, f32) = (0.1, 0.2);
const LIP_LIGHT: (f32, f32) = (1.05, 1.25);
/// Open skin (FACE-02-30, ours): a line along the texel's normal meets no insert skin within
/// this (head widths); and a host turned this far from it (dot of the normals) is no paint
/// for it (the shade branch's 0.3).
const OPEN_REACH: f32 = 0.05;
const REJECT_FACING: f32 = 0.3;
/// How strongly a trusted vertex keeps its own paint against its neighbours (ours).
const BLEND_FIDELITY: f32 = 6.0;
/// The cheek detail: patch side in head widths, grid, and strength (ours).
const DETAIL_PATCH: f32 = 0.06;
const DETAIL_GRID: usize = 48;
const DETAIL_STRENGTH: f32 = 1.8;

/// One part's triangles in the insert's vertex list.
#[derive(Clone, Debug)]
pub struct InsertPart {
    pub part: Part,
    pub triangles: Vec<[u32; 3]>,
}

/// The quality-gate numbers (FACE-02-02 step 12; recorded in FACE-02-10).
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub vertices_per_part: Vec<(Part, usize)>,
    pub vertices: usize,
    pub triangles: usize,
    pub fit: fit::Residuals,
    pub scale: f32,
    /// Per shape: (largest delta in head widths, in template millimetres, skin self-crossings,
    /// teeth/gums-through-skin crossings, the same two counts on the raw template).
    pub shapes: BTreeMap<String, ShapeStats>,
    /// Chin and lower-teeth travel under `jawOpen`, head widths.
    pub chin_travel: f32,
    pub lower_teeth_travel: f32,
    /// Does any `eyeLook*` shape move an eyeball vertex?
    pub eye_look_moves_eyeballs: bool,
    pub neutral_crossings: usize,
    /// How far each inner part stands out through the skin in front of it (head widths), at
    /// neutral and at `jawOpen` 1: `(part, neutral, jaw open)`.
    pub poke: Vec<(Part, f32, f32)>,
    pub bake_covered: usize,
    pub bake_projected: usize,
    pub bake_filled: usize,
    /// Skin texels filled from their painted neighbours (FACE-02-30).
    pub bake_rejected: usize,
    pub host_removed: usize,
    pub strip_triangles: usize,
    pub strip_widest: f32,
    /// Seam density (FACE-02-12): mean edge length of the insert skin's outer three rings and of
    /// the host triangles within [`SEAM_BAND`] of the border, in head widths.
    pub seam_insert_edge: f32,
    pub seam_host_edge: f32,
    /// Host triangles the seam band holds before and after the seam refinement.
    pub seam_host_triangles: (usize, usize),
    /// Splits per edge of the host patch and the host triangles it replaces.
    pub patch_segments: u32,
    pub patch_host_triangles: usize,
    /// The eye repairs (FACE-02-12), left and right.
    pub eyeball_fix: [EyeballFix; 2],
    /// How far each eye region was moved onto its painted eye (head widths, 0 = not).
    pub eye_align: [f32; 2],
    /// The rigid eye units (FACE-02-13), left and right.
    pub eye_regions: [lids::EyeRegion; 2],
    /// The teeth and tongue placement (FACE-02-12).
    pub mouth_fix: crate::mouth::MouthFix,
    /// The mouth's inner parts' (narrowing, depth) factors behind [`MOUTH_DEPTH_KEEP`] (1: as fitted;
    /// FACE-02-25) and their worst poke-through before it, head widths.
    pub mouth_depth: (f32, f32),
    /// The lift of the inner parts below the lip line behind [`MOUTH_DEPTH_KEEP`] (1: as
    /// fitted; FACE-02-32).
    pub mouth_lift: f32,
    pub mouth_poke_before: f32,
    /// The mouth's inner points seen from outside at rest before the depth fit (FACE-02-33).
    pub mouth_seen_before: usize,
    /// An orc's lips parted at rest over its painted fangs (FACE-02-35; `None` for every
    /// other head).
    pub lips_parted: Option<crate::orc::Parted>,
    pub lid_seal: [LidSeal; 2],
    /// The painted eyes' colours, left and right eyeball (FACE-02-30).
    pub eye_paint: [crate::eyepaint::EyePaint; 2],
    pub seconds: f32,
}

/// The most a host patch edge is split (ours: 6 keeps a coarse HD head's patch under ~40k
/// triangles).
pub const MAX_PATCH_SEGMENTS: u32 = 6;

/// The band around the insert's border whose host triangles must be as fine as the insert's rim
/// (ours: a tenth of a head width, about two rim rows of a hero's head).
pub const SEAM_BAND: f32 = 0.1;

/// The mouth's inner parts (FACE-02-25).
pub const MOUTH_INNER: [Part; 3] = [Part::MouthSocket, Part::GumsTongue, Part::Teeth];
/// How far around the lip line (head widths) a seen inner point counts as seen through the
/// mouth's opening (FACE-02-33; ours: three hundredths around the lip line between the
/// corner landmarks, where the teeth show between parted lips).
pub const MOUTH_OPENING_MARGIN: f32 = 0.03;
/// How far an inner point's sight ray is followed (head widths; ours: out of the head from the
/// throat end of the socket, 0.7 behind the lips).
pub const INNER_SIGHT_REACH: f32 = 2.0;
/// How many see-through layer texels a sight ray passes before it counts as hidden no more
/// (ours: a beard or hood is a few sheets deep; a ray still going after this many is seen).
pub const LAYER_PASSES: usize = 8;

/// The mouth's inner points a camera sees from outside at rest (FACE-02-33).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InnerSight {
    pub seen: usize,
    pub points: usize,
    /// The seen point farthest from the lip line's middle: (across, up, forward) in head widths.
    pub worst: Option<V3>,
}

/// The face submesh's triangles outside the head region (Host::shipped's rule: under a
/// quarter of head and jaw bones on average), as indices into the shipped head's positions:
/// the neck and collar the game draws as they are (FACE-02-33).
pub fn host_outside_region(host: &Host) -> impl Iterator<Item = [u32; 3]> + '_ {
    let head = &host.head;
    let range = head
        .submeshes
        .iter()
        .find(|(s, _, _)| Some(*s) == head.face_submesh)
        .map_or(0..0, |(_, first, count)| *first..*first + *count);
    let weight = |v: u32| head.head_weight.get(v as usize).copied().unwrap_or(0.0);
    head.triangles.iter().copied().filter(move |t| {
        t.iter().all(|v| range.contains(v))
            && (weight(t[0]) + weight(t[1]) + weight(t[2])) / 3.0 < 0.25
    })
}

/// Cameras for the mouth's inside at rest (FACE-02-33): front, three-quarter and both sides.
pub fn inner_cameras(forward: V3, side: V3) -> [V3; 5] {
    let f = v3::normalize(forward);
    let s = v3::normalize(side);
    [
        f,
        v3::normalize(v3::add(f, v3::scale(s, 0.75))),
        v3::normalize(v3::sub(f, v3::scale(s, 0.75))),
        s,
        v3::scale(s, -1.0),
    ]
}

/// Their poke-through is fitted away above this (head widths: the gate's `MAX_POKE`).
pub const MOUTH_POKE_LIMIT: f32 = 0.02;
/// Inner-mouth geometry this close behind the lip line keeps its depth (ours, head widths:
/// the incisors and the lips' inner edge lie within it, so the front of the mouth is as fitted).
pub const MOUTH_DEPTH_KEEP: f32 = 0.12;
/// The taper reaches its full factor this deep behind [`MOUTH_DEPTH_KEEP`] (ours, head widths).
pub const MOUTH_TAPER_SPAN: f32 = 0.3;
/// The (narrowing, depth) factors tried, mildest first (ours: at 0.5 narrowing the back
/// teeth closed into a ring seen through the opening, at 0.4 depth the tongue filled it).
pub const MOUTH_DEPTH_FACTORS: [(f32, f32); 6] = [
    (0.9, 1.0),
    (0.8, 1.0),
    (0.8, 0.9),
    (0.75, 0.85),
    (0.7, 0.8),
    (0.7, 0.7),
];
/// Tried after [`MOUTH_DEPTH_FACTORS`] when none cleared the limit (FACE-02-32; ours):
/// (narrowing, depth, lift), the lift narrowing further only what lies below the lip line's
/// centre. `workeradvanced_cold2`'s socket floor and tongue came out under the short jaw
/// (0.43-0.47 hw behind the lips, 0.1-0.2 below them) at every step of the ladder above.
pub const MOUTH_LIFT_STEPS: [(f32, f32, f32); 4] = [
    (0.8, 1.0, 0.8),
    (0.8, 1.0, 0.65),
    (0.8, 0.9, 0.5),
    (0.75, 0.85, 0.4),
];

/// The frame [`Insert::fit_mouth_depth`] squeezes the mouth's inner parts in (FACE-02-25,
/// FACE-02-32): the lip line's centre, the face's forward and up axes (unit, up across
/// forward), the depth kept as fitted and the taper's span (head-width units).
#[derive(Clone, Copy, Debug)]
pub struct MouthFrame {
    pub mouth: V3,
    pub forward: V3,
    pub up: V3,
    pub keep: f32,
    pub span: f32,
}

impl MouthFrame {
    /// Behind `keep`, the offset from the line through the lip line's centre along the
    /// forward axis narrows toward `f` over `span` of depth, the part of it below that line
    /// narrows further by the lift `h`, and the depth beyond `keep` shrinks by `g`.
    pub fn squeeze(&self, p: V3, (f, g, h): (f32, f32, f32)) -> V3 {
        let rel = v3::sub(p, self.mouth);
        let depth = -v3::dot(rel, self.forward);
        if depth <= self.keep {
            return p;
        }
        let t = ((depth - self.keep) / self.span.max(1e-9)).min(1.0);
        let across = v3::add(rel, v3::scale(self.forward, depth));
        let narrowed = v3::sub(p, v3::scale(across, (1.0 - f) * t));
        let below = v3::dot(across, self.up).min(0.0) * (1.0 - (1.0 - f) * t);
        let lifted = v3::sub(narrowed, v3::scale(self.up, below * (1.0 - h) * t));
        v3::add(
            lifted,
            v3::scale(self.forward, (1.0 - g) * (depth - self.keep)),
        )
    }
}

/// One shape's numbers.
#[derive(Clone, Copy, Debug, Default)]
pub struct ShapeStats {
    pub max_delta_hw: f32,
    pub max_delta_mm: f32,
    pub skin_crossings: usize,
    pub inner_crossings: usize,
    pub template_skin_crossings: usize,
    pub template_inner_crossings: usize,
}

/// How far from a crossing point its sight ray starts, head widths (ours: past the two
/// crossing triangles themselves, about half a millimetre on a hero's head).
pub const SEEN_SKIP: f32 = 0.004;

/// One skin self-crossing at a pose and whether a camera sees it (FACE-02-15).
#[derive(Clone, Copy, Debug)]
pub struct CrossingSight {
    /// The two crossing skin triangles (insert vertex ids).
    pub triangles: ([u32; 3], [u32; 3]),
    /// A point where they meet, posed.
    pub point: V3,
    /// A camera sees it: one of the two triangles faces the camera and nothing opaque is in
    /// the way.
    pub seen: bool,
    /// The same pair already crosses at rest (ICT's own hidden lip corners, a nostril fold):
    /// not made by the pose.
    pub at_rest: bool,
}

impl CrossingSight {
    /// Made by the pose and in sight: what the jaw check counts (FACE-02-15). No depth
    /// threshold: the battlemaster's visible lip-into-chin fold was only 0.0026 head widths
    /// deep where its triangles crossed.
    pub fn counts(&self) -> bool {
        self.seen && !self.at_rest
    }
}

/// A host vertex bound to the insert's skin (FACE-02-02 step 8): it moves by the skin's
/// motion at its closest skin point, times `weight`.
#[derive(Clone, Copy, Debug)]
pub struct Wrap {
    pub vertex: u32,
    pub corners: [u32; 3],
    pub bary: [f32; 3],
    pub weight: f32,
}

/// The eye region of [`Insert::eye_region_covered`]: within this of an eye centre, head
/// widths (ours: the opening is ~0.1-0.16 wide; at 0.12 the stitch strip along
/// `blondlonghair`'s lock touched the outer lid, 14 %, with nothing over the eye).
pub const EYE_REGION_HW: f32 = 0.08;
/// How far in front of the eye region host geometry counts as covering it, head widths (ours:
/// the brow ridge and a fringe further out do not shred the eye).
pub const EYE_COVER_REACH: f32 = 0.15;

/// What hides an eye-region point from the front camera ([`Insert::eye_cover_hits`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coverer {
    /// A kept host triangle (index into the host surface).
    Host(usize),
    /// A stitch-strip triangle.
    Strip(usize),
}

/// One covered eye-region point.
#[derive(Clone, Copy, Debug)]
pub struct CoverHit {
    /// The point at rest.
    pub point: V3,
    /// What hides it.
    pub by: Coverer,
    /// How far in front.
    pub distance: f32,
}

/// Host geometry inside the insert's border with the skin this far behind it (or none), head
/// widths, is kept (ours, FACE-02-24: the fit's skin-to-host p95 is under 0.06).
pub const STAND_OFF: f32 = 0.1;
/// ... and further than this from the skin in any direction (ours, head widths).
pub const STAND_NEAR: f32 = 0.03;

/// How far host geometry follows the insert (ours: a third of a head width, falling off
/// smoothly; the jaw's border carries the neck and the beard with it).
pub const WRAP_REACH: f32 = 0.33;

/// A fitted, baked, stitched insert.
#[derive(Clone, Debug)]
pub struct Insert {
    pub positions: Vec<V3>,
    pub uvs: Vec<[f32; 2]>,
    /// The template position index of each insert vertex (UV splits share one).
    pub source: Vec<u32>,
    pub parts: Vec<InsertPart>,
    /// Per shape, one delta per insert vertex (host space, weight 1).
    pub shapes: BTreeMap<String, Vec<V3>>,
    /// The host's normal blended in at the skin's rim (weight, normal) per insert vertex.
    pub rim_normals: Vec<(f32, V3)>,
    pub skin: Bake,
    pub eyes: [Bake; 2],
    pub eye_centres: [V3; 2],
    /// The face's forward direction (the rig frame).
    pub forward: V3,
    /// The fitted lip line's centre at rest.
    pub mouth: V3,
    pub stitch: Stitch,
    /// The host surface the insert is stitched into: [`Host::smooth`] with the patch (the host
    /// triangles near enough to follow the insert) split as fine as the insert's rim.
    /// [`Insert::stitch`], [`Insert::wraps`] and the strip index this surface.
    pub surface: Surface,
    /// Per [`Host::smooth`] triangle: is it in the patch?
    pub patched: Vec<bool>,
    /// The mesh the insert was stitched into (FACE-02-12).
    pub host_version: HostVersion,
    /// `(submesh, triangle)` of every host-file triangle the game hides when it draws this
    /// insert: the patched ones (drawn by the insert as its own fine patch) and the removed
    /// ones. Empty for a shipped (PN preview) host. Valid only on
    /// [`Insert::host_version`]'s mesh.
    pub hidden_host: Vec<(u32, u32)>,
    /// The insert vertex of each outer-border vertex, in border order.
    pub border: Vec<u32>,
    /// The eye openings' margins (insert vertices in loop order), left and right.
    pub eye_loops: [Vec<u32>; 2],
    /// The eyeballs' clear outer shells (sclera wetness and cornea), left and right: drawn
    /// blended over the eyeball parts (a `cornea` part), never opaque. They turn with the eyes.
    pub corneas: [Vec<[u32; 3]>; 2],
    /// The flat colour of the eye sockets (the shells behind the lids): the lid's tone in shadow.
    pub socket_colour: [f32; 3],
    /// Per insert vertex, how much of it is lid (0..1, FACE-02-13): baked as lid skin, never
    /// from the host's painted eye.
    pub lidness: Vec<f32>,
    /// Host (smooth) vertices that follow the insert.
    pub wraps: Vec<Wrap>,
    /// The teeth's picture (FACE-02-29, the orc variant only: the host's painted fangs, the
    /// cavity's darkening baked in); `None`: the flat teeth colour with the cavity gradient.
    pub teeth: Option<Bake>,
    pub fit: Fit,
    pub stats: Stats,
}

/// How the bake is checked: the real texture, or the debug checker with the landmark dots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    Texture,
    Checker,
}

/// The debug texture for `host`: a 16 x 16 checker with the rig's landmarks as dots.
pub fn checker_for(host: &Host) -> Image {
    let (w, h) = host
        .texture
        .as_ref()
        .map_or((512, 512), |t| (t.width.max(64), t.height.max(64)));
    let l = &host.rig.landmarks;
    let dots: Vec<([f32; 2], [u8; 3])> = [
        (l.eye_left.uv, [255u8, 40, 40]),
        (l.eye_right.uv, [40, 255, 40]),
        (l.mouth_left.uv, [40, 120, 255]),
        (l.mouth_right.uv, [255, 220, 0]),
        (l.mouth_centre.uv, [255, 0, 255]),
        (l.nose_tip.uv, [0, 255, 255]),
        (l.chin.uv, [255, 128, 0]),
    ]
    .into_iter()
    .filter_map(|(uv, c)| uv.map(|u| (u, c)))
    .collect();
    bake::checker(w, h, 16, &dots, 0.012)
}

/// How far from an eye the override places the fit's refine of it can have gone, head widths
/// (ours: the refine searches 0.12 across and 0.13 up and down, `features::refine_eye`).
const PLACED_FIND_REACH: f32 = 0.2;

/// FACE-02-31: an eye the mesh's override places (FACE-02-22) *is* its painted eye. The fit
/// keeps that position for its landmark but still records the refine's find from it in
/// `eyes`, and the eye regions, the lid paint and the iris read `eyes`: on a placed eye the
/// find nearest the placed position (within [`PLACED_FIND_REACH`]) takes that position, or
/// the position is added. Returns each placed eye's name and how far its find was, head widths.
pub fn place_overridden_eyes(host: &Host, eyes: &mut Vec<features::Eye>) -> Vec<(String, f32)> {
    // FACE-02-53: a sure pair beat the override in the fit already.
    if eyes.iter().any(|e| e.paired) {
        return Vec::new();
    }
    let l = &host.rig.landmarks;
    let placed: Vec<(&str, V3)> = [("eye_left", l.eye_left.pos), ("eye_right", l.eye_right.pos)]
        .into_iter()
        .filter(|(name, _)| {
            host.overrides
                .landmarks
                .get(*name)
                .is_some_and(|e| e.pos.is_some())
        })
        .collect();
    place_eyes(eyes, &placed, host.rig.head_width.max(1e-6))
}

/// [`place_overridden_eyes`] on given placed eyes (`hw` the head width).
fn place_eyes(eyes: &mut Vec<features::Eye>, placed: &[(&str, V3)], hw: f32) -> Vec<(String, f32)> {
    let mut out = Vec::new();
    for &(name, pos) in placed {
        let dist = |e: &features::Eye| v3::len(v3::sub(e.position, pos)) / hw;
        let nearest = eyes
            .iter_mut()
            .filter(|e| dist(e) <= PLACED_FIND_REACH)
            .min_by(|a, b| dist(a).total_cmp(&dist(b)));
        match nearest {
            Some(e) => {
                out.push((name.to_string(), dist(e)));
                e.position = pos;
            }
            None => {
                out.push((name.to_string(), f32::NAN));
                eyes.push(features::Eye {
                    position: pos,
                    shift: 0.0,
                    confidence: f32::INFINITY,
                    paired: false,
                });
            }
        }
    }
    out
}

/// Build the insert for one host.
pub fn build(template: &Template, host: &Host, options: &FitOptions, paint: Paint) -> Insert {
    let started = std::time::Instant::now();
    // FACE-02-38: a painted row of bared teeth off the rig's lips is the mouth (the pipeline
    // has moved it already; a moved host finds no row off its lips).
    let bared = crate::orc::bare_painted_mouth(host);
    let host = bared.as_ref().unwrap_or(host);
    let mut fit = fit::fit(template, host, options);
    let replaced = place_overridden_eyes(host, &mut fit.eyes);
    if std::env::var_os("PAINT_PROFILE").is_some() {
        for (name, d) in &replaced {
            eprintln!("{name}: placed by the override, the refine's find was {d:.4} hw off");
        }
    }
    let drawn = |v: usize| {
        let part = Part::of_vertex(v as u32);
        if part == Part::Skin {
            v < NARROW_VERTICES && !fit.trimmed.get(v).copied().unwrap_or(false)
        } else {
            INSERT_PARTS.contains(&part)
        }
    };
    // The shapes first: a carried delta is `W(x + d)` minus the fitted position, so the eye
    // repairs below (which move fitted positions, not the map) must come after it. The eye
    // alignment is a translation, which leaves the deltas as they are; the eyeballs only turn.
    let mut carried = transfer_all(template, &fit, &drawn);
    for d in carried.values_mut() {
        for (v, x) in d.iter_mut().enumerate() {
            if matches!(Part::of_vertex(v as u32), Part::EyeballL | Part::EyeballR) {
                *x = [0.0; 3];
            }
        }
    }
    let (eye_regions, eyeball_fix, mouth_fix) = {
        let f = &host.rig.frame;
        let forward = v3::normalize(f.forward);
        let up = v3::normalize(f.up);
        let side = v3::normalize(v3::cross(up, forward));
        let slant = crate::slant::opening(host, &fit, [forward, up, side]);
        let align = lids::rigid_eye_regions(
            template,
            &mut fit,
            &mut carried,
            forward,
            up,
            side,
            slant.as_ref(),
        );
        let edits = [host.overrides.eyeball(0), host.overrides.eyeball(1)];
        let balls = lids::rigid_eyeballs(template, &mut fit, forward, up, side, edits);
        let mouth = crate::mouth::place(
            template,
            &mut fit,
            carried.get_mut("jawOpen").map(|d| &mut d[..]),
            forward,
            up,
            side,
        );
        (align, balls, mouth)
    };
    let hw = fit.head_width;

    // --- the vertex list, one range per part ----------------------------------------------
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut source = Vec::new();
    let mut parts = Vec::new();
    let mut local: BTreeMap<u32, u32> = BTreeMap::new();
    let split_pos = |s: u32| {
        template
            .mesh
            .split_pos
            .get(s as usize)
            .copied()
            .unwrap_or(0)
    };
    for part in INSERT_PARTS {
        let mut triangles = Vec::new();
        for (k, tri) in template.mesh.triangles.iter().enumerate() {
            let p = tri.map(split_pos);
            let wanted = match part {
                Part::Skin => p.iter().all(|v| {
                    (*v as usize) < NARROW_VERTICES
                        && !fit.trimmed.get(*v as usize).copied().unwrap_or(false)
                }),
                _ => template.tri_part.get(k) == Some(&part),
            };
            if !wanted {
                continue;
            }
            let out = tri.map(|s| {
                *local.entry(s).or_insert_with(|| {
                    let pi = split_pos(s);
                    positions.push(fit.positions.get(pi as usize).copied().unwrap_or([0.0; 3]));
                    uvs.push(
                        template
                            .mesh
                            .uvs
                            .get(s as usize)
                            .copied()
                            .unwrap_or([0.0; 2]),
                    );
                    source.push(pi);
                    positions.len() as u32 - 1
                })
            });
            triangles.push(out);
        }
        parts.push(InsertPart { part, triangles });
    }
    // The eyeballs are two shells (FACE-02-12): the opaque ball with its concave iris, and a
    // clear outer shell (sclera wetness and cornea) around it. The parts keep the opaque ball;
    // the clear shells are kept apart for a blended `cornea` part.
    let mut corneas: [Vec<[u32; 3]>; 2] = [Vec::new(), Vec::new()];
    for (k, part) in [Part::EyeballL, Part::EyeballR].into_iter().enumerate() {
        let Some(ip) = parts.iter_mut().find(|p| p.part == part) else {
            continue;
        };
        let (inner, outer) = split_shells(&ip.triangles, &source, &positions);
        if !inner.is_empty() && !outer.is_empty() {
            ip.triangles = inner;
            corneas[k] = outer;
        }
    }
    let mut shapes: BTreeMap<String, Vec<V3>> = carried
        .iter()
        .map(|(name, d)| {
            let list = source
                .iter()
                .map(|p| d.get(*p as usize).copied().unwrap_or([0.0; 3]))
                .collect();
            (name.clone(), list)
        })
        .collect();
    // FACE-02-35: an orc's upper lip parts at rest over its painted fangs, before anything
    // reads the rest positions (the bake, the stitch); FACE-02-38: so does a face's over the
    // painted row of bared teeth its mouth was moved onto. `None` for every other head.
    let lips_parted = if crate::orc::is_orcish(&host.stem) || host.bared_teeth.is_some() {
        let skin = parts.first().map_or(&[][..], |p| &p.triangles[..]);
        crate::orc::part_lips(host, &mut positions, &source, skin, &mut shapes)
    } else {
        None
    };

    // --- the face frame -------------------------------------------------------------------
    let frame = &host.rig.frame;
    let forward = v3::normalize(frame.forward);
    let up = v3::normalize(frame.up);
    let side = v3::normalize(v3::cross(up, forward));
    let mean_pos = |ids: &[u32]| -> V3 {
        let mut s = [0.0f32; 3];
        for i in ids {
            s = v3::add(
                s,
                fit.positions.get(*i as usize).copied().unwrap_or([0.0; 3]),
            );
        }
        v3::scale(s, 1.0 / ids.len().max(1) as f32)
    };
    let part_centre = |part: Part| -> V3 {
        let ids: Vec<u32> = (0..fit.positions.len() as u32)
            .filter(|v| Part::of_vertex(*v) == part)
            .collect();
        mean_pos(&ids)
    };
    let _ = part_centre;
    let ball_centre = |part: Part| -> V3 {
        let pts: Vec<V3> = (0..fit.positions.len())
            .filter(|v| Part::of_vertex(*v as u32) == part)
            .map(|v| fit.positions[v])
            .collect();
        lids::eyeball_centre(&pts, forward)
    };
    // The turning centres (FACE-02-12: the sclera sphere's centre, not the vertex mean).
    let eye_centres = [ball_centre(Part::EyeballL), ball_centre(Part::EyeballR)];

    // --- the lids close over the eyeballs (FACE-02-12) ----------------------------------------
    let eye_loops = lids::eye_loops(&parts[0].triangles, &source, &positions, eye_centres);
    let lid_seal = {
        // Both shells: the clear one is the outer surface the lids rest on.
        let whole = |part: Part, k: usize| -> Vec<[u32; 3]> {
            let mut t = parts
                .iter()
                .find(|p| p.part == part)
                .map_or_else(Vec::new, |p| p.triangles.clone());
            t.extend(&corneas[k]);
            t
        };
        let balls = [whole(Part::EyeballL, 0), whole(Part::EyeballR, 1)];
        let ball = |part: Part| -> &[[u32; 3]] {
            if part == Part::EyeballL {
                &balls[0]
            } else {
                &balls[1]
            }
        };
        lids::seal_blinks(
            &lids::Lids {
                positions: &positions,
                source: &source,
                skin: &parts[0].triangles,
                loops: &eye_loops,
                eyeballs: [ball(Part::EyeballL), ball(Part::EyeballR)],
                centres: eye_centres,
                forward,
                up,
                side,
                hw,
            },
            &mut shapes,
        )
    };

    // --- the host patch: the host triangles that move with the insert, split as fine as the
    // insert's rim (FACE-02-12) -------------------------------------------------------------
    let border: Vec<V3> = fit
        .outer_loop
        .iter()
        .map(|v| fit.positions.get(*v as usize).copied().unwrap_or([0.0; 3]))
        .collect();
    let seam_insert_edge = {
        let (mut sum, mut count) = (0.0f32, 0usize);
        for t in &parts[0].triangles {
            let near = t.iter().all(|v| {
                fit.rings
                    .get(source[*v as usize] as usize)
                    .is_some_and(|r| *r <= 3)
            });
            if near {
                for k in 0..3 {
                    sum += v3::len(v3::sub(
                        positions[t[k] as usize],
                        positions[t[(k + 1) % 3] as usize],
                    ));
                    count += 1;
                }
            }
        }
        sum / count.max(1) as f32
    };
    let (seam_host_edge, seam_host_before) = host.edge_length_near(&border, SEAM_BAND * hw);
    let segments = if host.version.source == HostSource::Hd {
        (seam_host_edge / seam_insert_edge.max(1e-9))
            .ceil()
            .clamp(1.0, MAX_PATCH_SEGMENTS as f32) as u32
    } else {
        1
    };
    let skin_grid = TriGrid::new(&positions, &parts[0].triangles);
    let reach = WRAP_REACH * hw;
    let near: Vec<bool> = host
        .smooth
        .positions
        .iter()
        .map(|p| skin_grid.nearest(*p, reach).is_some())
        .collect();
    let patched: Vec<bool> = host
        .smooth
        .triangles
        .iter()
        .map(|t| t.iter().any(|v| near[*v as usize]))
        .collect();
    let surface = host.smooth.refined_subset(&patched, segments);

    // --- the stitch -----------------------------------------------------------------------
    let grid = TriGrid::new(&surface.positions, &surface.triangles);
    let eyes_mid = v3::scale(v3::add(eye_centres[0], eye_centres[1]), 0.5);
    let chart = Chart {
        // Ours: half a head width behind the eyes, a little below them - inside the skull,
        // where the face is star-shaped.
        centre: v3::sub(
            v3::sub(eyes_mid, v3::scale(forward, 0.5 * hw)),
            v3::scale(up, 0.15 * hw),
        ),
        side,
        up,
        forward,
    };
    // FACE-02-24: host geometry standing well in front of the insert's skin - a long beard
    // hanging forward from the chin, which the chart from behind the face maps inside the
    // border - stays: removed, the strip spanned from the chin to the beard's far edge. So
    // does a hair lock hanging in front of the face (the cut followed it and the strip from it
    // ran over the eye: `blondlonghair2`). A host
    // point stands off when it is off the skin, no skin lies in front of it, and the skin
    // behind it (along the face's forward axis) is far or missing. Behind and in front, every
    // part counts: the skin has holes at the eyes and the mouth, where the host stays covered.
    let whole_tris: Vec<[u32; 3]> = parts
        .iter()
        .flat_map(|p| p.triangles.iter().copied())
        .collect();
    let whole_grid = TriGrid::new(&positions, &whole_tris);
    let stand_off: Vec<bool> = surface
        .positions
        .iter()
        .map(|p| {
            let reach = 2.0 * WRAP_REACH * hw;
            skin_grid.nearest(*p, STAND_NEAR * hw).is_none()
                && whole_grid.ray_ahead_exact(*p, forward, reach).is_none()
                && whole_grid
                    .ray_ahead_exact(*p, v3::scale(forward, -1.0), reach)
                    .is_none_or(|h| h.distance > STAND_OFF * hw)
        })
        .collect();
    let mut stitched = stitch(&surface, &grid, &border, &chart, &stand_off);
    let border_insert: Vec<u32> = fit
        .outer_loop
        .iter()
        .map(|v| source.iter().position(|s| s == v).unwrap_or(0) as u32)
        .collect();
    let wraps = {
        let mut used = vec![false; surface.positions.len()];
        for &t in &stitched.kept {
            if patched[surface.origin[t] as usize] {
                for v in surface.triangles[t] {
                    used[v as usize] = true;
                }
            }
        }
        // A host corner that an unpatched triangle also uses stays still (the patch's outer
        // edge, where it meets the triangles the game keeps drawing); a split point follows
        // its host triangle's corners linearly, so the points on that edge stay still too and
        // the T-junctions there never open.
        let hn = host.smooth.positions.len();
        let mut free = vec![1.0f32; surface.positions.len()];
        for (t, tri) in host.smooth.triangles.iter().enumerate() {
            if !patched[t] {
                for v in tri {
                    free[*v as usize] = 0.0;
                }
            }
        }
        let mut seen = vec![false; surface.positions.len()];
        for (t, tri) in surface.triangles.iter().enumerate() {
            let o = surface.origin[t] as usize;
            for &v in tri {
                let v = v as usize;
                if v < hn || seen[v] {
                    continue;
                }
                seen[v] = true;
                let c = host.smooth.triangles[o];
                let corners = c.map(|k| host.smooth.positions[k as usize]);
                let (_, b) =
                    closest_on_triangle(surface.positions[v], corners[0], corners[1], corners[2]);
                free[v] = (0..3).map(|k| b[k] * free[c[k] as usize]).sum();
            }
        }
        (0..surface.positions.len())
            .filter(|v| used[*v] && free[*v] > 0.0)
            .filter_map(|v| {
                let h = skin_grid.nearest(surface.positions[v], reach)?;
                let weight = free[v] * (1.0 - v3::smoothstep(0.0, reach, h.distance));
                (weight > 0.0).then(|| Wrap {
                    vertex: v as u32,
                    corners: parts[0].triangles[h.triangle],
                    bary: h.bary,
                    weight,
                })
            })
            .collect::<Vec<_>>()
    };

    // --- rim normals ------------------------------------------------------------------------
    let rim_normals: Vec<(f32, V3)> = source
        .iter()
        .zip(&positions)
        .map(|(pi, p)| {
            let ring = fit.rings.get(*pi as usize).copied().unwrap_or(u32::MAX);
            if (*pi as usize) >= NARROW_VERTICES || ring > 3 {
                return (0.0, [0.0; 3]);
            }
            let n = grid
                .nearest(*p, f32::MAX)
                .map_or(forward, |h| surface.normal_at(h.triangle, h.bary));
            (1.0 - v3::smoothstep(0.0, 3.0, ring as f32), n)
        })
        .collect();

    // --- the bakes ------------------------------------------------------------------------
    let image = match (paint, &host.texture) {
        (Paint::Texture, Some(t)) => t.clone(),
        _ => checker_for(host),
    };
    // FACE-02-16: the host's paint is read from its surface without the layers hanging over
    // more of it (hair flaps over the cheek), so the skin behind takes its own paint.
    // Only away from the face's middle: the nose's wing overhangs the cheek the same way and,
    // dropped, left a hard edge beside the elf worker's nose; hair hangs at the sides.
    // FACE-02-30: and above the eyes (`LAYER_ABOVE`): a fringe's flap over the forehead put its
    // hair paint on the insert's forehead as a dark diamond (`blacklonghair`).
    let midline = v3::dot(mean_pos(&[LANDMARK_68[30]]), side);
    let eye_line = v3::dot(v3::scale(v3::add(eye_centres[0], eye_centres[1]), 0.5), up);
    let layers: Vec<bool> = surface
        .overlay_layers(&grid, (LAYER_GAP.0 * hw, LAYER_GAP.1 * hw))
        .iter()
        .zip(&surface.triangles)
        .map(|(l, t)| {
            *l && t.iter().all(|v| {
                let p = surface.positions[*v as usize];
                (v3::dot(p, side) - midline).abs() > LAYER_SIDE * hw
                    || v3::dot(p, up) - eye_line > LAYER_ABOVE * hw
            })
        })
        .collect();
    let mut layers = surface.grown(&layers, LAYER_GROW);
    // FACE-02-30: host geometry the stitch keeps standing in front (a lock, a beard) is no
    // paint for the skin behind it: the bake comes in from `max_distance` in front and must
    // meet the host's own skin there.
    for (l, t) in layers.iter_mut().zip(&surface.triangles) {
        if t.iter().all(|v| stand_off[*v as usize]) {
            *l = true;
        }
    }
    // FACE-02-34: the strip takes its paint from the host skin it replaces (the removed
    // triangles), without the layers the bake skips.
    {
        let mut skipped = layers.clone();
        for &t in &stitched.kept {
            if let Some(s) = skipped.get_mut(t) {
                *s = true;
            }
        }
        stitched.paint_from(&surface, &skipped);
    }
    let paint_surface = surface.without(&layers);
    let paint_grid = TriGrid::new(&paint_surface.positions, &paint_surface.triangles);
    let paint_source = bake::Source {
        surface: &paint_surface,
        grid: &paint_grid,
        image: &image,
    };
    let skin_tris = &parts[0].triangles;
    let skin_normals = welded_normals(&positions, &source, skin_tris, |_| forward);
    let overlays = host.rig.overlays;
    let lip_colour = overlays.map_or([0.55, 0.3, 0.28], |o| o.lip_colour);
    let lid_colour = overlays.map_or([0.6, 0.45, 0.38], |o| o.lid_colour);
    let mouth = mean_pos(&[LANDMARK_68[62], LANDMARK_68[66]]);
    let mouth_half = 0.5
        * v3::len(v3::sub(
            mean_pos(&[LANDMARK_68[48]]),
            mean_pos(&[LANDMARK_68[54]]),
        ));
    let eye_radius = 0.5
        * v3::len(v3::sub(
            mean_pos(&[LANDMARK_68[42]]),
            mean_pos(&[LANDMARK_68[45]]),
        ));
    // The lids (FACE-02-12): per skin vertex, how much it moves with the blink (0..1 of that
    // eye's largest blink travel), its ring from the eye opening and whether it is on the upper
    // lid. A closed lid shows skin the host painted as eye (sclera, iris, lashes) at rest; the
    // texels the blink carries take the lid's colour instead, with a lash line along the upper
    // lid's edge that travels with it.
    // FACE-02-13: the lidness of a vertex is its largest motion under the eye's own shapes, in
    // eye-opening widths (`lidpaint`).
    let eye_axes: [(V3, V3); 2] = [0, 1].map(|k| {
        // FACE-02-64: along and across each eye's slit.
        let tilt = eye_regions[k].slant[0];
        if tilt == 0.0 {
            return (side, up);
        }
        let out = v3::sub(eye_centres[k], eye_centres[1 - k]);
        let out = v3::scale(side, if v3::dot(out, side) < 0.0 { -1.0 } else { 1.0 });
        let (s, c) = tilt.sin_cos();
        (
            v3::add(v3::scale(out, c), v3::scale(up, s)),
            v3::sub(v3::scale(up, c), v3::scale(out, s)),
        )
    });
    let opening = eye_regions
        .iter()
        .map(|r| r.width * hw)
        .fold(0.0f32, f32::max)
        .max(0.05 * hw);
    let lid = {
        // The blink alone: it is what carries skin over the eye. The wide eye and the gaze move
        // the brow and the under-eye too, and counting them turned those into flat lid skin.
        let mut moving = vec![0.0f32; positions.len()];
        for name in ["eyeBlink_L", "eyeBlink_R"] {
            if let Some(d) = shapes.get(name) {
                for (m, x) in moving.iter_mut().zip(d) {
                    *m = m.max(lidpaint::lidness(v3::len(*x) / opening));
                }
            }
        }
        let welded: Vec<[u32; 3]> = skin_tris_welded(&parts[0].triangles, &source);
        let seeds: Vec<u32> = eye_loops
            .iter()
            .flatten()
            .map(|v| source[*v as usize])
            .collect();
        let max_source = source.iter().copied().max().unwrap_or(0) as usize + 1;
        let rings = crate::ict::rings_from(&seeds, &welded, max_source, 20);
        let ring: Vec<f32> = source
            .iter()
            .map(|s| rings.get(*s as usize).map_or(99.0, |r| (*r).min(99) as f32))
            .collect();
        // Upper or lower lid (FACE-02-13): by the way the blink carries the vertex (the upper
        // lid comes down, the lower one goes up a little), a smooth 0..1; where the blink does
        // not move it, by its height against the eye. The height alone put parts of the upper
        // lid near the corners on the lower lid (its tone in triangle-shaped patches).
        let upper: Vec<f32> = positions
            .iter()
            .enumerate()
            .map(|(v, p)| {
                let mut down = 0.0f32;
                for (k, name) in ["eyeBlink_L", "eyeBlink_R"].into_iter().enumerate() {
                    if let Some(d) = shapes.get(name).and_then(|d| d.get(v)) {
                        let u = v3::dot(*d, eye_axes[k].1);
                        if u.abs() > down.abs() {
                            down = u;
                        }
                    }
                }
                let by_motion = 1.0 - v3::smoothstep(-0.01 * opening, 0.01 * opening, down);
                let above = eye_centres
                    .iter()
                    .zip(&eye_axes)
                    .map(|(c, axes)| v3::dot(v3::sub(*p, *c), axes.1))
                    .min_by(|a, b| a.abs().total_cmp(&b.abs()))
                    .unwrap_or(0.0);
                let by_height = v3::smoothstep(-0.05 * opening, 0.05 * opening, above);
                // Trust the motion where it is a tenth of the opening or more.
                let sure = v3::smoothstep(0.0, 0.1 * opening, down.abs());
                by_height + (by_motion - by_height) * sure
            })
            .collect();
        (moving, ring, upper)
    };
    if std::env::var_os("LID_PAINT_DEBUG").is_some() {
        let mut verts: Vec<u32> = parts[0].triangles.iter().flatten().copied().collect();
        verts.sort_unstable();
        verts.dedup();
        let mut hist = [0usize; 6];
        let mut far = [0usize; 6];
        for v in verts {
            let p = positions[v as usize];
            let d = eye_centres
                .iter()
                .map(|c| v3::len(v3::sub(p, *c)))
                .fold(f32::MAX, f32::min);
            let b = ((lid.0[v as usize] * 5.0) as usize).min(5);
            if d < 0.12 * hw {
                hist[b] += 1;
            } else {
                far[b] += 1;
            }
        }
        eprintln!("lidness histogram (0.2 bins) near the eyes {hist:?}, further {far:?}; opening {:.4} hw, eye radius {:.4} hw", opening / hw, eye_radius / hw);
        for u in [1.0f32, 0.0] {
            let mut sum = [0.0f32; 20];
            let mut cnt = [0usize; 20];
            for v in 0..positions.len() {
                let r = lid.1[v];
                if lid.2[v] == u && r < 20.0 {
                    sum[r as usize] += lid.0[v];
                    cnt[r as usize] += 1;
                }
            }
            let mean: Vec<String> = (0..20)
                .map(|r| format!("{:.2}", sum[r] / cnt[r].max(1) as f32))
                .collect();
            eprintln!("mean lidness by ring (upper {u}): {}", mean.join(" "));
        }
    }
    let skin_grid_rest = TriGrid::new(&positions, &parts[0].triangles);
    // The painted eyes on the host (the fit's refined finds, an override's placed eye in place
    // of its find (FACE-02-31, `place_overridden_eyes`), else FACE-01's). FACE-02-30: per
    // eyeball, the find nearest it in the face plane, only within `PAINTED_EYE_REACH` (the eye
    // unit is placed on its painted eye, FACE-02-13); else the eyeball's own centre. A find
    // left on the brow (`brownlonghair`) drew the lid's mask and fill there: a black blob.
    let painted_eyes: Vec<V3> = {
        let finds: Vec<V3> = if fit.eyes.is_empty() {
            vec![
                host.rig.landmarks.eye_left.pos,
                host.rig.landmarks.eye_right.pos,
            ]
        } else {
            fit.eyes.iter().map(|e| e.position).collect()
        };
        eye_centres
            .iter()
            .map(|c| {
                let planar = |p: V3| {
                    let d = v3::sub(p, *c);
                    v3::dot(d, side).hypot(v3::dot(d, up))
                };
                finds
                    .iter()
                    .copied()
                    .filter(|p| planar(*p) <= PAINTED_EYE_REACH * hw)
                    .min_by(|a, b| planar(*a).total_cmp(&planar(*b)))
                    .unwrap_or(*c)
            })
            .collect()
    };
    let lid_at = |p: V3| -> Option<(f32, f32, f32)> {
        let h = skin_grid_rest.nearest(p, 0.01 * hw)?;
        let t = parts[0].triangles[h.triangle];
        let mut out = (0.0, 0.0, 0.0);
        for k in 0..3 {
            let v = t[k] as usize;
            out.0 += h.bary[k] * lid.0[v];
            out.1 += h.bary[k] * lid.1[v];
            out.2 += h.bary[k] * lid.2[v];
        }
        Some(out)
    };
    let lum = |c: [f32; 3]| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    // The host's paint seen along forward at `p` (None off the head).
    let paint_at = |p: V3| -> Option<[f32; 3]> {
        let h = paint_grid.ray_ahead(
            v3::add(p, v3::scale(forward, 0.5 * hw)),
            v3::scale(forward, -1.0),
            hw,
        )?;
        let uv = paint_surface.uv_at(h.triangle, h.bary);
        Some(image.sample_bilinear(uv[0], uv[1]))
    };
    // FACE-02-31: the painted mouth on the host, read round the rig's mouth centre, and the
    // insert's lips mapped onto it (`LipMap`): a lip texel takes the host's paint where it lies
    // against the painted line, edges and corners as it lies against the insert's. Projected
    // along a pouting upper lip's tilted normal, the bake fetched the skin above the painted lip.
    let lip_map: Option<LipMap> = {
        let l = &host.rig.landmarks;
        let m = l.mouth_centre.pos;
        let read = mouthpaint::read(
            |x, y| {
                paint_at(v3::add(
                    m,
                    v3::add(v3::scale(side, x * hw), v3::scale(up, y * hw)),
                ))
            },
            v3::len(v3::sub(l.eye_left.pos, l.eye_right.pos)) / hw,
        );
        let rel = |p: V3| v3::dot(v3::sub(p, mouth), up) / hw;
        let insert = [
            rel(mean_pos(&[LANDMARK_68[51]])),
            rel(mean_pos(&[LANDMARK_68[57]])),
            mouth_half / hw,
        ];
        let rig_half = 0.5 * v3::len(v3::sub(l.mouth_left.pos, l.mouth_right.pos)) / hw;
        // A lip whose painted edge is not found (a man's upper lip the skin's colour) keeps the
        // insert's own extent: its paint is still read from the front.
        let map = read.filter(|r| r.line_found).map(|r| LipMap {
            host_line: v3::add(m, v3::scale(up, r.line * hw)),
            insert,
            paint: [
                r.upper.map_or(insert[0], |e| e - r.line),
                r.lower.map_or(insert[1], |e| e - r.line),
                r.half_width.unwrap_or(rig_half),
            ],
            line_gap: (v3::dot(v3::sub(m, mouth), up) / hw + r.line).abs(),
        });
        if std::env::var_os("MOUTH_PROFILE").is_some() {
            eprintln!("painted mouth {read:?}; insert lips {insert:?}; map {map:?}");
        }
        map.filter(LipMap::usable)
    };
    // FACE-02-35: an orc's painted fangs are its bared teeth, no lip skin: the teeth carry them
    // (`orc::paint_teeth`) and the upper lip parts over the band's upper half
    // (`orc::part_lips`); a skin texel that still meets that half takes the paint mirrored
    // beyond its edge. `None` for every other head.
    // Another face's painted row of teeth off its lips (`orc::painted_teeth`, FACE-02-35)
    // likewise: `None` for every head without one.
    let painted_teeth = if lips_parted.is_none() && !crate::orc::is_orcish(&host.stem) {
        crate::orc::painted_teeth(host)
    } else {
        None
    };
    let fang_band = lips_parted.map(|p| p.bared).or(painted_teeth);
    let lip_paint = |p: V3| -> Option<([f32; 3], f32)> {
        let map = lip_map?;
        let d = v3::sub(p, mouth);
        let (a, u, w) = map.map(v3::dot(d, side) / hw, v3::dot(d, up) / hw);
        if w <= 0.0 {
            return None;
        }
        let q = v3::add(
            map.host_line,
            v3::add(v3::scale(side, a * hw), v3::scale(up, u * hw)),
        );
        Some((paint_at(q)?, w))
    };
    if std::env::var_os("PAINT_PROFILE").is_some() {
        for (k, pc) in painted_eyes.iter().enumerate() {
            for (name, dir) in [("vertical", up), ("across", side)] {
                let mut line = String::new();
                for i in -30i32..=30 {
                    let p = v3::add(*pc, v3::scale(dir, i as f32 * 0.004 * hw));
                    let l = paint_at(p).map_or(-1.0, lum);
                    line += &format!("{:.0} ", l * 99.0);
                }
                eprintln!("eye {k} {name} (step 0.004 hw, -0.12..0.12): {line}");
            }
        }
        for (k, c) in eye_centres.iter().enumerate() {
            let d = v3::sub(painted_eyes.get(k).copied().unwrap_or(*c), *c);
            eprintln!(
                "eye {k}: painted minus eyeball centre side {:.4} up {:.4} hw",
                v3::dot(d, side) / hw,
                v3::dot(d, up) / hw
            );
        }
    }
    // Paint over a square of half-size `half` (head widths) around `centre`, 7 x 7 samples.
    let patch = |centre: V3, half: f32| -> Vec<[f32; 3]> {
        let mut out = Vec::new();
        for i in -3i32..=3 {
            for j in -3i32..=3 {
                let p = v3::add(
                    centre,
                    v3::add(
                        v3::scale(side, i as f32 / 3.0 * half * hw),
                        v3::scale(up, j as f32 / 3.0 * half * hw),
                    ),
                );
                out.extend(paint_at(p));
            }
        }
        out
    };
    let median = |mut list: Vec<[f32; 3]>, q: f32| -> Option<[f32; 3]> {
        if list.is_empty() {
            return None;
        }
        list.sort_by(|a, b| lum(*a).total_cmp(&lum(*b)));
        let i = ((list.len() - 1) as f32 * q).round() as usize;
        list.get(i).copied()
    };
    // Ours: the closed lid is the cheek's skin a fifth of a head width under each eye, shaded to
    // 90 % (the painted eye socket is often dark shading, not a lid). The sclera fill is the
    // painted eye's brightest tenth, so the eyeball's white matches the paint.
    let lid_colour = {
        let mut list = Vec::new();
        for c in eye_centres {
            list.extend(patch(v3::sub(c, v3::scale(up, 0.2 * hw)), 0.04));
        }
        median(list, 0.5).map_or(lid_colour, |c| c.map(|x| x * 0.9))
    };
    // The cheekbone, 0.32 head widths under each eye (the skin just under the eye is often
    // painted as a grey shadow): the reference skin of each eye.
    let cheeks: [[f32; 3]; 2] = [0, 1].map(|k| {
        median(
            patch(v3::sub(eye_centres[k], v3::scale(up, 0.32 * hw)), 0.05),
            0.5,
        )
        .unwrap_or(lid_colour)
    });
    // The painted eyes' colours (FACE-02-30): per eyeball, its painted eye, sampled on a dense
    // grid and sorted into skin, white, dark and iris; both eyes read as a pair (FACE-02-34).
    let eye_reads: [(eyepaint::EyeSamples, [f32; 3]); 2] = [0, 1].map(|k| {
        let pc = painted_eyes.get(k).copied().unwrap_or(eye_centres[k]);
        // FACE-02-12's colour, for the record: the middle of a square's paint by brightness.
        let legacy = {
            let mut list = patch(pc, 0.025);
            list.sort_by(|a, b| lum(*a).total_cmp(&lum(*b)));
            let n = list.len();
            list.get(n / 10..(n * 2) / 3)
                .and_then(|s| {
                    let m = s
                        .iter()
                        .fold([0.0f32; 3], |a, c| [a[0] + c[0], a[1] + c[1], a[2] + c[2]]);
                    (!s.is_empty()).then(|| m.map(|x| x / s.len() as f32))
                })
                .map_or([0.30, 0.22, 0.15], |m| {
                    eyepaint::hold_lum(m, eyepaint::LEGACY_IRIS_LUM)
                })
        };
        let samples = eyepaint::EyeSamples::sample(|x, y| {
            paint_at(v3::add(
                pc,
                v3::add(
                    v3::scale(side, x * eye_radius),
                    v3::scale(up, y * eye_radius),
                ),
            ))
        });
        (samples, legacy)
    });
    let [(samples_l, legacy_l), (samples_r, legacy_r)] = eye_reads;
    let eye_paint: [eyepaint::EyePaint; 2] = eyepaint::read_pair(
        [samples_l, samples_r],
        [cheeks[0], cheeks[1]],
        [legacy_l, legacy_r],
    );
    if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
        for (k, e) in eye_paint.iter().enumerate() {
            eprintln!(
                "bake eye{k}: white {:?} iris {:?} whites {} disc {} between {} pupil {:?} lashes {:?} thick {:.2} (radius {:.3} widths) black flanks {:.2} bright middle {:.2} solid {:?}",
                e.white, e.iris_raw, e.whites, e.disc, e.between, e.pupil, e.lashes, e.lash_thick, eye_radius / opening, eyepaint::black_flanks(e, cheeks[k]), eyepaint::bright_middle(e).0, e.solid
            );
        }
    }
    // Eyes that glow all over (the undead Rohan's): the paint round them is their glow, no skin,
    // and stays on the lids (FACE-02-63, lane face166).
    let glows = (0..2).all(|k| eye_paint[k].solid.is_some_and(|c| lum(c) > lum(cheeks[k])));
    // --- the lid skin (FACE-02-14) ----------------------------------------------------------
    // Made per welded template vertex, so it is continuous across the UV seams (`lidblend`).
    let blend = {
        let n_w = source.iter().copied().max().unwrap_or(0) as usize + 1;
        let welded_tris = skin_tris_welded(skin_tris, &source);
        let mut wpos = vec![[0.0f32; 3]; n_w];
        let mut wnormal = vec![forward; n_w];
        let mut wlid = vec![(0.0f32, 99.0f32, 0.0f32); n_w];
        let mut wtravel = vec![0.0f32; n_w];
        let mut on_skin = vec![false; n_w];
        for v in skin_tris.iter().flatten() {
            let v = *v as usize;
            let s = source[v] as usize;
            wpos[s] = positions[v];
            wnormal[s] = skin_normals[v];
            wlid[s] = (lid.0[v], lid.1[v], lid.2[v]);
            wtravel[s] = ["eyeBlink_L", "eyeBlink_R"]
                .iter()
                .filter_map(|n| shapes.get(*n).and_then(|d| d.get(v)))
                .map(|d| v3::len(*d) / opening)
                .fold(0.0f32, f32::max);
            on_skin[s] = true;
        }
        let graph = lidblend::Graph::new(&wpos, &welded_tris);
        // The geodesic distance from each eye's opening loop, in opening widths.
        let geo: [Vec<f32>; 2] = [0, 1].map(|k| {
            let seeds: Vec<u32> = eye_loops[k].iter().map(|v| source[*v as usize]).collect();
            graph
                .geodesic(&seeds)
                .into_iter()
                .map(|d| d / opening)
                .collect()
        });
        let g: Vec<f32> = (0..n_w).map(|s| geo[0][s].min(geo[1][s])).collect();
        let eye_of: Vec<usize> = (0..n_w)
            .map(|s| usize::from(geo[1][s] < geo[0][s]))
            .collect();
        // The visible margin per eye and lid ([lower, upper]): the median distance of the
        // lid's ring 2.
        let lash: [[f32; 2]; 2] = [0, 1].map(|k| {
            [0usize, 1].map(|u| {
                let mut list: Vec<f32> = (0..n_w)
                    .filter(|s| on_skin[*s] && eye_of[*s] == k)
                    .filter(|s| usize::from(wlid[*s].2 > 0.5) == u)
                    .filter(|s| (wlid[*s].1 - 2.0).abs() < 0.5)
                    .map(|s| g[s])
                    .collect();
                list.sort_by(f32::total_cmp);
                list.get(list.len() / 2).copied().unwrap_or(0.1)
            })
        });
        if std::env::var_os("LID_PAINT_DEBUG").is_some() {
            for u in [1usize, 0] {
                let mut line = String::new();
                for r in 0..16 {
                    let mut list: Vec<f32> = (0..n_w)
                        .filter(|s| on_skin[*s] && usize::from(wlid[*s].2 > 0.5) == u)
                        .filter(|s| (wlid[*s].1 - r as f32).abs() < 0.5)
                        .map(|s| g[s])
                        .collect();
                    list.sort_by(f32::total_cmp);
                    line += &format!("{:.3} ", list.get(list.len() / 2).copied().unwrap_or(-1.0));
                }
                eprintln!("geodesic (widths) by ring, upper {u}: {line}");
            }
            eprintln!("lash line at {lash:?} widths");
        }
        // The host's paint per vertex near the eyes: a small disc's mean, blurred a little
        // along the surface.
        let sampled: Vec<bool> = (0..n_w)
            .map(|s| on_skin[s] && g[s] < BLEND_SAMPLED)
            .collect();
        let mut data: Vec<[f32; 3]> = (0..n_w)
            .map(|s| {
                if !sampled[s] {
                    return [0.0; 3];
                }
                let r = 0.004 * hw;
                let mut sum = [0.0f32; 3];
                let mut n = 0.0f32;
                for (a, b) in [(0.0, 0.0), (r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
                    let p = v3::add(wpos[s], v3::add(v3::scale(side, a), v3::scale(up, b)));
                    if let Some(c) = paint_at(p) {
                        for k in 0..3 {
                            sum[k] += c[k];
                        }
                        n += 1.0;
                    }
                }
                if n > 0.0 {
                    sum.map(|x| x / n)
                } else {
                    cheeks[eye_of[s]]
                }
            })
            .collect();
        graph.smooth(&mut data, &sampled, 1);
        // How far each vertex's paint is skin: skin-like against the cheek, off the painted
        // eye (an ellipse of 1.15 x 0.55 eye radii, fading out to 1.6 times it), not a
        // painted white, and on a surface the host shows (the upper lid's fold, turned into
        // the crease at rest, takes its colour from the fill).
        let painted_ellipse = |p: V3| -> f32 {
            painted_eyes
                .iter()
                .zip(&eye_axes)
                .map(|(pc, (along, across))| {
                    let d = v3::sub(p, *pc);
                    let x = v3::dot(d, *along) / (1.15 * eye_radius);
                    let y = v3::dot(d, *across) / (0.55 * eye_radius);
                    1.0 - v3::smoothstep(1.0, 1.6, (x * x + y * y).sqrt())
                })
                .fold(0.0f32, f32::max)
        };
        // The skin each lid is judged against, per eye ([lower, upper]): the brighter part
        // (the 65th percentile by brightness, past a brow's or a shadow's paint) of the ring
        // just outside the mask (0.7-1.0 opening widths). The cheek alone was a painted pale
        // under-eye on some heads, against which the socket's own skin read as no skin.
        let skin_ref: [[[f32; 3]; 2]; 2] = [0, 1].map(|k| {
            [0usize, 1].map(|u| {
                let mut list: Vec<[f32; 3]> = (0..n_w)
                    .filter(|s| sampled[*s] && eye_of[*s] == k)
                    .filter(|s| usize::from(wlid[*s].2 > 0.5) == u)
                    .filter(|s| g[*s] >= BLEND_FREE - 0.1)
                    .map(|s| data[s])
                    .collect();
                list.sort_by(|a, b| lum(*a).total_cmp(&lum(*b)));
                let i = ((list.len() as f32 - 1.0) * 0.65).round().max(0.0) as usize;
                list.get(i).copied().unwrap_or(cheeks[k])
            })
        });
        if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
            for k in 0..2 {
                eprintln!(
                    "lower lid {k}: cheek {:.3}, skin below the lid {:.3}, ratio {:.2}",
                    lum(cheeks[k]),
                    lum(skin_ref[k][0]),
                    lum(cheeks[k]) / lum(skin_ref[k][0]).max(1e-3)
                );
            }
        }
        let skin_at = |k: usize, upper: f32| lidblend::mix(skin_ref[k][0], skin_ref[k][1], upper);
        let trust: Vec<f32> = (0..n_w)
            .map(|s| {
                if !sampled[s] {
                    return 0.0;
                }
                let shown = v3::smoothstep(0.15, 0.55, v3::dot(wnormal[s], forward));
                if glows {
                    return (1.0 - painted_ellipse(wpos[s])) * shown;
                }
                let cheek = cheeks[eye_of[s]];
                let lower = 1.0 - wlid[s].2.clamp(0.0, 1.0);
                lidblend::trust(data[s], skin_at(eye_of[s], wlid[s].2), lower)
                    * lower_margin_trust(g[s], lower)
                    * (1.0 - painted_ellipse(wpos[s]))
                    * (1.0 - lidpaint::white_amount(data[s], cheek))
                    * shown
            })
            .collect();
        let free: Vec<bool> = (0..n_w).map(|s| sampled[s] && g[s] < BLEND_FREE).collect();
        let mut colour = graph.membrane(&data, &trust, &free, BLEND_FIDELITY, 1500);
        // The upper lid that the blink carries over the eye is lid skin, not the painted socket
        // shadow around the painted eye (closed, that shadow became a dark patch over the
        // eye): its colour is lifted toward `LID_FLOOR` of the cheek's brightness, by its
        // share of lid. The shadow at and above the crease, which does not move, stays.
        for s in 0..n_w {
            if !free[s] {
                continue;
            }
            // By the blink's travel (0.04-0.25 opening widths: crease to margin), so the lift
            // runs over the whole lid, not as a step at the crease.
            let u = wlid[s].2.clamp(0.0, 1.0);
            let share = u * v3::smoothstep(0.04, 0.25, wtravel[s]);
            let k = eye_of[s];
            let floor =
                (LID_FLOOR * lum(cheeks[k])).min(LID_SOCKET_MATCH * lum(skin_ref[k][1])) * share;
            let have = lum(colour[s]).max(1e-3);
            if have < floor {
                colour[s] = colour[s].map(|x| (x * floor / have).min(1.0));
            }
            // Avatarface80: the lower lid's margin band, visible at rest under the
            // eyeball, takes the same lift toward the cheek's brightness (by its
            // share of the lower lid, inside the mask's whole-to-gone geodesic).
            // Its fill otherwise comes from the trusted paint around the painted
            // eye - the painted socket shadow - and the band sits in the modelled
            // socket's trough, whose normals turn away from the light: measured
            // bake 0.34-0.44 of the cheek's on red_ponytail (its modelled opening
            // is smaller than its painted eye), reading as a dark grey crescent
            // under the eye. The floor is therefore past the cheek's own
            // brightness - the margin shade and the trough's lighting bring the
            // rendered band back to about the cheek's - while the painted shadow
            // below the margin, outside the mask, is unaffected.
            let lower_share = (1.0 - u)
                * (1.0 - v3::smoothstep(0.12, 0.5, g[s]))
                * if u < 0.5 { 1.0 } else { 0.0 };
            // Lane face166 (FACE-02-63): but not far past the skin below the lid. Under a hood
            // the cheek is lit and the eyes' surroundings are painted black: the margins of
            // `human_mentalist_warm` glowed orange there.
            let floor_lo = lum(cheeks[k]).min(LID_BELOW_MATCH * lum(skin_ref[k][0])) * lower_share;
            let have_lo = lum(colour[s]).max(1e-3);
            if have_lo < floor_lo {
                colour[s] = colour[s].map(|x| (x * floor_lo / have_lo).min(1.0));
            }
        }
        // The painted darkness under the eye (the open eye's painted lower lid): the host's
        // brightness against the fill's, held to 70-100 %, as its own membrane - a painted
        // white beside the eye is no brightness of the skin and takes its neighbours'.
        let dark: Vec<f32> = {
            let ratio: Vec<[f32; 3]> = (0..n_w)
                .map(|s| {
                    let r = if sampled[s] {
                        (lum(data[s]) / lum(colour[s]).max(1e-3)).clamp(0.7, 1.0)
                    } else {
                        1.0
                    };
                    [r; 3]
                })
                .collect();
            let keep: Vec<f32> = (0..n_w)
                .map(|s| {
                    if sampled[s] {
                        // Avatarface80: off the painted eye, as trust is. Inside the
                        // painted eye's ellipse the host paint is iris and lash, not
                        // socket shading; where the modelled opening is smaller than
                        // the painted eye (red_ponytail), the lower lid there took the
                        // iris's darkness as a grey crescent under the eye. The
                        // membrane fills it from the skin around instead; the painted
                        // socket shadow *below* the painted eye (outside the ellipse)
                        // still stays.
                        (1.0 - lidpaint::white_amount(data[s], cheeks[eye_of[s]]))
                            * (1.0 - painted_ellipse(wpos[s]))
                    } else {
                        0.0
                    }
                })
                .collect();
            let mut out = graph.membrane(&ratio, &keep, &free, BLEND_FIDELITY, 800);
            graph.smooth(&mut out, &free, 2);
            out.into_iter().map(|r| r[0]).collect()
        };
        // The lid mask per vertex: by geodesic distance (the upper lid out to its crease, the
        // lower one on its margin), whole wherever the blink makes it lid skin, and the upper
        // lid's fold.
        let alpha: Vec<f32> = (0..n_w)
            .map(|s| {
                if !on_skin[s] {
                    return 0.0;
                }
                let (l, ring, u) = wlid[s];
                let u = u.clamp(0.0, 1.0);
                let l = l * (u + (1.0 - u) * lidpaint::lower_margin(ring));
                lidblend::lid_mask(g[s], u, l, v3::dot(wnormal[s], forward))
            })
            .collect();
        // The crease: where the blink's carry falls off on the upper lid.
        let crease: Vec<f32> = (0..n_w)
            .map(|s| {
                let (l, _, u) = wlid[s];
                4.0 * l * (1.0 - l) * u.clamp(0.0, 1.0)
            })
            .collect();
        // Back to insert vertices.
        let per = |list: &[f32]| lidblend::per_vertex(list, &source, 0.0);
        let colour_v = lidblend::per_vertex(&colour, &source, [0.0; 3]);
        (
            per(&alpha),
            per(&g),
            per(&crease),
            colour_v,
            lash,
            per(&data.iter().map(|c| lum(*c)).collect::<Vec<f32>>()),
            per(&dark),
            skin_ref,
        )
    };
    // The cheek's fine paint detail per eye (`lidblend::DetailField`): a square of
    // `DETAIL_PATCH` head widths on the cheekbone, its paint against a 3 x 3 blur of 0.008 hw.
    let details: [lidblend::DetailField; 2] = [0, 1].map(|k| {
        let centre = v3::sub(eye_centres[k], v3::scale(up, 0.3 * hw));
        let n = DETAIL_GRID;
        let at = |i: usize, j: usize| {
            let x = (i as f32 / (n - 1) as f32 - 0.5) * DETAIL_PATCH * hw;
            let y = (j as f32 / (n - 1) as f32 - 0.5) * DETAIL_PATCH * hw;
            v3::add(centre, v3::add(v3::scale(side, x), v3::scale(up, y)))
        };
        let mut sharp = Vec::with_capacity(n * n);
        let mut blurred = Vec::with_capacity(n * n);
        for j in 0..n {
            for i in 0..n {
                let p = at(i, j);
                sharp.push(paint_at(p));
                let r = 0.008 * hw;
                let mut sum = [0.0f32; 3];
                let mut cnt = 0.0f32;
                for a in [-r, 0.0, r] {
                    for b in [-r, 0.0, r] {
                        let q = v3::add(p, v3::add(v3::scale(side, a), v3::scale(up, b)));
                        if let Some(c) = paint_at(q) {
                            for k in 0..3 {
                                sum[k] += c[k];
                            }
                            cnt += 1.0;
                        }
                    }
                }
                blurred.push((cnt > 0.0).then(|| sum.map(|x| x / cnt)));
            }
        }
        lidblend::DetailField::new(n, &sharp, &blurred)
    });
    // A texel's blend values from the rest surface (barycentric over the nearest triangle).
    let blend_at = |p: V3| -> Option<(f32, f32, f32, [f32; 3], f32, f32)> {
        let h = skin_grid_rest.nearest(p, 0.01 * hw)?;
        let t = parts[0].triangles[h.triangle];
        let mut out = (0.0f32, 0.0f32, 0.0f32, [0.0f32; 3], 0.0f32, 0.0f32);
        for k in 0..3 {
            let v = t[k] as usize;
            let b = h.bary[k];
            out.0 += b * blend.0[v];
            out.1 += b * blend.1[v];
            out.2 += b * blend.2[v];
            out.4 += b * blend.5[v];
            out.5 += b * blend.6[v];
            for i in 0..3 {
                out.3[i] += b * blend.3[v][i];
            }
        }
        Some(out)
    };
    let painted_ellipse_at = |p: V3| -> f32 {
        painted_eyes
            .iter()
            .zip(&eye_axes)
            .map(|(pc, (along, across))| {
                let d = v3::sub(p, *pc);
                let x = v3::dot(d, *along) / (1.15 * eye_radius);
                let y = v3::dot(d, *across) / (0.55 * eye_radius);
                1.0 - v3::smoothstep(1.0, 1.6, (x * x + y * y).sqrt())
            })
            .fold(0.0f32, f32::max)
    };
    // Half the paint's tint over an off-white, never darker than a grey eye white, never pure
    // white (ours).
    let sclera_tint = |c: [f32; 3]| -> [f32; 3] {
        let c = [0, 1, 2].map(|k| 0.5 * c[k] + 0.5 * [0.86, 0.83, 0.79][k]);
        let l = lum(c).max(1e-3);
        let k = (l.clamp(0.62, 0.82)) / l;
        c.map(|x| (x * k).min(0.92))
    };
    // The nose's base (the five nostril landmarks) and how far its nostrils reach (ours: 60 %
    // of the base's width around its middle); the skin there, for the nostrils' shadow.
    let nose_base = mean_pos(&[
        LANDMARK_68[31],
        LANDMARK_68[32],
        LANDMARK_68[33],
        LANDMARK_68[34],
        LANDMARK_68[35],
    ]);
    let nose_width = v3::len(v3::sub(
        mean_pos(&[LANDMARK_68[31]]),
        mean_pos(&[LANDMARK_68[35]]),
    ))
    .max(0.033 * hw);
    let nose_reach = 0.6 * nose_width;
    let nose_skin = median(
        patch(v3::add(nose_base, v3::scale(up, 0.04 * hw)), 0.02),
        0.5,
    )
    .unwrap_or(lid_colour);
    let nostril_region = NOSTRIL_REGION * nose_reach;
    // Ours: the socket shells in shadow, at 45 % of the lid's tone.
    let socket_colour = lid_colour.map(|x| x * 0.45);
    let branch_debug = std::env::var_os("BAKE_BRANCH").is_some();
    let nostril_debug = std::env::var_os("BAKE_NOSTRIL").is_some();
    // `BAKE_DIST=1`: the projection's length, green 0 to red 0.1 head widths (diagnosis).
    let dist_debug = std::env::var_os("BAKE_DIST").is_some();
    let skin = bake::bake(
        &Target {
            positions: &positions,
            uvs: &uvs,
            normals: &skin_normals,
            triangles: skin_tris,
        },
        &paint_source,
        BAKE_SIZE,
        options.max_distance * hw,
        // FACE-02-30: the first host surface coming in from in front (the stand-off geometry
        // is left out of the paint above).
        options.max_distance * hw,
        |_, n| Some(n),
        |t| {
            let facing = v3::dot(t.normal, t.host_normal);
            if dist_debug {
                let d = t.hit.map_or(1.0, |h| h.distance / (0.1 * hw));
                return Decision::Fill([d, 1.0 - d, 0.0]);
            }
            let near_mouth = v3::len(v3::sub(t.point, mouth)) < 1.1 * mouth_half;
            let near_nostril = v3::len(v3::sub(t.point, nose_base)) < nostril_region;
            // FACE-02-16: the inside of a nostril is the skin near the nose that faces up, lies
            // above the nose base (the upper lip faces up below it) and has the nose over it
            // (the bridge faces up too, open to the sky). FACE-02-30: within the nose's own
            // width (`NOSTRIL_SIDE`, of the base's width from its middle) and from just above
            // its base (`NOSTRIL_ABOVE`): the upper lip's top beside and under the wings passed
            // the test too, and its darkening was a dark band under the nose. Faded out toward
            // the region's edge (a hard edge showed on the elf worker's painted shadow).
            let nostril = if near_nostril {
                let d = v3::sub(t.point, nose_base);
                let above = v3::dot(d, up);
                let across = v3::dot(d, side).abs() / nose_width;
                let reach = v3::len(d) / nose_reach;
                let w = v3::smoothstep(NOSTRIL_UP.0, NOSTRIL_UP.1, v3::dot(t.normal, up))
                    * v3::smoothstep(NOSTRIL_ABOVE.0 * hw, NOSTRIL_ABOVE.1 * hw, above)
                    * (1.0 - v3::smoothstep(NOSTRIL_SIDE.0, NOSTRIL_SIDE.1, across))
                    * (1.0 - v3::smoothstep(1.0, NOSTRIL_REGION, reach));
                if w > 0.0 {
                    // How much of the sky above is the nose: five rays, straight up and tilted
                    // to either side and front and back (one ray made a hard edge beside the
                    // nose's wing). Straight up must meet the nose.
                    let origin = v3::add(t.point, v3::scale(t.normal, 0.002 * hw));
                    let tilt = |d: V3| v3::normalize(v3::add(up, v3::scale(d, 0.4)));
                    let rays = [
                        up,
                        tilt(side),
                        tilt(v3::scale(side, -1.0)),
                        tilt(forward),
                        tilt(v3::scale(forward, -1.0)),
                    ];
                    let hit = |d: V3| {
                        skin_grid_rest
                            .ray_ahead(origin, d, NOSTRIL_COVER * hw)
                            .is_some()
                    };
                    if hit(up) {
                        let covered = rays.iter().filter(|d| hit(**d)).count();
                        w * (covered as f32 / 3.0).min(1.0)
                    } else {
                        0.0
                    }
                } else {
                    0.0
                }
            } else {
                0.0
            };
            if nostril_debug && near_nostril {
                return Decision::Fill([nostril, nostril, 1.0 - nostril]);
            }
            // In the face plane: the lids lie an eyeball's radius in front of its centre.
            let near_eye = eye_centres.iter().any(|e| {
                let d = v3::sub(t.point, *e);
                v3::dot(d, side).hypot(v3::dot(d, up)) < 1.3 * eye_radius
            });
            if paint == Paint::Checker {
                return if t.hit.is_some() {
                    Decision::Project
                } else {
                    Decision::Fill([1.0, 0.0, 1.0])
                };
            }
            // The lid skin (FACE-02-14): the membrane colour with the cheek's detail and the
            // margin's shading, blended into the host's paint by the geodesic mask (and over
            // the painted eye, wherever the surface lies on it).
            if let (Some((mask, g, crease, colour, smooth_lum, dark)), Some((_, _, upper))) =
                (blend_at(t.point), lid_at(t.point))
            {
                let k = usize::from(
                    v3::len(v3::sub(t.point, eye_centres[1]))
                        < v3::len(v3::sub(t.point, eye_centres[0])),
                );
                let alpha = mask.max(painted_ellipse_at(t.point)).clamp(0.0, 1.0);
                let raw = t.hit.map(|h| {
                    let uv = paint_surface.uv_at(h.triangle, h.bary);
                    image.sample_bilinear(uv[0], uv[1])
                });
                // A painted eye wider than the modelled one, or off its centre, leaves its
                // white beside the lids (within 2 x 0.6 eye radii): it takes the fill.
                let d = v3::sub(t.point, eye_centres[k]);
                let (x, y) = (v3::dot(d, side), v3::dot(d, up));
                let in_white_zone =
                    (x / (2.0 * eye_radius)).powi(2) + (y / (0.6 * eye_radius)).powi(2) < 1.0;
                let white = match raw {
                    Some(r) if in_white_zone && !glows => lidpaint::white_amount(r, cheeks[k]),
                    _ => 0.0,
                };
                if alpha > 0.0 || white > 0.0 {
                    if std::env::var_os("LID_PAINT_DEBUG").is_some() {
                        return Decision::Fill([alpha, white, 1.0 - alpha]);
                    }
                    // The fine detail: the host's own where its paint is skin (its texel against
                    // the surface's blurred paint), else the cheek's.
                    let cheek_detail =
                        details[k].at(x / (DETAIL_PATCH * hw), y / (DETAIL_PATCH * hw));
                    // How far the host's texel is skin (`lidblend::trust`), off the painted eye.
                    let raw_trust = raw.map_or(0.0, |r| {
                        if glows {
                            return 1.0 - painted_ellipse_at(t.point);
                        }
                        lidblend::trust(
                            r,
                            lidblend::mix(blend.7[k][0], blend.7[k][1], upper),
                            1.0 - upper.clamp(0.0, 1.0),
                        ) * lower_margin_trust(g, 1.0 - upper.clamp(0.0, 1.0))
                            * (1.0 - painted_ellipse_at(t.point))
                            * (1.0 - white)
                    });
                    let detail = match raw {
                        // The cheek's wrinkles are not the glow's.
                        _ if glows => 1.0,
                        Some(r) => {
                            let own = (lidblend::lum(r) / smooth_lum.max(1e-3)).clamp(0.8, 1.25);
                            cheek_detail + (own - cheek_detail) * raw_trust
                        }
                        None => cheek_detail,
                    };
                    let w = upper.clamp(0.0, 1.0);
                    let lash = blend.4[k][0] + (blend.4[k][1] - blend.4[k][0]) * w;
                    let shade = lidblend::crease_shade(upper, crease);
                    let line = lidblend::lash_line(
                        g,
                        lash,
                        upper,
                        eye_paint[k].lash_thick * eye_radius / opening,
                    );
                    // Under the eye the painted lower lid's darkness stays, in the skin's hue (so
                    // the open eye keeps its painted shading, and a painted lash stroke is no
                    // streak) - outside the lid mask, on the cheek below the painted eye.
                    // Inside the mask (the lid margin band under the eyeball) it is
                    // suppressed (avatarface80): there the darkness read as a grey
                    // crescent on the lid skin itself (red_ponytail), and the lift
                    // above already sets that band's brightness.
                    let colour =
                        colour.map(|c| c * (1.0 + (dark - 1.0) * (1.0 - w) * (1.0 - alpha)));
                    let fill = colour.map(|c| {
                        (c * shade * (1.0 + (detail - 1.0) * DETAIL_STRENGTH)).clamp(0.0, 1.0)
                    });
                    // FACE-02-54: the lids end in the painted lash lines.
                    let painted = eye_paint[k].lashes.map(|[lo, hi]| lidblend::mix(lo, hi, w));
                    let fill = lidblend::mix(fill, lidblend::lash_colour(fill, painted, w), line);
                    // The host's paint stays where it is skin; its painted lower lid, lash and
                    // iris strokes (blue-grey, purple) and the grey rim of a painted white take
                    // the membrane's colour over the whole mask, softly by their trust. Above
                    // the eye only paint that is not dark (from 45-60 % of the cheek's
                    // brightness): the brow is no skin either and stays.
                    let not_dark = raw.map_or(0.0, |r| {
                        v3::smoothstep(
                            0.45,
                            0.6,
                            lidblend::lum(r) / lidblend::lum(cheeks[k]).max(1e-3),
                        )
                    });
                    let replace = white.max(
                        (1.0 - raw_trust)
                            * v3::smoothstep(0.0, 0.15, mask)
                            * ((1.0 - w) + w * not_dark),
                    );
                    let host = raw.map_or(fill, |r| {
                        [0, 1, 2].map(|i| r[i] + (colour[i] * detail - r[i]) * replace)
                    });
                    return Decision::Fill(
                        [0, 1, 2].map(|i| host[i] + (fill[i] - host[i]) * alpha),
                    );
                }
            }
            // Ours: a texel whose surface turns more than ~70 degrees from the host's is a
            // surface the host never showed (the inner lip, the lid's fold).
            // `BAKE_BRANCH=1`: each branch below in a flat colour (diagnosis).
            let tag = |d: Decision, c: [f32; 3]| if branch_debug { Decision::Fill(c) } else { d };
            let ahead = v3::dot(t.normal, forward);
            // FACE-02-30: open skin - not in the insert's own nostril, and a line along its
            // normal leaves the insert's skin (a nostril's wall or the lips' meeting surfaces
            // look at more skin). Where the host under open skin turns away (its modelled
            // nostril hole, the edge of a separate lip shell) its paint is not this surface's:
            // the texel is filled from its neighbours in the picture. Shaded, the host's hole
            // walls made ragged dark rims round the nostrils and a seam along the lower lip.
            let open = || {
                nostril <= 0.0
                    && skin_grid_rest
                        .ray_ahead(
                            v3::add(t.point, v3::scale(t.normal, 0.002 * hw)),
                            t.normal,
                            OPEN_REACH * hw,
                        )
                        .is_none()
            };
            let turned = facing < REJECT_FACING || t.hit.is_none();
            // Round the nose's base (FACE-02-30, replaces FACE-02-12/16's nostril branch): the
            // cavity darkens to `NOSTRIL_SHADE`; inside it (cavity over half), where the host
            // turns away (its nostril holes), and where the paint is a painted nostril (darker
            // than `NOSTRIL_PAINT_DARK` of the nose's skin, above `NOSTRIL_PAINT_BELOW` of the
            // way down to the mouth) the colour is the fill from the neighbours, shaded.
            if near_nostril && !near_eye {
                let shade = 1.0 - (1.0 - NOSTRIL_SHADE) * nostril;
                let above = v3::dot(v3::sub(t.point, nose_base), up);
                let drop = v3::dot(v3::sub(nose_base, mouth), up).max(1e-6);
                let dark_paint = above > -NOSTRIL_PAINT_BELOW * drop
                    && t.hit.is_some_and(|h| {
                        let uv = paint_surface.uv_at(h.triangle, h.bary);
                        lum(image.sample_bilinear(uv[0], uv[1]))
                            < NOSTRIL_PAINT_DARK * lum(nose_skin)
                    });
                if nostril > 0.5 || turned || dark_paint {
                    return tag(Decision::Reject(nose_skin, shade), [0.0, 1.0, 0.0]);
                }
                if nostril > 0.0 {
                    return tag(Decision::Shade(shade), [0.0, 0.4, 0.0]);
                }
            }
            if near_mouth && ahead >= 0.2 && facing < 0.35 && open() {
                return tag(Decision::Reject(lip_colour, 1.0), [1.0, 0.0, 0.0]);
            }
            if !near_mouth && !near_eye && turned && open() {
                return tag(Decision::Reject(lid_colour, 1.0), [1.0, 0.0, 1.0]);
            }
            if near_mouth && (facing < 0.35 || ahead < 0.2) {
                // The inner lip (FACE-02-12, ours): the narrow band where the lips meet is the
                // dark line the host paints between them (a lighter seam showed between closed
                // lips); the rest of the inner lip only a little darker than the lip, so a lip
                // that rolls out (mouthClose) shows no dark smudge.
                let d = v3::sub(t.point, mouth);
                let seam = (v3::dot(d, up) / mouth_half).abs() < 0.1
                    && v3::dot(d, side).abs() < 1.15 * mouth_half
                    && ahead < 0.25;
                if seam {
                    tag(Decision::Fill(lip_colour.map(|c| c * 0.3)), [0.0, 0.0, 0.4])
                } else {
                    tag(
                        Decision::Fill(
                            lip_colour.map(|c| c * (0.62 + 0.38 * ahead.clamp(0.0, 1.0))),
                        ),
                        [0.2, 0.4, 1.0],
                    )
                }
            } else if (near_eye && facing < 0.35) || t.hit.is_none() {
                tag(Decision::Fill(lid_colour), [1.0, 1.0, 0.0])
            } else if facing < 0.3 {
                // Nostrils and folds: the host's paint, in shadow.
                tag(
                    Decision::Shade(0.35 + 0.65 * (facing.max(0.0) / 0.3)),
                    [0.0, 1.0, 1.0],
                )
            } else {
                // The lip-line band (FACE-02-16, ours): the lips' inward-turned surfaces (the
                // upper lip's underside hangs over the lower lip at rest) project the host's paint
                // above or below its painted mouth wherever that does not lie on the insert's lip
                // line: a light line between closed lips (the female hero: skin at 0.6 against
                // lips at 0.48). Within `LIP_BAND` mouth half-widths of the lip line, on surfaces
                // turned from the front (`LIP_TURN`, dot with forward), paint lighter than the
                // lips (`LIP_LIGHT`, brightness against theirs) goes to the lips' colour.
                if let Some(q) = fang_band
                    .as_ref()
                    .zip(t.hit)
                    .and_then(|(b, h)| b.mirror(h.point))
                {
                    return match paint_at(q) {
                        Some(c) => tag(Decision::Moved(c), [1.0, 1.0, 1.0]),
                        None => tag(Decision::Reject(lip_colour, 1.0), [1.0, 1.0, 1.0]),
                    };
                }
                let d = v3::sub(t.point, mouth);
                let dy = (v3::dot(d, up) / mouth_half).abs();
                let dx = v3::dot(d, side).abs() / mouth_half;
                // Heroface81: not the lower lip's top. Below the lip line a surface turned
                // up is seen from the front and from any camera above the mouth - the lower
                // lip's own top, not the inward-turned underside the inner tone is for. In
                // the inner lip's darker tone it read as the inside of a parted mouth at rest
                // (the default female avatar, whose modelled lower lip shows its top as a band
                // 1-2 mm tall from the front): it takes the lip map's paint (the painted
                // lower lip) instead.
                let lower_top = if v3::dot(d, up) < 0.0 {
                    v3::smoothstep(0.1, 0.35, v3::dot(t.normal, up))
                } else {
                    0.0
                };
                let band = (1.0 - v3::smoothstep(LIP_BAND.0, LIP_BAND.1, dy))
                    * (1.0 - v3::smoothstep(1.0, 1.2, dx))
                    * (1.0 - v3::smoothstep(LIP_TURN.0, LIP_TURN.1, ahead))
                    * (1.0 - lower_top);
                // FACE-02-31: on and round the lips, the paint the lip map gives, laid over the
                // projection's by the map's weight.
                let mapped = lip_paint(t.point);
                let over = |c: [f32; 3]| {
                    mapped.map_or(c, |(m, w)| [0, 1, 2].map(|i| c[i] + (m[i] - c[i]) * w))
                };
                match t.hit {
                    Some(h) if dy < LIP_BAND.1 && dx < 1.2 => {
                        let uv = paint_surface.uv_at(h.triangle, h.bary);
                        let c = over(image.sample_bilinear(uv[0], uv[1]));
                        // The inner lip's tone (as the branch above), by how far it turns in.
                        let lip = lip_colour.map(|x| x * (0.62 + 0.38 * ahead.clamp(0.0, 1.0)));
                        // On the lips' front near the line: only paint lighter than the lips
                        // (the skin between or beside the host's painted lips).
                        let light = lum(c) / lum(lip_colour).max(1e-3);
                        // An elliptical window, soft all round (a rectangular one left a
                        // block on the wintermage's painted lips).
                        let r = (dy / LIP_LINE.1).hypot(dx / 1.15);
                        let front = (1.0 - v3::smoothstep(LIP_LINE.0 / LIP_LINE.1, 1.0, r))
                            * v3::smoothstep(LIP_LIGHT.0, LIP_LIGHT.1, light);
                        // Never lighter than the paint: the inward-turned surfaces take the
                        // inner lip's tone only where the paint is lighter than it (an elf's
                        // dark painted lips stay; replaced, they turned into a pale block).
                        let over_inner = v3::smoothstep(
                            LIP_LIGHT.0 - 0.05,
                            LIP_LIGHT.0 + 0.1,
                            lum(c) / lum(lip).max(1e-3),
                        );
                        let k = (band * over_inner).max(front * (1.0 - lower_top));
                        if k <= 0.0 {
                            return match mapped {
                                Some(_) => tag(Decision::Moved(c), [0.6, 0.0, 0.6]),
                                None => Decision::Project,
                            };
                        }
                        tag(
                            Decision::Fill([0, 1, 2].map(|i| c[i] + (lip[i] - c[i]) * k)),
                            [1.0, 0.5, 0.0],
                        )
                    }
                    _ => match mapped {
                        Some((m, _)) => {
                            let c = t.hit.map_or(m, |h| {
                                let uv = paint_surface.uv_at(h.triangle, h.bary);
                                over(image.sample_bilinear(uv[0], uv[1]))
                            });
                            tag(Decision::Moved(c), [0.6, 0.0, 0.6])
                        }
                        None => Decision::Project,
                    },
                }
            }
        },
    );
    let eye_bake = |part: Part| -> Bake {
        let Some(p) = parts.iter().find(|p| p.part == part) else {
            return Bake::default();
        };
        let centre = if part == Part::EyeballL {
            eye_centres[0]
        } else {
            eye_centres[1]
        };
        let normals = welded_normals(&positions, &source, &p.triangles, |q| v3::sub(q, centre));
        // The eye is drawn, not projected (FACE-02-12): the painted eye is a few blurry texels
        // that rarely line up with the template's opening. Its axis runs from the centre to the
        // cornea's apex; the limbus is where the cornea's bulge starts (the vertices standing
        // 2 % above the sclera's sphere), the pupil a third of that (ours).
        let mut ball: Vec<V3> = p
            .triangles
            .iter()
            .flatten()
            .map(|v| positions[*v as usize])
            .collect();
        ball.sort_by(|a, b| {
            a.iter()
                .zip(b)
                .fold(std::cmp::Ordering::Equal, |o, (x, y)| {
                    o.then(x.total_cmp(y))
                })
        });
        ball.dedup();
        let apex = ball
            .iter()
            .copied()
            .max_by(|a, b| {
                v3::dot(v3::sub(*a, centre), forward)
                    .total_cmp(&v3::dot(v3::sub(*b, centre), forward))
            })
            .unwrap_or(v3::add(centre, forward));
        let axis = v3::normalize(v3::sub(apex, centre));
        let mut radii: Vec<f32> = ball
            .iter()
            .filter(|q| v3::dot(v3::sub(**q, centre), axis) < 0.0)
            .map(|q| v3::len(v3::sub(*q, centre)))
            .collect();
        radii.sort_by(f32::total_cmp);
        let sclera_r = radii.get(radii.len() / 2).copied().unwrap_or(0.1 * hw);
        // The iris is the dent in the ball's front (ICT models it concave).
        let limbus = ball
            .iter()
            .filter(|q| {
                v3::dot(v3::sub(**q, centre), axis) > 0.0
                    && v3::len(v3::sub(**q, centre)) < 0.97 * sclera_r
            })
            .map(|q| {
                v3::dot(v3::normalize(v3::sub(*q, centre)), axis)
                    .clamp(-1.0, 1.0)
                    .acos()
            })
            .fold(0.0f32, f32::max);
        if std::env::var_os("LIDS_DEBUG").is_some() {
            let mut h = [0usize; 8];
            for q in &ball {
                let r = v3::len(v3::sub(*q, centre)) / sclera_r;
                let th = v3::dot(v3::normalize(v3::sub(*q, centre)), axis)
                    .clamp(-1.0, 1.0)
                    .acos();
                let bin = if r < 0.9 {
                    0
                } else if r < 0.98 {
                    1
                } else if r < 1.02 {
                    2
                } else {
                    3
                };
                h[bin * 2 + usize::from(th < 0.6)] += 1;
            }
            eprintln!("eyeball radii (r<0.9, <0.98, <1.02, more) x (theta>=0.6, <0.6): {h:?}, limbus {limbus:.3}");
            // Components by template position.
            let welded = skin_tris_welded(&p.triangles, &source);
            let mut parent: BTreeMap<u32, u32> = BTreeMap::new();
            fn find(p: &mut BTreeMap<u32, u32>, x: u32) -> u32 {
                let mut r = x;
                while let Some(&q) = p.get(&r) {
                    if q == r {
                        break;
                    }
                    r = q;
                }
                p.insert(x, r);
                r
            }
            for t in &welded {
                for v in t {
                    parent.entry(*v).or_insert(*v);
                }
                let a = find(&mut parent, t[0]);
                for v in &t[1..] {
                    let b = find(&mut parent, *v);
                    parent.insert(b, a);
                }
            }
            let keys: Vec<u32> = parent.keys().copied().collect();
            let mut comp: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            for k in keys {
                let r = find(&mut parent, k);
                comp.entry(r).or_default().push(k);
            }
            for (r, vs) in &comp {
                let rad: Vec<f32> = vs
                    .iter()
                    .map(|v| v3::len(v3::sub(fit.positions[*v as usize], centre)) / sclera_r)
                    .collect();
                let fwd: Vec<f32> = vs
                    .iter()
                    .map(|v| {
                        v3::dot(v3::sub(fit.positions[*v as usize], centre), forward) / sclera_r
                    })
                    .collect();
                eprintln!(
                    "  component {r}: {} verts, r {:.2}..{:.2}, fwd {:.2}..{:.2}",
                    vs.len(),
                    rad.iter().copied().fold(f32::MAX, f32::min),
                    rad.iter().copied().fold(0.0, f32::max),
                    fwd.iter().copied().fold(f32::MAX, f32::min),
                    fwd.iter().copied().fold(f32::MIN, f32::max)
                );
            }
        }
        let limbus = if (0.3..0.75).contains(&limbus) {
            limbus
        } else {
            0.5
        };
        let pupil = limbus / 3.0;
        // The painted iris's colour (FACE-02-30).
        let eye = &eye_paint[usize::from(part == Part::EyeballR)];
        // Heroface81: the drawn iris's pattern (the limbus ring, the lighter middle, the
        // fibres) darkens it on average (to 0.79 of its colour); the colour it is drawn with is
        // lifted by that mean so the drawn iris band's mean is the painted iris's (the default
        // female's baked iris band averaged (67, 70, 44) under a read of (82, 87, 54)).
        let iris_colour = {
            let (mut sum, mut area) = (0.0f32, 0.0f32);
            let from = pupil / limbus;
            for i in 0..64 {
                let r = from + (1.0 - from) * (i as f32 + 0.5) / 64.0;
                let ring = 1.0 - 0.55 * v3::smoothstep(0.8, 1.0, r);
                let inner = 1.0 + 0.25 * (1.0 - v3::smoothstep(0.33, 0.6, r));
                let edge = v3::smoothstep(from, from + 0.06, r);
                sum += r * ring * inner * edge * IRIS_FIBRE_MEAN;
                area += r;
            }
            let mean = if area > 0.0 { sum / area } else { 1.0 };
            let peak = eye.iris.iter().copied().fold(1e-3f32, f32::max);
            let lift = (1.0 / mean.max(0.3)).min(1.0 / peak);
            eye.iris.map(|c| (c * lift).min(1.0))
        };
        // The white: this eye's painted white where one was found (FACE-02-30), under the
        // same tint rule as before; where the paint has no white (a solid black eye, a
        // glowing one) the sclera follows the eye's own colour (irispaint71), so a black eye
        // is black instead of a grey-white ball round a black iris.
        let sclera_colour = eye.white.map_or_else(
            || eyepaint::hold_lum(eye.iris_raw, (0.05, 0.9)),
            sclera_tint,
        );
        // FACE-02-54: an eye painted in one colour, black or glowing, is that colour all over.
        let sclera_colour = eye.solid.unwrap_or(sclera_colour);
        let eye_colour = |q: V3| -> [f32; 3] {
            if let Some(c) = eye.solid {
                return c;
            }
            let d = v3::normalize(v3::sub(q, centre));
            let theta = v3::dot(d, axis).clamp(-1.0, 1.0).acos();
            // Fibres: a fixed pattern around the axis (deterministic).
            let a = v3::normalize(v3::cross(axis, forward_perp(axis)));
            let b = v3::cross(axis, a);
            let phi = v3::dot(d, b).atan2(v3::dot(d, a));
            let fibre = 0.88 + 0.12 * ((phi * 23.0).sin() * (phi * 7.0 + 1.3).sin());
            let r = theta / limbus;
            if theta < pupil {
                [0.025, 0.022, 0.024]
            } else if r < 1.0 {
                // Lighter towards the pupil, a dark ring at the limbus.
                let ring = 1.0 - 0.55 * v3::smoothstep(0.8, 1.0, r);
                let inner = 1.0 + 0.25 * (1.0 - v3::smoothstep(0.33, 0.6, r));
                let edge = v3::smoothstep(pupil / limbus, pupil / limbus + 0.06, r);
                iris_colour
                    .map(|c| (c * ring * inner * fibre * edge + 0.025 * (1.0 - edge)).min(1.0))
            } else {
                let blend = v3::smoothstep(1.0, 1.08, r);
                let rim = iris_colour.map(|c| c * 0.45);
                [0, 1, 2].map(|k| rim[k] + (sclera_colour[k] - rim[k]) * blend)
            }
        };
        bake::bake(
            &Target {
                positions: &positions,
                uvs: &uvs,
                normals: &normals,
                triangles: &p.triangles,
            },
            &paint_source,
            512,
            0.3 * hw,
            0.0,
            |_, _| Some(forward),
            |t| {
                if paint == Paint::Checker {
                    return if v3::dot(t.normal, forward) > 0.55 && t.hit.is_some() {
                        Decision::Project
                    } else {
                        Decision::Fill(sclera_colour)
                    };
                }
                Decision::Fill(eye_colour(t.point))
            },
        )
    };
    let eyes = [eye_bake(Part::EyeballL), eye_bake(Part::EyeballR)];

    // --- numbers --------------------------------------------------------------------------
    let mut stats = Stats {
        fit: fit.residuals,
        scale: fit.scale,
        vertices: positions.len(),
        bake_covered: skin.covered,
        bake_projected: skin.projected,
        bake_filled: skin.filled,
        bake_rejected: skin.rejected,
        host_removed: stitched.removed,
        strip_triangles: stitched.strip_triangles.len(),
        strip_widest: stitched.strip_widest_hw(hw),
        ..Stats::default()
    };
    stats.seam_insert_edge = seam_insert_edge / hw;
    stats.seam_host_edge = seam_host_edge / hw;
    stats.seam_host_triangles = (
        seam_host_before,
        seam_host_before * (segments * segments) as usize,
    );
    stats.patch_segments = segments;
    stats.eyeball_fix = eyeball_fix;
    stats.eye_align = eye_regions.map(|r| r.shift);
    stats.eye_regions = eye_regions;
    stats.mouth_fix = mouth_fix;
    stats.lid_seal = lid_seal;
    stats.eye_paint = eye_paint;
    stats.patch_host_triangles = patched.iter().filter(|p| **p).count();
    // The host triangles the game must hide: every patched one (the insert draws its split
    // copy) and every one the stitch removed.
    let mut hidden_smooth = patched.clone();
    {
        let mut kept = vec![false; surface.triangles.len()];
        for &t in &stitched.kept {
            kept[t] = true;
        }
        for (t, k) in kept.iter().enumerate() {
            if !k {
                hidden_smooth[surface.origin[t] as usize] = true;
            }
        }
    }
    let mut hidden_host: Vec<(u32, u32)> = hidden_smooth
        .iter()
        .enumerate()
        .filter(|(_, h)| **h)
        .filter_map(|(t, _)| host.smooth_origin.get(t).copied())
        .collect();
    hidden_host.sort_unstable();
    hidden_host.dedup();
    stats.vertices_per_part = parts
        .iter()
        .map(|p| {
            let mut v: Vec<u32> = p.triangles.iter().flatten().copied().collect();
            v.sort_unstable();
            v.dedup();
            (p.part, v.len())
        })
        .collect();
    stats.triangles = parts.iter().map(|p| p.triangles.len()).sum();
    let inner_tris: Vec<[u32; 3]> = parts
        .iter()
        .filter(|p| matches!(p.part, Part::Teeth | Part::GumsTongue))
        .flat_map(|p| p.triangles.iter().copied())
        .collect();
    if let Some(jaw) = shapes.get_mut("jawOpen") {
        crate::mouth::ease_jaw(&positions, jaw, skin_tris, &source);
    }
    let same = |v: u32| source.get(v as usize).copied().unwrap_or(v);
    stats.neutral_crossings = crossings(&positions, skin_tris, None, &same);
    let template_positions: Vec<V3> = source
        .iter()
        .map(|p| {
            template
                .neutral()
                .get(*p as usize)
                .copied()
                .unwrap_or([0.0; 3])
        })
        .collect();
    for (name, deltas) in &shapes {
        let posed: Vec<V3> = positions
            .iter()
            .zip(deltas)
            .map(|(p, d)| v3::add(*p, *d))
            .collect();
        let raw = template.shapes.get(name);
        let raw_posed: Vec<V3> = template_positions
            .iter()
            .zip(&source)
            .map(|(p, s)| {
                v3::add(
                    *p,
                    raw.and_then(|r| r.get(*s as usize))
                        .copied()
                        .unwrap_or([0.0; 3]),
                )
            })
            .collect();
        let max = deltas.iter().map(|d| v3::len(*d)).fold(0.0f32, f32::max);
        stats.shapes.insert(
            name.clone(),
            ShapeStats {
                max_delta_hw: max / hw,
                max_delta_mm: 10.0 * max / fit.scale.max(1e-9),
                skin_crossings: crossings(&posed, skin_tris, None, &same),
                inner_crossings: crossings(&posed, &inner_tris, Some(skin_tris), &same),
                template_skin_crossings: crossings(&raw_posed, skin_tris, None, &same),
                template_inner_crossings: crossings(
                    &raw_posed,
                    &inner_tris,
                    Some(skin_tris),
                    &same,
                ),
            },
        );
    }
    if let Some(jaw) = carried.get("jawOpen") {
        let chin = fit
            .landmarks
            .iter()
            .find(|l| l.name == "chin")
            .and_then(|l| l.ict.first());
        stats.chin_travel = chin
            .and_then(|c| jaw.get(*c as usize))
            .map_or(0.0, |d| v3::len(*d) / hw);
        // The lower teeth: the teeth below the lip line.
        let lip_y = mean_pos(&[LANDMARK_68[62], LANDMARK_68[66]]);
        let lower: Vec<usize> = (0..fit.positions.len())
            .filter(|v| Part::of_vertex(*v as u32) == Part::Teeth)
            .filter(|v| v3::dot(v3::sub(fit.positions[*v], lip_y), up) < 0.0)
            .collect();
        let travel: f32 = lower.iter().map(|v| v3::len(jaw[*v])).sum::<f32>();
        stats.lower_teeth_travel = travel / lower.len().max(1) as f32 / hw;
    }
    stats.eye_look_moves_eyeballs = template.shapes.iter().any(|(name, d)| {
        name.starts_with("eyeLook")
            && d.iter().enumerate().any(|(v, x)| {
                matches!(Part::of_vertex(v as u32), Part::EyeballL | Part::EyeballR)
                    && v3::len(*x) > 1e-4
            })
    });
    let mut insert = Insert {
        positions,
        uvs,
        source,
        parts,
        shapes,
        rim_normals,
        skin,
        eyes,
        eye_centres,
        forward,
        mouth,
        stitch: stitched,
        surface,
        patched,
        host_version: host.version.clone(),
        hidden_host,
        border: border_insert,
        eye_loops,
        corneas,
        socket_colour,
        // As the bake uses it: the lower lid is lid skin on its margin only.
        lidness: (0..lid.0.len())
            .map(|v| lid.0[v] * (lid.2[v] + (1.0 - lid.2[v]) * lidpaint::lower_margin(lid.1[v])))
            .collect(),
        wraps,
        teeth: None,
        fit,
        stats,
    };
    let (factor, lift, before) = insert.fit_mouth_depth(host);
    insert.stats.mouth_depth = factor;
    insert.stats.mouth_lift = lift;
    insert.stats.mouth_poke_before = before;
    insert.stats.lips_parted = lips_parted;
    if painted_teeth.is_some() || host.bared_teeth.is_some() {
        // FACE-02-35: the painted teeth go onto the teeth (an orc's in `orc::adapt`).
        crate::orc::paint_teeth(host, &mut insert);
    }
    let open = FacePose::one("jawOpen", 1.0);
    for k in 1..insert.parts.len() {
        let part = insert.parts[k].part;
        let a = insert.poke(host, &FacePose::default(), k);
        let b = insert.poke(host, &open, k);
        insert.stats.poke.push((part, a, b));
    }
    insert.stats.seconds = started.elapsed().as_secs_f32();
    insert
}

/// How far vertices of `part` stand out through the skin in front of them, in mesh units (0
/// when none do): along the face's forward axis, the nearest skin crossing lies behind the
/// vertex.
pub fn poke_depth(
    positions: &[V3],
    skin: &TriGrid,
    verts: impl Iterator<Item = u32>,
    forward: V3,
    reach: f32,
) -> f32 {
    let mut worst = 0.0f32;
    for v in verts {
        let Some(p) = positions.get(v as usize) else {
            continue;
        };
        // Covered from the front: inside (FACE-02-12: a nearest hit behind can be the back of
        // the head or the neck of an HD host, not the skin the point came through).
        if skin.ray_ahead(*p, forward, reach).is_some() {
            continue;
        }
        // ... and a point seen through an opening (the open mouth) has skin far behind it, not
        // just behind: only skin within a fifth of `reach` behind counts as pierced (ours).
        if let Some(h) = skin.ray(*p, forward, 0.2 * reach) {
            let t = v3::dot(v3::sub(h.point, *p), forward);
            if t < 0.0 {
                worst = worst.max(-t);
            }
        }
    }
    worst
}

/// Split an eyeball's triangles into its connected shells (by template position) and return
/// (inner, outer): the outer is the shell whose vertices lie further from the eyeball's middle on
/// average. With one shell, everything is inner.
fn split_shells(
    triangles: &[[u32; 3]],
    source: &[u32],
    positions: &[V3],
) -> (Vec<[u32; 3]>, Vec<[u32; 3]>) {
    let welded = skin_tris_welded(triangles, source);
    let mut parent: BTreeMap<u32, u32> = BTreeMap::new();
    fn root(p: &BTreeMap<u32, u32>, mut x: u32) -> u32 {
        while let Some(&q) = p.get(&x) {
            if q == x {
                break;
            }
            x = q;
        }
        x
    }
    for t in &welded {
        for v in t {
            parent.entry(*v).or_insert(*v);
        }
        let a = root(&parent, t[0]);
        for v in &t[1..] {
            let b = root(&parent, *v);
            if a != b {
                parent.insert(b, a);
            }
        }
    }
    let label: Vec<u32> = welded.iter().map(|t| root(&parent, t[0])).collect();
    let mut roots: Vec<u32> = label.clone();
    roots.sort_unstable();
    roots.dedup();
    if roots.len() < 2 {
        return (triangles.to_vec(), Vec::new());
    }
    let n = triangles.len().max(1) as f32;
    let mid = v3::scale(
        triangles
            .iter()
            .flatten()
            .fold([0.0; 3], |a, v| v3::add(a, positions[*v as usize])),
        1.0 / (3.0 * n),
    );
    let mean_r = |r: u32| {
        let (mut s, mut c) = (0.0f32, 0usize);
        for (t, l) in triangles.iter().zip(&label) {
            if *l == r {
                for v in t {
                    s += v3::len(v3::sub(positions[*v as usize], mid));
                    c += 1;
                }
            }
        }
        s / c.max(1) as f32
    };
    let outer = roots
        .iter()
        .copied()
        .max_by(|a, b| mean_r(*a).total_cmp(&mean_r(*b)))
        .unwrap_or(0);
    let (mut i, mut o) = (Vec::new(), Vec::new());
    for (t, l) in triangles.iter().zip(&label) {
        if *l == outer {
            o.push(*t);
        } else {
            i.push(*t);
        }
    }
    (i, o)
}

/// A unit vector not parallel to `axis`.
fn forward_perp(axis: V3) -> V3 {
    if axis[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    }
}

/// How far the host's colour is trusted on the lower lid at geodesic distance `g` (opening
/// widths) from the opening, `lower` its lower-lid share: not on the margin (the painted eye's
/// lower white and lash lie there wherever the painted eye is larger than the modelled one;
/// the painted darkness is kept apart), wholly from 0.35 widths (ours).
fn lower_margin_trust(g: f32, lower: f32) -> f32 {
    1.0 - lower.clamp(0.0, 1.0) * (1.0 - v3::smoothstep(0.15, 0.35, g))
}

/// The skin triangles over template position indices (UV splits welded).
fn skin_tris_welded(triangles: &[[u32; 3]], source: &[u32]) -> Vec<[u32; 3]> {
    triangles
        .iter()
        .map(|t| t.map(|v| source.get(v as usize).copied().unwrap_or(0)))
        .collect()
}

/// Smooth normals shared across UV splits (by template position).
fn welded_normals(
    positions: &[V3],
    source: &[u32],
    triangles: &[[u32; 3]],
    outward: impl Fn(V3) -> V3,
) -> Vec<V3> {
    let max = source.iter().copied().max().unwrap_or(0) as usize + 1;
    let mut by_source: Vec<V3> = vec![[0.0; 3]; max];
    let welded: Vec<[u32; 3]> = triangles
        .iter()
        .map(|t| t.map(|v| source.get(v as usize).copied().unwrap_or(0)))
        .collect();
    let mut pos_by_source = vec![[0.0f32; 3]; max];
    for (v, s) in source.iter().enumerate() {
        pos_by_source[*s as usize] = positions[v];
    }
    let mut n = vertex_normals(&pos_by_source, &welded);
    let used: Vec<usize> = welded.iter().flatten().map(|v| *v as usize).collect();
    let (un, up): (Vec<V3>, Vec<V3>) = used.iter().map(|v| (n[*v], pos_by_source[*v])).unzip();
    let mut probe = un.clone();
    orient(&mut probe, &up, &outward);
    if probe
        .first()
        .zip(un.first())
        .is_some_and(|(a, b)| v3::dot(*a, *b) < 0.0)
    {
        for x in n.iter_mut() {
            *x = v3::scale(*x, -1.0);
        }
    }
    for (i, slot) in by_source.iter_mut().enumerate() {
        *slot = n[i];
    }
    source.iter().map(|s| by_source[*s as usize]).collect()
}

impl Stitch {
    /// The widest strip edge in head widths.
    pub fn strip_widest_hw(&self, hw: f32) -> f32 {
        self.widest / hw.max(1e-9)
    }
}

/// The face pose to draw: shape weights and the eyes' turn.
#[derive(Clone, Debug, Default)]
pub struct FacePose {
    pub weights: BTreeMap<String, f32>,
    /// Radians, `+yaw` toward the figure's left, `+pitch` up.
    pub eye_yaw: f32,
    pub eye_pitch: f32,
}

/// The combination rules a driver must apply before it hands weights to an insert
/// (FACE-02-12, ours). ARKit shapes are linear and some pairs are not made to be summed:
///
/// - `mouthClose` closes the lips *against* `jawOpen` (ICT's `mouthClose` alone pushes the lips
///   through each other: 262 crossings on the template), so it never exceeds `jawOpen`; a closure
///   with the jaw shut is the neutral face plus `mouthPress`.
/// - A blink closes the lid over the turned eye as it is (FACE-02-13): an eye's `eyeLook*` lid
///   shapes fade as its blink comes in (`x (1 - blink)`); summed, the look-down pushed the closed
///   lid through the lower one and the look-up opened it again.
///
/// The same rules as `sf_face::synth::combination_rules`, on a name map.
pub fn apply_combination_rules(weights: &mut BTreeMap<String, f32>) {
    let jaw = weights.get("jawOpen").copied().unwrap_or(0.0).max(0.0);
    if let Some(c) = weights.get_mut("mouthClose") {
        *c = c.min(jaw);
    }
    for side in ["_L", "_R"] {
        let blink = weights
            .get(&format!("eyeBlink{side}"))
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        for dir in ["Up", "Down", "In", "Out"] {
            if let Some(d) = weights.get_mut(&format!("eyeLook{dir}{side}")) {
                *d *= 1.0 - blink;
            }
        }
    }
}

impl FacePose {
    /// One shape at `w`.
    pub fn one(name: &str, w: f32) -> Self {
        let mut weights = BTreeMap::new();
        weights.insert(name.to_string(), w);
        Self {
            weights,
            ..Self::default()
        }
    }
}

/// How the host moves with a posed insert: an offset per host (smooth) vertex and per border
/// vertex.
#[derive(Clone, Debug, Default)]
pub struct HostMotion {
    pub host: Vec<V3>,
    pub border: Vec<V3>,
}

impl Insert {
    /// The worst poke-through of the mouth's inner parts (socket, gums and tongue, teeth) at
    /// rest and at `jawOpen` 1, head widths.
    fn mouth_poke(&self, host: &Host) -> f32 {
        let open = FacePose::one("jawOpen", 1.0);
        let mut worst = 0.0f32;
        for (k, p) in self.parts.iter().enumerate() {
            if MOUTH_INNER.contains(&p.part) {
                worst = worst
                    .max(self.poke(host, &FacePose::default(), k))
                    .max(self.poke(host, &open, k));
            }
        }
        worst
    }

    /// FACE-02-25: the mouth's inner parts fitted to the host's depth. The template's socket,
    /// gums, tongue and teeth reach about half a head width behind the lips; on the dwarves'
    /// short jaws their back corners (side 0.25, 0.43-0.52 hw behind the lips) came out
    /// through the kept host beside the jaw (0.033-0.06 hw at `jawOpen` 1). When they poke
    /// past [`MOUTH_POKE_LIMIT`], everything of theirs deeper than [`MOUTH_DEPTH_KEEP`] behind
    /// the lip line is drawn toward the line through the lip line's centre along the face's
    /// forward axis (in full over [`MOUTH_TAPER_SPAN`] of depth) and its depth shrunk, by the
    /// mildest pair of [`MOUTH_DEPTH_FACTORS`] that clears the limit (positions and every
    /// shape's deltas alike, so a carried motion stays the same motion); none clearing it,
    /// the mouth keeps its fit. Returns (the factors, the poke before).
    pub fn fit_mouth_depth(&mut self, host: &Host) -> ((f32, f32), f32, f32) {
        let before = self.mouth_poke(host);
        // FACE-02-33: a socket seen from outside at rest (beside a short jaw, from the side)
        // takes the same ladder; a step clears the mouth when it neither pokes nor is seen.
        let cameras = {
            let (_, side) = eye_axes(host);
            inner_cameras(self.forward, side)
        };
        let seen_of = |ins: &Insert| ins.inner_seen_at_rest(host, &cameras).seen;
        let seen_before = seen_of(self);
        if before <= MOUTH_POKE_LIMIT && seen_before == 0 {
            return ((1.0, 1.0), 1.0, before);
        }
        let fwd = self.forward;
        let mouth = self.mouth;
        let hw = self.fit.head_width;
        let keep = MOUTH_DEPTH_KEEP * hw;
        let mut verts: Vec<usize> = self
            .parts
            .iter()
            .filter(|p| MOUTH_INNER.contains(&p.part))
            .flat_map(|p| p.triangles.iter().flatten().map(|v| *v as usize))
            .collect();
        verts.sort_unstable();
        verts.dedup();
        let positions = self.positions.clone();
        let shapes = self.shapes.clone();
        let span = MOUTH_TAPER_SPAN * hw;
        let up = {
            let (u, _) = eye_axes(host);
            v3::normalize(v3::sub(u, v3::scale(fwd, v3::dot(u, fwd))))
        };
        let frame = MouthFrame {
            mouth,
            forward: fwd,
            up,
            keep,
            span,
        };
        let squeeze = |p: V3, f: (f32, f32, f32)| frame.squeeze(p, f);
        let apply = |ins: &mut Insert, f: (f32, f32, f32)| {
            for &v in &verts {
                let (Some(p), Some(slot)) = (positions.get(v), ins.positions.get_mut(v)) else {
                    continue;
                };
                *slot = squeeze(*p, f);
                for (name, d) in &shapes {
                    let (Some(dv), Some(out)) = (
                        d.get(v),
                        ins.shapes.get_mut(name).and_then(|s| s.get_mut(v)),
                    ) else {
                        continue;
                    };
                    *out = v3::sub(squeeze(v3::add(*p, *dv), f), *slot);
                }
            }
        };
        let mut cleared = None;
        // The first step that clears the poke alone (FACE-02-25/-32's choice), kept when no step
        // clears the sight too.
        let mut unpoked = (before <= MOUTH_POKE_LIMIT).then_some((1.0f32, 1.0f32, 1.0f32));
        let steps = MOUTH_DEPTH_FACTORS
            .iter()
            .map(|(f, g)| (*f, *g, 1.0))
            .chain(MOUTH_LIFT_STEPS);
        for f in steps {
            apply(self, f);
            let poke = self.mouth_poke(host);
            // Seen is measured only once the poke clears (the sight rays cost more).
            let seen = if poke <= MOUTH_POKE_LIMIT {
                seen_of(self)
            } else {
                usize::MAX
            };
            if std::env::var_os("MOUTH_DEBUG").is_some() {
                eprintln!("  mouth depth step {f:?}: poke {poke:.4}, inner seen {seen}");
            }
            if poke <= MOUTH_POKE_LIMIT && unpoked.is_none() {
                unpoked = Some(f);
            }
            if poke <= MOUTH_POKE_LIMIT && seen == 0 {
                cleared = Some(f);
                break;
            }
        }
        // A mouth no step clears keeps its fit: the head fails the gate anyway, and the
        // strongest steps change what the opening shows.
        let best = cleared.or(unpoked).unwrap_or((1.0, 1.0, 1.0));
        apply(self, best);
        self.stats.mouth_seen_before = seen_before;
        ((best.0, best.1), best.2, before)
    }

    /// How far part `k` stands out through the face (the insert's skin and the moved host
    /// around it) at `pose`, in head widths.
    pub fn poke(&self, host: &Host, pose: &FacePose, k: usize) -> f32 {
        let posed = self.posed(pose, eye_axes(host));
        let motion = self.host_motion(&posed);
        let mut pos = posed.clone();
        let base = pos.len() as u32;
        pos.extend(
            self.surface
                .positions
                .iter()
                .zip(&motion.host)
                .map(|(p, d)| v3::add(*p, *d)),
        );
        let mut tris = self.parts[0].triangles.clone();
        tris.extend(
            self.stitch
                .kept
                .iter()
                .map(|t| self.surface.triangles[*t].map(|v| v + base)),
        );
        let Some(part) = self.parts.get(k) else {
            return 0.0;
        };
        let mut verts: Vec<u32> = part.triangles.iter().flatten().copied().collect();
        verts.sort_unstable();
        verts.dedup();
        let grid = TriGrid::new(&pos, &tris);
        let hw = self.fit.head_width;
        poke_depth(&pos, &grid, verts.into_iter(), self.forward, 0.3 * hw) / hw
    }

    /// How much of the eye regions kept host geometry hides from a camera along `towards`
    /// (FACE-02-24): the skin vertices within [`EYE_REGION_HW`] of each eye centre and the
    /// eyeball vertices facing the camera, at rest, cast a ray toward it; a point is covered
    /// when a kept host or stitch-strip triangle is in the way within [`EYE_COVER_REACH`]
    /// (`blondlonghair2`: the cut follows a lock hanging in front of the face and the strip
    /// from it shreds the eye). Returns (covered, total).
    pub fn eye_region_covered(&self, host: &Host, towards: V3) -> (usize, usize) {
        let (hits, total) = self.eye_cover_hits(host, towards);
        (hits.len(), total)
    }

    /// [`Insert::eye_region_covered`]'s covered points, each with what hides it: the rest
    /// position, the kept host triangle (index into the host surface) or strip triangle, and
    /// the distance. Returns (hits, total points).
    pub fn eye_cover_hits(&self, host: &Host, towards: V3) -> (Vec<CoverHit>, usize) {
        let rest = self.posed(&FacePose::default(), eye_axes(host));
        let base = rest.len() as u32;
        let mut pos = rest.clone();
        pos.extend_from_slice(&self.surface.positions);
        let mut tris: Vec<[u32; 3]> = self
            .stitch
            .kept
            .iter()
            .map(|t| self.surface.triangles[*t].map(|v| v + base))
            .collect();
        // The strip too: from a cut loop along a lock hanging in front of the face it spans
        // over the eye.
        let strip_base = pos.len() as u32;
        pos.extend(self.stitch.strip_vertices.iter().map(|v| v.position));
        tris.extend(
            self.stitch
                .strip_triangles
                .iter()
                .map(|t| t.map(|v| v + strip_base)),
        );
        let grid = TriGrid::new(&pos, &tris);
        let dir = v3::normalize(towards);
        let hw = self.fit.head_width;
        let mut points: Vec<u32> = Vec::new();
        for p in &self.parts {
            let eyeball = matches!(p.part, Part::EyeballL | Part::EyeballR);
            if !(eyeball || p.part == Part::Skin) {
                continue;
            }
            for v in p.triangles.iter().flatten() {
                let q = rest[*v as usize];
                let near = self
                    .eye_centres
                    .iter()
                    .any(|c| v3::len(v3::sub(q, *c)) < EYE_REGION_HW * hw);
                let facing = !eyeball
                    || self.eye_centres.iter().any(|c| {
                        v3::len(v3::sub(q, *c)) < 0.2 * hw
                            && v3::dot(v3::normalize(v3::sub(q, *c)), dir) > 0.2
                    });
                if near && facing {
                    points.push(*v);
                }
            }
        }
        points.sort_unstable();
        points.dedup();
        let kept = self.stitch.kept.len();
        let covered = points
            .iter()
            .filter_map(|v| {
                let at = rest[*v as usize];
                let q = v3::add(at, v3::scale(dir, 1e-4 * hw));
                let hit = grid.ray_ahead_exact(q, dir, EYE_COVER_REACH * hw)?;
                let by = match self.stitch.kept.get(hit.triangle) {
                    Some(t) => Coverer::Host(*t),
                    None => Coverer::Strip(hit.triangle.saturating_sub(kept)),
                };
                Some(CoverHit {
                    point: at,
                    by,
                    distance: hit.distance,
                })
            })
            .collect();
        (covered, points.len())
    }

    /// The eyeball vertices a camera looking along `-towards` (from far away, `towards` points
    /// from the head to the camera) sees at `pose`: each eyeball vertex facing the camera
    /// casts a ray toward it; it is seen when no skin, eye socket or host triangle is in the
    /// way. Returns (seen, facing) over both eyeballs (the lid-closure check, FACE-02-12).
    pub fn eyeball_seen(&self, host: &Host, pose: &FacePose, towards: V3) -> (usize, usize) {
        let posed = self.posed(pose, eye_axes(host));
        let motion = self.host_motion(&posed);
        let mut pos = posed.clone();
        let base = pos.len() as u32;
        pos.extend(
            self.surface
                .positions
                .iter()
                .zip(&motion.host)
                .map(|(p, d)| v3::add(*p, *d)),
        );
        let mut tris: Vec<[u32; 3]> = Vec::new();
        for p in &self.parts {
            if matches!(p.part, Part::Skin | Part::EyeSocketL | Part::EyeSocketR) {
                tris.extend(&p.triangles);
            }
        }
        tris.extend(
            self.stitch
                .kept
                .iter()
                .map(|t| self.surface.triangles[*t].map(|v| v + base)),
        );
        let grid = TriGrid::new(&pos, &tris);
        let dir = v3::normalize(towards);
        let hw = self.fit.head_width;
        let (mut seen, mut facing) = (0usize, 0usize);
        for (k, part) in [Part::EyeballL, Part::EyeballR].into_iter().enumerate() {
            let Some(p) = self.parts.iter().find(|p| p.part == part) else {
                continue;
            };
            // The centre turns with the eye only about itself; it stays.
            let centre = self.eye_centres[k];
            let mut verts: Vec<u32> = p
                .triangles
                .iter()
                .chain(&self.corneas[k])
                .flatten()
                .copied()
                .collect();
            verts.sort_unstable();
            verts.dedup();
            for v in verts {
                let q = posed[v as usize];
                if v3::dot(v3::normalize(v3::sub(q, centre)), dir) < 0.2 {
                    continue;
                }
                facing += 1;
                let start = v3::add(q, v3::scale(dir, 1e-4 * hw));
                if grid.ray_ahead_exact(start, dir, 0.6 * hw).is_none() {
                    seen += 1;
                }
            }
        }
        (seen, facing)
    }

    /// The skin's self-crossings at `pose` and which of them a camera sees (FACE-02-15). For
    /// each crossing pair the point where the two triangles meet casts a ray toward each of
    /// `cameras` (directions from the head to the camera); it is **seen** when, for any
    /// camera, one of the two triangles faces it and nothing opaque (every insert part and the
    /// kept host) lies in the way beyond `SEEN_SKIP` (the two crossing triangles' own
    /// neighbourhood). A crossing folded inside the mouth, behind the lips, teeth or gums, or
    /// under the chin facing down is counted but not seen; a pair that crosses at rest too is
    /// marked (the pose did not make it).
    pub fn skin_crossings_seen(
        &self,
        host: &Host,
        pose: &FacePose,
        cameras: &[V3],
    ) -> Vec<CrossingSight> {
        let posed = self.posed(pose, eye_axes(host));
        let motion = self.host_motion(&posed);
        let mut pos = posed.clone();
        let base = pos.len() as u32;
        pos.extend(
            self.surface
                .positions
                .iter()
                .zip(&motion.host)
                .map(|(p, d)| v3::add(*p, *d)),
        );
        let mut tris: Vec<[u32; 3]> = Vec::new();
        for p in &self.parts {
            tris.extend(&p.triangles);
        }
        tris.extend(
            self.stitch
                .kept
                .iter()
                .map(|t| self.surface.triangles[*t].map(|v| v + base)),
        );
        let grid = TriGrid::new(&pos, &tris);
        let hw = self.fit.head_width;
        let Some(skin) = self.parts.iter().find(|p| p.part == Part::Skin) else {
            return Vec::new();
        };
        let skin = &skin.triangles;
        let same = |v: u32| self.source.get(v as usize).copied().unwrap_or(v);
        let corners = |t: [u32; 3]| t.map(|v| posed[v as usize]);
        let rest = self.posed(&FacePose::default(), eye_axes(host));
        let at_rest: std::collections::BTreeSet<(usize, usize)> =
            crate::check::crossing_pairs(&rest, skin, None, &same)
                .into_iter()
                .collect();
        // ICT's skin winds counter-clockwise seen from outside.
        let faces = |t: [u32; 3], dir: V3| {
            let c = corners(t);
            v3::dot(v3::cross(v3::sub(c[1], c[0]), v3::sub(c[2], c[0])), dir) > 0.0
        };
        crate::check::crossing_pairs(&posed, skin, None, &same)
            .into_iter()
            .filter_map(|(i, j)| {
                let (a, b) = (skin[i], skin[j]);
                let point = crate::check::crossing_point(corners(a), corners(b))?;
                let seen = cameras.iter().any(|c| {
                    let dir = v3::normalize(*c);
                    let start = v3::add(point, v3::scale(dir, SEEN_SKIP * hw));
                    (faces(a, dir) || faces(b, dir))
                        && grid.ray_ahead_exact(start, dir, 0.6 * hw).is_none()
                });
                Some(CrossingSight {
                    triangles: (a, b),
                    point,
                    seen,
                    at_rest: at_rest.contains(&(i, j)),
                })
            })
            .collect()
    }

    /// The mouth's inner parts (socket, gums and tongue, teeth) a camera sees from outside at
    /// rest (FACE-02-33): each inner vertex casts an exact ray toward each of `cameras`
    /// (directions from the head); it is **seen** when nothing drawn (every insert part, the
    /// kept host and the strip) lies in the way beyond `SEEN_SKIP` and the ray does not leave
    /// through the mouth's opening - the lip line between the corners, within
    /// [`MOUTH_OPENING_MARGIN`] (the teeth between parted lips are meant to show). The
    /// forward-only poke test misses a socket standing out behind a short jaw: seen from the
    /// side (`demolisher_cold2`).
    pub fn inner_seen_at_rest(&self, host: &Host, cameras: &[V3]) -> InnerSight {
        let rest = self.posed(&FacePose::default(), eye_axes(host));
        let base = rest.len() as u32;
        let mut pos = rest.clone();
        pos.extend_from_slice(&self.surface.positions);
        let mut tris: Vec<[u32; 3]> = self
            .parts
            .iter()
            .flat_map(|p| p.triangles.iter().copied())
            .collect();
        tris.extend(
            self.stitch
                .kept
                .iter()
                .map(|t| self.surface.triangles[*t].map(|v| v + base)),
        );
        let strip_base = pos.len() as u32;
        pos.extend(self.stitch.strip_vertices.iter().map(|v| v.position));
        tris.extend(
            self.stitch
                .strip_triangles
                .iter()
                .map(|t| t.map(|v| v + strip_base)),
        );
        // The rest of the face submesh the game draws as it is: the triangles outside the head
        // region (the neck and collar the body bones carry; `Host::shipped`'s region rule).
        let body_base = pos.len() as u32;
        tris.extend(host_outside_region(host).map(|t| t.map(|v| v + body_base)));
        pos.extend_from_slice(&host.head.positions);
        // And the head region away from the insert, which the patch leaves as it is.
        let region_base = pos.len() as u32;
        tris.extend(
            host.smooth
                .triangles
                .iter()
                .zip(&self.patched)
                .filter(|(_, p)| !**p)
                .map(|(t, _)| t.map(|v| v + region_base)),
        );
        pos.extend_from_slice(&host.smooth.positions);
        let grid = TriGrid::new(&pos, &tris);
        // The head's other drawn submeshes (beard, cap, hood): they hide what lies behind them
        // where their material and texel are opaque (`Layer::hides`); a ray passes a
        // see-through texel and goes on.
        let (layer_tris, layer_of): (Vec<[u32; 3]>, Vec<usize>) = host
            .layers
            .iter()
            .enumerate()
            .flat_map(|(k, l)| l.triangles.iter().map(move |t| (*t, k)))
            .unzip();
        let layer_grid = TriGrid::new(&host.head.positions, &layer_tris);
        let hw = self.fit.head_width;
        let layer_hides = |from: V3, dir: V3| {
            let mut origin = from;
            let mut reach = INNER_SIGHT_REACH * hw;
            for _ in 0..LAYER_PASSES {
                let Some(h) = layer_grid.ray_ahead_exact(origin, dir, reach) else {
                    return false;
                };
                let uv = layer_tris.get(h.triangle).map_or([0.0; 2], |t| {
                    let mut uv = [0.0f32; 2];
                    for (v, w) in t.iter().zip(h.bary) {
                        let c = host.head.uvs.get(*v as usize).copied().unwrap_or([0.0; 2]);
                        uv = [uv[0] + c[0] * w, uv[1] + c[1] * w];
                    }
                    uv
                });
                let hides = layer_of
                    .get(h.triangle)
                    .and_then(|k| host.layers.get(*k))
                    .is_some_and(|l| l.hides(uv));
                if hides {
                    return true;
                }
                let step = h.distance + SEEN_SKIP * hw;
                origin = v3::add(origin, v3::scale(dir, step));
                reach -= step;
                if reach <= 0.0 {
                    return false;
                }
            }
            false
        };
        let at = |k: usize| {
            LANDMARK_68
                .get(k)
                .and_then(|v| self.fit.positions.get(*v as usize))
                .copied()
                .unwrap_or([0.0; 3])
        };
        // The same landmarks on the rest pose: an orc's upper lip parts there over its painted
        // fangs (FACE-02-35), so the opening is where the lips are at rest. The rest pose has the
        // insert's own vertices, which `source` leads back to the template's (lane face166: read
        // by the template's numbers it was anywhere on the face).
        let at_rest = |k: usize| {
            LANDMARK_68
                .get(k)
                .and_then(|v| self.source.iter().position(|s| s == v))
                .and_then(|v| rest.get(v))
                .copied()
                .unwrap_or([0.0; 3])
        };
        let (left, right) = (at(48), at(54));
        let middle = v3::scale(v3::add(at(62), at(66)), 0.5);
        let forward = v3::normalize(self.forward);
        let up = v3::normalize(host.rig.frame.up);
        let across = v3::normalize(v3::sub(right, left));
        let half = 0.5 * v3::len(v3::sub(right, left));
        let margin = MOUTH_OPENING_MARGIN * hw;
        // Up from the lip line's middle: the opening reaches from the lower inner lip to the
        // upper one at rest (61-63 and 65-67), never less than the lip line itself.
        let height = |p: V3| v3::dot(v3::sub(p, middle), up);
        let top = [61, 62, 63]
            .iter()
            .map(|k| height(at_rest(*k)))
            .fold(0.0f32, f32::max);
        let bottom = [65, 66, 67]
            .iter()
            .map(|k| height(at_rest(*k)))
            .fold(0.0f32, f32::min);
        let in_opening = |q: V3| {
            let d = v3::sub(q, middle);
            let h = v3::dot(d, up);
            v3::dot(d, across).abs() <= half + margin && h <= top + margin && h >= bottom - margin
        };
        // Where a ray toward the camera crosses the plane of the lip line.
        let through_opening = |p: V3, dir: V3| {
            let behind = -v3::dot(v3::sub(p, middle), forward);
            // In front of the lip line, or just behind it in the opening (teeth in the slit,
            // seen along it from the side): the opening itself.
            if behind <= MOUTH_DEPTH_KEEP * hw && in_opening(p) {
                return true;
            }
            if behind <= 0.0 {
                return false;
            }
            let along = v3::dot(dir, forward);
            along > 1e-3 && in_opening(v3::add(p, v3::scale(dir, behind / along)))
        };
        let mut out = InnerSight::default();
        let mut worst = -1.0f32;
        for p in self.parts.iter().filter(|p| MOUTH_INNER.contains(&p.part)) {
            let mut verts: Vec<u32> = p.triangles.iter().flatten().copied().collect();
            verts.sort_unstable();
            verts.dedup();
            for v in verts {
                let q = rest[v as usize];
                out.points += 1;
                let seen = cameras.iter().any(|c| {
                    let dir = v3::normalize(*c);
                    let start = v3::add(q, v3::scale(dir, SEEN_SKIP * hw));
                    !through_opening(q, dir)
                        && grid
                            .ray_ahead_exact(start, dir, INNER_SIGHT_REACH * hw)
                            .is_none()
                        && !layer_hides(start, dir)
                });
                if seen {
                    out.seen += 1;
                    let d = v3::sub(q, middle);
                    let far = v3::len(d) / hw;
                    if far > worst {
                        worst = far;
                        out.worst = Some([
                            v3::dot(d, across) / hw,
                            v3::dot(d, up) / hw,
                            v3::dot(d, forward) / hw,
                        ]);
                    }
                }
            }
        }
        out
    }

    /// The host's motion for the insert at `posed` positions: one offset per
    /// [`Insert::surface`] vertex and per border vertex.
    pub fn host_motion(&self, posed: &[V3]) -> HostMotion {
        let host_vertices = self.surface.positions.len();
        let delta = |i: u32| {
            let i = i as usize;
            match (posed.get(i), self.positions.get(i)) {
                (Some(a), Some(b)) => v3::sub(*a, *b),
                _ => [0.0; 3],
            }
        };
        let mut host = vec![[0.0f32; 3]; host_vertices];
        for w in &self.wraps {
            let mut d = [0.0f32; 3];
            for k in 0..3 {
                d = v3::add(d, v3::scale(delta(w.corners[k]), w.bary[k]));
            }
            if let Some(slot) = host.get_mut(w.vertex as usize) {
                *slot = v3::scale(d, w.weight);
            }
        }
        let border = self.border.iter().map(|i| delta(*i)).collect();
        HostMotion { host, border }
    }

    /// The posed vertex positions.
    pub fn posed(&self, pose: &FacePose, frame: (V3, V3)) -> Vec<V3> {
        let mut out = self.positions.clone();
        for (name, w) in &pose.weights {
            if *w == 0.0 {
                continue;
            }
            if let Some(d) = self.shapes.get(name) {
                for (p, d) in out.iter_mut().zip(d) {
                    *p = v3::add(*p, v3::scale(*d, *w));
                }
            }
        }
        if pose.eye_yaw != 0.0 || pose.eye_pitch != 0.0 {
            let (up, side) = frame;
            for (k, part) in [Part::EyeballL, Part::EyeballR].into_iter().enumerate() {
                let Some(p) = self.parts.iter().find(|p| p.part == part) else {
                    continue;
                };
                let c = self.eye_centres[k];
                let mut verts: Vec<u32> = p
                    .triangles
                    .iter()
                    .chain(&self.corneas[k])
                    .flatten()
                    .copied()
                    .collect();
                verts.sort_unstable();
                verts.dedup();
                for v in verts {
                    let q = &mut out[v as usize];
                    *q = v3::rotate_about(*q, c, up, pose.eye_yaw);
                    *q = v3::rotate_about(*q, c, side, -pose.eye_pitch);
                }
            }
        }
        out
    }

    /// The insert's parts as render parts.
    pub fn picture_parts(&self, pose: &FacePose, frame: (V3, V3)) -> Vec<render::Part<'_>> {
        let posed = self.posed(pose, frame);
        let mut out = Vec::new();
        for p in &self.parts {
            let mut verts: Vec<u32> = p.triangles.iter().flatten().copied().collect();
            verts.sort_unstable();
            verts.dedup();
            let mut remap = BTreeMap::new();
            for (i, v) in verts.iter().enumerate() {
                remap.insert(*v, i as u32);
            }
            let positions: Vec<V3> = verts.iter().map(|v| posed[*v as usize]).collect();
            let uvs: Vec<[f32; 2]> = verts.iter().map(|v| self.uvs[*v as usize]).collect();
            let triangles: Vec<[u32; 3]> = p
                .triangles
                .iter()
                .map(|t| t.map(|v| remap.get(&v).copied().unwrap_or(0)))
                .collect();
            fn image_ref(b: &Bake) -> render::ImageRef<'_> {
                render::ImageRef {
                    width: b.image.width,
                    height: b.image.height,
                    rgba: &b.image.rgba,
                }
            }
            // The cavity darkens with depth behind the lips (ours: to a quarter at a tenth of
            // a head width; FACE-02-03 bakes this as ambient occlusion in G2).
            let cavity = |colour: [f32; 3]| {
                let depth = 0.1 * self.fit.head_width;
                render::Paint::Vertex(
                    verts
                        .iter()
                        .map(|v| {
                            let rest = self.positions[*v as usize];
                            let d = v3::dot(v3::sub(self.mouth, rest), self.forward);
                            let k = 1.0 - 0.75 * v3::smoothstep(0.0, depth, d);
                            colour.map(|c| c * k)
                        })
                        .collect(),
                )
            };
            let (paint, gloss) = match p.part {
                Part::Skin => (render::Paint::Texture(image_ref(&self.skin)), 0.0),
                Part::EyeballL => (render::Paint::Texture(image_ref(&self.eyes[0])), 0.8),
                Part::EyeballR => (render::Paint::Texture(image_ref(&self.eyes[1])), 0.8),
                Part::Teeth => match &self.teeth {
                    Some(b) => (render::Paint::Texture(image_ref(b)), 0.4),
                    None => (cavity([0.86, 0.83, 0.74]), 0.4),
                },
                Part::GumsTongue => (cavity([0.64, 0.31, 0.30]), 0.25),
                Part::MouthSocket => (cavity([0.26, 0.08, 0.08]), 0.1),
                _ => (render::Paint::Flat(self.socket_colour), 0.0),
            };
            let normals = if p.part == Part::Skin {
                let own = welded_normals(&posed, &self.source, &p.triangles, |_| self.forward);
                Some(
                    verts
                        .iter()
                        .map(|v| {
                            let (w, hn) = self.rim_normals[*v as usize];
                            let n = own[*v as usize];
                            if w > 0.0 {
                                v3::normalize(v3::lerp(n, hn, w))
                            } else {
                                n
                            }
                        })
                        .collect(),
                )
            } else {
                None
            };
            out.push(render::Part {
                name: p.part.label().to_string(),
                positions,
                uvs,
                triangles,
                paint,
                gloss,
                normals,
            });
        }
        out
    }
}

/// A host surface as render parts: whole (`stitch = None`, e.g. [`Host::smooth`]) or cut
/// ([`Insert::surface`] with its stitch), with the strip.
pub fn host_parts<'a>(
    s: &Surface,
    image: Option<&'a Image>,
    stitch: Option<&Stitch>,
    motion: Option<&HostMotion>,
) -> Vec<render::Part<'a>> {
    let host_off = |v: u32| {
        motion
            .and_then(|m| m.host.get(v as usize))
            .copied()
            .unwrap_or([0.0; 3])
    };
    let paint = || match image {
        Some(t) => render::Paint::Texture(render::ImageRef {
            width: t.width,
            height: t.height,
            rgba: &t.rgba,
        }),
        None => render::Paint::Flat([0.6, 0.45, 0.36]),
    };
    let all: Vec<usize> = (0..s.triangles.len()).collect();
    let kept = stitch.map_or(&all, |st| &st.kept);
    let mut positions = Vec::with_capacity(kept.len() * 3);
    let mut uvs = Vec::with_capacity(kept.len() * 3);
    let mut normals = Vec::with_capacity(kept.len() * 3);
    let mut triangles = Vec::with_capacity(kept.len());
    for &t in kept {
        let base = positions.len() as u32;
        for k in 0..3 {
            let v = s.triangles[t][k] as usize;
            positions.push(v3::add(s.positions[v], host_off(v as u32)));
            normals.push(s.normals[v]);
            uvs.push(s.corner_uv[t * 3 + k]);
        }
        triangles.push([base, base + 1, base + 2]);
    }
    let mut out = vec![render::Part {
        name: "host".into(),
        positions,
        uvs,
        triangles,
        paint: paint(),
        gloss: 0.0,
        normals: Some(normals),
    }];
    if let Some(st) = stitch {
        out.push(render::Part {
            name: "strip".into(),
            positions: st
                .strip_vertices
                .iter()
                .map(|v| {
                    let off = if v.host_vertex != u32::MAX {
                        host_off(v.host_vertex)
                    } else {
                        motion
                            .and_then(|m| m.border.get(v.border_index as usize))
                            .copied()
                            .unwrap_or([0.0; 3])
                    };
                    v3::add(v.position, off)
                })
                .collect(),
            uvs: st.strip_vertices.iter().map(|v| v.uv).collect(),
            triangles: st.strip_triangles.clone(),
            paint: paint(),
            gloss: 0.0,
            normals: Some(st.strip_vertices.iter().map(|v| v.normal).collect()),
        });
    }
    out
}

/// The frame axes the eye turn uses: (up, side).
pub fn eye_axes(host: &Host) -> (V3, V3) {
    let f = &host.rig.frame;
    let up = v3::normalize(f.up);
    let side = v3::normalize(v3::cross(up, v3::normalize(f.forward)));
    (up, side)
}

/// Keep only the triangles whose every corner is on the `keep` side of a plane (the cutaway
/// pictures).
pub fn cut_parts<'a>(
    parts: Vec<render::Part<'a>>,
    origin: V3,
    normal: V3,
) -> Vec<render::Part<'a>> {
    parts
        .into_iter()
        .map(|mut p| {
            let pos = p.positions.clone();
            p.triangles.retain(|t| {
                t.iter()
                    .all(|v| v3::dot(v3::sub(pos[*v as usize], origin), normal) <= 0.0)
            });
            p
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FACE-02-32: the lift narrows only what lies below the lip line, deep behind it; the
    /// front of the mouth and everything above keep the plain squeeze.
    #[test]
    fn the_mouth_lift_raises_only_the_deep_floor() {
        let frame = MouthFrame {
            mouth: [0.0; 3],
            forward: [0.0, 0.0, 1.0],
            up: [0.0, 1.0, 0.0],
            keep: 0.1,
            span: 0.3,
        };
        let plain = (0.8, 1.0, 1.0);
        let lifted = (0.8, 1.0, 0.5);
        // In front of `keep`: untouched by either.
        let front = [0.1, -0.2, -0.05];
        assert_eq!(frame.squeeze(front, lifted), front);
        // Deep and below: the lift halves what the plain squeeze leaves below the line.
        let floor = [0.0, -0.2, -0.5];
        let a = frame.squeeze(floor, plain);
        let b = frame.squeeze(floor, lifted);
        assert!((a[1] - -0.16).abs() < 1e-5, "{a:?}");
        assert!((b[1] - -0.08).abs() < 1e-5, "{b:?}");
        assert!((a[2] - b[2]).abs() < 1e-6 && (a[0] - b[0]).abs() < 1e-6);
        // Deep and above: the lift changes nothing.
        let roof = [0.1, 0.1, -0.5];
        assert_eq!(frame.squeeze(roof, plain), frame.squeeze(roof, lifted));
    }

    #[test]
    fn mouth_close_never_exceeds_the_jaw_and_a_blink_quiets_the_look_down() {
        let mut w = BTreeMap::new();
        w.insert("jawOpen".to_string(), 0.2);
        w.insert("mouthClose".to_string(), 0.9);
        w.insert("eyeBlink_L".to_string(), 1.0);
        w.insert("eyeLookDown_L".to_string(), 0.8);
        w.insert("eyeLookDown_R".to_string(), 0.8);
        apply_combination_rules(&mut w);
        assert!((w["mouthClose"] - 0.2).abs() < 1e-6);
        assert_eq!(w["eyeLookDown_L"], 0.0);
        assert!((w["eyeLookDown_R"] - 0.8).abs() < 1e-6);
        // No jaw: no close (the neutral lips are closed already).
        let mut w = BTreeMap::new();
        w.insert("mouthClose".to_string(), 1.0);
        apply_combination_rules(&mut w);
        assert_eq!(w["mouthClose"], 0.0);
    }

    #[test]
    fn the_lip_map_scales_the_lips_onto_the_painted_ones_and_fades_out() {
        let map = LipMap {
            host_line: [0.0; 3],
            insert: [0.06, -0.08, 0.16],
            paint: [0.03, -0.1, 0.2],
            line_gap: 0.0,
        };
        assert!(map.usable());
        // The insert's upper edge reads the painted upper edge, its corner the painted corner.
        let (a, u, w) = map.map(0.0, 0.06);
        assert!((a - 0.0).abs() < 1e-6 && (u - 0.03).abs() < 1e-6 && w == 1.0);
        let (a, u, _) = map.map(0.16, 0.0);
        assert!((a - 0.2).abs() < 1e-6 && u.abs() < 1e-6);
        // Half way down the lower lip reads half way down the painted one.
        let (_, u, _) = map.map(0.0, -0.04);
        assert!((u + 0.05).abs() < 1e-6);
        // Skin beyond an edge keeps its distance from it; far out the map is gone.
        let (_, u, w) = map.map(0.0, 0.08);
        assert!((u - 0.05).abs() < 1e-6 && w > 0.0 && w < 1.0);
        assert_eq!(map.map(0.0, 0.2).2, 0.0);
        // A painted line far from the insert's, or lips three times thinner, map nothing.
        assert!(!LipMap {
            line_gap: 0.05,
            ..map
        }
        .usable());
        assert!(!LipMap {
            paint: [0.015, -0.1, 0.2],
            ..map
        }
        .usable());
    }

    #[test]
    fn a_placed_eye_replaces_its_refine_find_and_leaves_the_other() {
        let eye = |p: V3| features::Eye {
            position: p,
            shift: 0.0,
            confidence: 5.0,
            paired: false,
        };
        // Finds 0.15 hw above the placed left eye (a brow) and on the unplaced right eye.
        let mut eyes = vec![eye([0.2, 0.15, 0.0]), eye([-0.2, 0.0, 0.0])];
        let got = place_eyes(&mut eyes, &[("eye_left", [0.2, 0.0, 0.0])], 1.0);
        assert_eq!(eyes.len(), 2);
        assert_eq!(eyes[0].position, [0.2, 0.0, 0.0]);
        assert_eq!(eyes[1].position, [-0.2, 0.0, 0.0]);
        assert!((got[0].1 - 0.15).abs() < 1e-6);
        // No find within reach: the placed eye is added.
        let mut eyes = vec![eye([-0.2, 0.0, 0.0])];
        place_eyes(&mut eyes, &[("eye_left", [0.2, 0.0, 0.0])], 1.0);
        assert_eq!(eyes.len(), 2);
        assert_eq!(eyes[1].position, [0.2, 0.0, 0.0]);
    }
}
