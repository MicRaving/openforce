// SPDX-License-Identifier: GPL-3.0-or-later
//! One head, end to end (FACE-02-17, ours): the sources read from the install, the fit, the
//! quality gate, the export and the packing, as one library call for `sfkit face.insert`.
//!
//! The host is made from the sources' bytes ([`Host::from_bytes`], read from the mounted
//! install, mods included); nothing is staged on disk. Nothing here writes into the game
//! folder: the caller does,
//! with [`HeadResult::glb`] and [`SourceHashes`] for its manifest.

use std::path::Path;

use sf_core::error::{Error, ErrorKind, R};
use sf_face::track::fnv1a64;
use sf_face::v3;

use crate::export::{self, GameHost};
use crate::fit::FitOptions;
use crate::host::{texture_stem, Host};
use crate::ict::Template;
use crate::insert::{self, eye_axes, FacePose, Insert, Paint};
use crate::pack::{self, PackOptions};

/// The version of the whole chain (fit, gate, export, pack). Bump it whenever a change in any
/// module alters what a head looks like: every head is then converted again.
/// 2: the border's fine snap (FACE-02-18).
/// 3: the host patch's outer edge without split points (FACE-02-19).
/// 4: the chin bump on both sides and measured lips (FACE-02-21).
/// 5: the rim snap re-fitted where it folds the jaw's path (FACE-02-22).
/// 6: eyes beside the nose's base searched again, host geometry in front kept (FACE-02-24).
/// 7: the rim band untangled at rest by a membrane taper (FACE-02-25).
/// 8: the mouth's inner parts narrowed behind the incisors where they poke out (FACE-02-25).
/// 9: stand-off host islands inside the face removed (FACE-02-25).
/// 10: the bake - painted irises and whites, clean nostrils and lips, no stray paint (FACE-02-30).
/// 11: an eye the override places is the painted eye every lookup starts from (FACE-02-31).
/// 12: the painted mouth places the mouth landmarks and the lips carry its paint (FACE-02-31).
/// 13: the mouth's inner parts lifted below the lip line where narrowing alone pokes (FACE-02-32).
/// 14: warm painted whites, the strip zipped by angle and painted from the skin it replaces,
/// the rig check after an override's edits (FACE-02-34).
/// 15: the skin trimmed where the host face has no surface (caps, bare throats; FACE-02-33).
/// 16: the mouth's inner parts fitted until no camera sees them from outside at rest (FACE-02-33).
/// 17: the mouth seen past the head's other submeshes where they are opaque, and through the
/// lips' opening at rest (FACE-02-33).
/// 18: face-region triangles the alpha test discards are no surface (the stepped heads' fringe
/// cards, FACE-02-38).
/// 19: the stitch walks the cut border undirected, whole through mixed winding and pinches
/// (`stitch::cut_loops`, FACE-02-38).
/// 20: the iris search takes the warm white where the white test found no iris between whites;
/// a painted row of bared teeth off the rig's lips is the mouth, its lips part over it
/// (`orc::bare_painted_mouth`, FACE-02-38).
/// 21: the fit reads the head region at the source mesh's PN density, not at the figure
/// quality's (3 or 4 segments), so a head is fitted and gated the same either way
/// (`host::Host::fit`, FACE-02-40).
/// 22: the eyeballs' iris and sclera follow the painted eye's own colour where the white-beside
/// search finds no distinct iris (`eyepaint`, FACE-02-49).
/// 23: the red ponytail's mouth seal and the lower lid lift (FACE-02-51).
/// 24: the lower lip's top takes the painted lower lip, not the inner lip's tone (FACE-02-52).
/// 25: the iris read over the samples' brightness band with their saturation, and the drawn
/// iris lifted by its pattern's mean (FACE-02-52).
/// 26: both painted eyes found together, whole lip lines, solid black and glowing eyes, lash
/// lines, the lip seal and the jaw give way where they push skin through skin (FACE-02-53 to -56).
/// 27: the lower lash line is thinner and the elf heads' eyes follow their painted slant
/// (FACE-02-64); both changed the heads while the number stayed 26. A head whose wall-time budget
/// ran out on a loaded machine is waited for again at the drain (FACE-02-REST). A pack stamped
/// 26 still plays: the game reads no fitter version, only the setup compares it.
/// 28: the head is cut out of its own model (version 3, FACE-02-72) with the cut gate's mouth
/// check and the lead's approval table; `Skin::open` strict lip-line corners, inner parts and the
/// pocket clamped behind the face, lids lifted over painted eye white (FACE-02-72).
pub const FITTER_VERSION: u32 = 28;

/// The manifest's tool tag of a face insert.
pub fn tool_tag() -> String {
    format!("faceinsert/{FITTER_VERSION}.{}", pack::PACK_VERSION)
}

/// The gate's thresholds (ours, FACE-02-12/-15; the same as the batch's in `examples/g0.rs`).
pub const MAX_LANDMARK_RMS: f32 = 0.035;
pub const MAX_RIM_GAP: f32 = 0.005;
pub const MAX_BLINK_SEEN: usize = 5;
pub const MAX_PIERCE: f32 = 0.002;
pub const MAX_POKE: f32 = 0.02;
/// The share of the eye regions kept host geometry or the stitch strip may hide from the front
/// (ours, FACE-02-24: londlonghair2's strip over the eye 0.44, lacktail's 0.25; heads
/// without anything over the eyes 0).
pub const MAX_EYE_COVER: f32 = 0.1;
/// The mouth's inner points a camera may see from outside at rest, past the opening
/// (FACE-02-33).
pub const MAX_INNER_SEEN: usize = 0;

fn fail(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Io).context(msg.into())
}

/// Everything a head is made from, as bytes.
#[derive(Clone, Debug, Default)]
pub struct HeadSources {
    pub stem: String,
    pub msb: Vec<u8>,
    pub bsi: Vec<u8>,
    pub bor: Vec<u8>,
    /// The face texture: (name without `.dds`, bytes).
    pub texture: Option<(String, Vec<u8>)>,
    /// The textures of the head's other submeshes (beard, cap, hair; FACE-02-33): (name
    /// without `.dds`, bytes), by name, each once.
    pub layers: Vec<(String, Vec<u8>)>,
    /// `models_hd/<stem>.glb`, when the game draws the HD mesh.
    pub hd: Option<Vec<u8>>,
    /// The player's override of the mesh's rig (`faces/overrides/<stem>.json`).
    pub user_override: Option<String>,
}

/// Read a head's sources: `read` answers a virtual path (`skinning/b20/<stem>.msb`) with its
/// bytes (the mounted install); `hd` and `user_override` come from the game folder.
pub fn gather(
    stem: &str,
    read: &dyn Fn(&str) -> Option<Vec<u8>>,
    hd: Option<Vec<u8>>,
    user_override: Option<String>,
) -> R<HeadSources> {
    let need = |p: String| read(&p).ok_or_else(|| fail(format!("{p} not in the install")));
    let msb = need(format!("skinning/b20/{stem}.msb"))?;
    let bsi = need(format!("skinning/b20/{stem}.bsi"))?;
    let bor = need(format!("animation/{stem}.bor"))?;
    // The face texture's name, as the host loader will look for it, and the other head
    // submeshes' textures (FACE-02-33: they hide the mouth's inside where opaque).
    let (texture, layers) = {
        let m = sf_assets::MsbDocument::parse(&msb).map_err(|e| fail(format!("msb: {e}")))?;
        let b = sf_assets::BsiDocument::parse(&bsi).map_err(|e| fail(format!("bsi: {e}")))?;
        let o = sf_assets::BorDocument::parse(&bor).map_err(|e| fail(format!("bor: {e}")))?;
        let head = sf_face::head::HeadMesh::extract(&m, &b, &o);
        let texture = head
            .face_texture
            .map(|n| texture_stem(&n).to_ascii_lowercase())
            .and_then(|n| read(&format!("texture/{n}.dds")).map(|bytes| (n, bytes)));
        let mut names: Vec<String> = head
            .submeshes
            .iter()
            .filter(|(s, _, _)| Some(*s) != head.face_submesh)
            .filter_map(|(s, _, _)| m.material_texture_name(*s))
            .map(|n| texture_stem(&n).to_ascii_lowercase())
            .collect();
        names.sort();
        names.dedup();
        let layers = names
            .into_iter()
            .filter_map(|n| read(&format!("texture/{n}.dds")).map(|bytes| (n, bytes)))
            .collect();
        (texture, layers)
    };
    Ok(HeadSources {
        stem: stem.to_string(),
        msb,
        bsi,
        bor,
        texture,
        layers,
        hd,
        user_override,
    })
}

/// The hash of each source of a head (FNV-1a 64; 0 for a source that is absent).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceHashes {
    pub msb: u64,
    pub hd: u64,
    pub texture: u64,
    /// The rig's inputs beyond the mesh and texture: FACE-01's finder version.
    pub rig: u64,
    /// The built-in and the player's override of the mesh.
    pub overrides: u64,
    pub template: u64,
    pub fitter: String,
    /// How the head is cut out of its own model ([`crate::cut::lines_hash`]); 0: it is not.
    pub cut: u64,
}

impl SourceHashes {
    /// `cut` as in [`Settings::cut`].
    pub fn of(src: &HeadSources, template: u64, cut: bool) -> SourceHashes {
        let builtin = format!(
            "{:?}",
            sf_face::overrides::built_in(&src.stem).ok().flatten()
        );
        let user = src.user_override.as_deref().unwrap_or("");
        SourceHashes {
            msb: fnv1a64(&[src.msb.as_slice(), &src.bsi, &src.bor].concat()),
            hd: src.hd.as_deref().map_or(0, fnv1a64),
            texture: src.texture.as_ref().map_or(0, |t| fnv1a64(&t.1))
                ^ src
                    .layers
                    .iter()
                    .fold(0, |h, (n, b)| h ^ fnv1a64(&[n.as_bytes(), b].concat())),
            rig: fnv1a64(sf_face::convert::rig_tool().as_bytes()),
            overrides: fnv1a64(format!("{builtin}\n{user}").as_bytes()),
            // FACE-02-27: an orc's template is the variant (its own version).
            template: crate::orc::template_hash(&src.stem, template),
            fitter: tool_tag(),
            cut: if cut {
                crate::cut::lines_hash(&src.stem)
            } else {
                0
            },
        }
    }

    /// One hash over all of them (the manifest's `source_hash`).
    pub fn combined(&self) -> u64 {
        fnv1a64(self.describe().as_bytes())
    }

    /// The hashes as one line (the manifest's note).
    pub fn describe(&self) -> String {
        let mut line = format!(
            "msb {:016x} hd {:016x} tex {:016x} rig {:016x} ovr {:016x} tpl {:016x} {}",
            self.msb, self.hd, self.texture, self.rig, self.overrides, self.template, self.fitter
        );
        // Only where it applies: the heads made the other way stay current.
        if self.cut != 0 {
            line.push_str(&format!(" cut {:016x}", self.cut));
        }
        line
    }
}

/// The template's identity: its neutral mesh's bytes and the size of every other file it reads.
pub fn template_hash(ict: &Path) -> u64 {
    let mut text = String::new();
    let neutral = std::fs::read(ict.join("generic_neutral_mesh.obj")).unwrap_or_default();
    text.push_str(&format!("neutral {:016x}\n", fnv1a64(&neutral)));
    let mut names: Vec<String> = (0..100).map(|k| format!("identity{k:03}.obj")).collect();
    names.extend(crate::ict::EXPRESSIONS.iter().map(|e| format!("{e}.obj")));
    names.push("vertex_indices.json".into());
    for n in names {
        let len = std::fs::metadata(ict.join(&n)).map_or(0, |m| m.len());
        text.push_str(&format!("{n} {len}\n"));
    }
    fnv1a64(text.as_bytes())
}

/// The quality gate's numbers and verdict (FACE-02-12/-13/-15; the S0 gate of the scaling
/// assessment: all automatic checks).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gate {
    pub landmark_rms: f32,
    pub rim: f32,
    /// Eyeball points seen through closed lids (three cameras), straight and gaze down.
    pub blink_seen: usize,
    pub blink_down_seen: usize,
    pub pierce: f32,
    /// Skin crossings the jaw makes that a camera sees (jaw 1 and 0.6), and all of them.
    pub jaw_crossings: usize,
    pub jaw_total: usize,
    pub poke: f32,
    /// The share of the eye regions host geometry or the strip hides from the front.
    pub eye_cover: f32,
    /// The mouth's inner points a camera sees from outside at rest (FACE-02-33).
    pub inner_seen: usize,
    pub rig_failed: bool,
    /// The failed checks, in a fixed order; empty when the head passes.
    pub fails: Vec<&'static str>,
}

impl Gate {
    pub fn passed(&self) -> bool {
        self.fails.is_empty()
    }

    /// `pass` or `fail: rim,jaw-crossing`.
    pub fn verdict(&self) -> String {
        if self.passed() {
            "pass".into()
        } else {
            format!("fail: {}", self.fails.join(","))
        }
    }

    /// A fit that left a non-finite number in the insert (seen on low-poly hosts without an HD
    /// mesh: the whole template came back NaN). Nothing about it can be measured or drawn.
    pub fn is_degenerate(ins: &Insert) -> bool {
        !ins.stats.fit.landmark_rms.is_finite()
            || !ins.stats.fit.rim_after.is_finite()
            || ins.positions.iter().flatten().any(|c| !c.is_finite())
    }

    /// The verdict of a degenerate insert: failed as `degenerate`, without the measurements
    /// (each would compare NaN, and NaN passes every `>` check).
    pub fn degenerate(host: &Host, ins: &Insert) -> Gate {
        Gate {
            landmark_rms: ins.stats.fit.landmark_rms,
            rim: ins.stats.fit.rim_after,
            rig_failed: host.rig_repair.failed,
            fails: vec!["degenerate"],
            ..Gate::default()
        }
    }

    /// Measure an insert.
    pub fn measure(host: &Host, ins: &Insert) -> Gate {
        let s = &ins.stats;
        let f = v3::normalize(host.rig.frame.forward);
        let (_, side) = eye_axes(host);
        let cams = crate::lids::eye_cameras(f, side);
        let mut blink = FacePose::default();
        blink.weights.insert("eyeBlink_L".into(), 1.0);
        blink.weights.insert("eyeBlink_R".into(), 1.0);
        let blink_seen: usize = cams
            .iter()
            .map(|c| ins.eyeball_seen(host, &blink, *c).0)
            .sum();
        // FACE-02-13: closed with the gaze down, as the driver hands it over.
        let mut down = blink.clone();
        for e in ["_L", "_R"] {
            down.weights.insert(format!("eyeLookDown{e}"), 0.8);
        }
        insert::apply_combination_rules(&mut down.weights);
        down.eye_pitch = -0.55 * sf_face::synth::gaze_hold(1.0);
        let blink_down_seen: usize = cams
            .iter()
            .map(|c| ins.eyeball_seen(host, &down, *c).0)
            .sum();
        let pierce = s
            .eyeball_fix
            .iter()
            .map(|e| e.pierce_after)
            .fold(0.0f32, f32::max);
        // FACE-02-15: crossings a camera sees at jaw 1 and 0.6.
        let mut jaw_total = 0;
        let mut jaw_crossings = 0;
        for w in [1.0f32, 0.6] {
            let mut pose = FacePose::one("jawOpen", w);
            pose.weights.insert("mouthClose".into(), 0.0);
            let sights = ins.skin_crossings_seen(host, &pose, &cams);
            jaw_total += sights.len();
            if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
                for s in sights.iter().filter(|c| c.counts()) {
                    let d = v3::sub(s.point, host.rig.landmarks.mouth_centre.pos);
                    let hw = host.rig.head_width;
                    eprintln!(
                        "jaw crossing at {w}: {:?} aside {:.3} up {:.3} ahead {:.3} of the mouth",
                        s.triangles,
                        v3::dot(d, side) / hw,
                        v3::dot(d, v3::normalize(host.rig.frame.up)) / hw,
                        v3::dot(d, v3::normalize(f)) / hw
                    );
                }
            }
            jaw_crossings += sights.iter().filter(|c| c.counts()).count();
        }
        if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
            // FACE-02-32 B: the skin's crossings at rest and in a smile, and how many are seen.
            let of = |pose: &FacePose| {
                let c = ins.skin_crossings_seen(host, pose, &cams);
                (c.len(), c.iter().filter(|c| c.seen).count())
            };
            let mut where_: std::collections::BTreeMap<(i32, i32), (usize, usize)> =
                std::collections::BTreeMap::new();
            for s in ins.skin_crossings_seen(host, &FacePose::default(), &cams) {
                let d = v3::sub(s.point, host.rig.landmarks.mouth_centre.pos);
                let at =
                    |a: [f32; 3]| (v3::dot(d, a) / host.rig.head_width / 0.05).round() as i32 * 5;
                let e = where_
                    .entry((at(v3::normalize(host.rig.frame.up)), at(side)))
                    .or_default();
                e.0 += 1;
                e.1 += usize::from(s.seen);
            }
            eprintln!("rest crossings by (up, aside) in 0.01 head widths: {where_:?}");
            eprintln!(
                "crossings (all, seen): rest {:?}, mouthSmile_L {:?}, mouthPress_L {:?}",
                of(&FacePose::default()),
                of(&FacePose::one("mouthSmile_L", 1.0)),
                of(&FacePose::one("mouthPress_L", 1.0))
            );
        }
        let poke = s.poke.iter().map(|p| p.1.max(p.2)).fold(0.0f32, f32::max);
        let eye_cover = {
            let (covered, total) = ins.eye_region_covered(host, f);
            covered as f32 / total.max(1) as f32
        };
        let mut g = Gate {
            landmark_rms: s.fit.landmark_rms,
            rim: s.fit.rim_after,
            blink_seen,
            blink_down_seen,
            pierce,
            jaw_crossings,
            jaw_total,
            poke,
            eye_cover,
            inner_seen: ins
                .inner_seen_at_rest(host, &insert::inner_cameras(f, side))
                .seen,
            rig_failed: host.rig_repair.failed,
            fails: Vec::new(),
        };
        let checks = [
            ("landmarks", g.landmark_rms > MAX_LANDMARK_RMS),
            ("rim", g.rim > MAX_RIM_GAP),
            ("blink", g.blink_seen > MAX_BLINK_SEEN),
            ("blink-down", g.blink_down_seen > MAX_BLINK_SEEN),
            ("pierce", g.pierce > MAX_PIERCE),
            ("jaw-crossing", g.jaw_crossings > 0),
            ("poke", g.poke > MAX_POKE),
            ("eye-cover", g.eye_cover > MAX_EYE_COVER),
            ("mouth-seen", g.inner_seen > MAX_INNER_SEEN),
            ("rig", g.rig_failed),
        ];
        g.fails = checks.iter().filter(|c| c.1).map(|c| c.0).collect();
        g
    }
}

/// How to run a head.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Skin by the closest host vertex instead of the interpolated surface (comparison only).
    pub nearest_weights: bool,
    /// Pack (decimate and quantise, head asset version 2); `None` writes the full version 1.
    pub pack: Option<PackOptions>,
    /// Write the export even when the gate fails (review builds).
    pub keep_failed: bool,
    /// Make the read-back picture (neutral, jawOpen, blink; front and three-quarter).
    pub picture: bool,
    /// Cut the head out of its own model where lines say how ([`crate::cut`], FACE-02-72), instead
    /// of writing the fitted face. Off until the heads made here are judged.
    pub cut: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            nearest_weights: false,
            pack: Some(PackOptions::default()),
            keep_failed: false,
            picture: false,
            cut: false,
        }
    }
}

/// What became of one head.
#[derive(Clone, Debug, Default)]
pub struct HeadResult {
    pub stem: String,
    /// `None` when the head could not be fitted at all ([`HeadResult::error`]).
    pub gate: Option<Gate>,
    /// The asset's bytes: when the gate passed (or `keep_failed`) and it read back.
    pub glb: Option<Vec<u8>>,
    pub error: Option<String>,
    /// Vertices of the full export and of the written file.
    pub full_vertices: usize,
    pub vertices: usize,
    /// GPU bytes of the written head (vertices, indices, morph entries; textures apart).
    pub gpu_bytes: usize,
    pub texture_bytes: usize,
    pub notes: String,
    pub seconds: f32,
    /// The read-back picture (PNG), when asked.
    pub picture: Option<Vec<u8>>,
    /// The head ran over its time budget ([`run_with_budget`]) and was given up.
    pub timed_out: bool,
}

impl HeadResult {
    /// The manifest's reason line: the verdict, or why nothing was made.
    pub fn verdict(&self) -> String {
        if self.timed_out {
            return "fail: timeout".into();
        }
        match (&self.error, &self.gate) {
            (Some(e), _) => format!("error: {e}"),
            (None, Some(g)) => g.verdict(),
            (None, None) => "error: no gate".into(),
        }
    }
}

/// Fit, check, export and pack one head. Never panics on its sources: a head that cannot be
/// made comes back with [`HeadResult::error`].
pub fn run(template: &Template, src: &HeadSources, settings: &Settings) -> HeadResult {
    let started = std::time::Instant::now();
    let mut out = HeadResult {
        stem: src.stem.clone(),
        ..HeadResult::default()
    };
    if let Err(e) = run_into(template, src, settings, &mut out) {
        out.error = Some(e.to_string());
    }
    out.seconds = started.elapsed().as_secs_f32();
    out
}

/// Ours: the fit starts from the eye distance; two eye targets closer than this (head widths)
/// give it no scale to start from.
pub const MIN_EYE_DISTANCE_HW: f32 = 0.05;

/// Why a host cannot be fitted, found before the fit (cheap: the rig's frame and the landmark
/// targets). `None` when it can.
pub fn unfittable(template: &Template, host: &Host) -> Option<String> {
    let finite = |p: v3::V3| p.iter().all(|c| c.is_finite());
    let hw = host.rig.head_width;
    if !hw.is_finite() || hw <= 0.0 {
        return Some(format!("head width {hw}"));
    }
    if !host.smooth.positions.iter().copied().all(finite) || host.smooth.triangles.is_empty() {
        return Some("host surface empty or not finite".into());
    }
    let rotation = crate::fit::frame_rotation(host);
    if !rotation.iter().all(|r| finite(*r)) {
        return Some("rig frame not finite".into());
    }
    let grid = crate::surface::TriGrid::new(&host.smooth.positions, &host.smooth.triangles);
    let lms = crate::fit::landmarks(template, host, &rotation, &grid, &mut Vec::new());
    if let Some(l) = lms.iter().find(|l| !finite(l.target)) {
        return Some(format!("landmark {} not finite", l.name));
    }
    let (Some(a), Some(b)) = (lms.get(7), lms.get(8)) else {
        return Some("too few landmarks".into());
    };
    let eyes = v3::len(v3::sub(a.target, b.target)) / hw;
    if eyes < MIN_EYE_DISTANCE_HW {
        return Some(format!("eye targets {eyes:.4} head widths apart"));
    }
    let start = start_rms(template, &rotation, &lms) / hw;
    (start > MAX_START_RMS_HW)
        .then(|| format!("{RIG_MISFIT}: landmarks {start:.3} head widths from the best placement"))
}

/// The reason a head is refused when its rig is no face the template can be placed on.
pub const RIG_MISFIT: &str = "rig-misfit";
/// Ours (FACE-02-18): the landmark RMS of the template placed by scale and position alone (the
/// rig's rotation), head widths, above which the head is refused before the fit. Over the 166
/// rigged heads: at most 0.115 on a passing head and 0.196 on any (FACE-02-18).
pub const MAX_START_RMS_HW: f32 = 0.25;

/// The weighted landmark RMS (model units) of the template's landmarks placed by the best
/// scale and translation under `rotation`: how far the rig's landmarks are from any upright
/// template placement before the identity modes and the field bend it.
pub fn start_rms(
    template: &Template,
    rotation: &crate::field::M3,
    lms: &[crate::fit::Landmark],
) -> f32 {
    let x0 = template.neutral();
    let pts: Vec<(v3::V3, v3::V3, f32)> = lms
        .iter()
        .map(|l| {
            let mut m = [0.0f32; 3];
            for v in &l.ict {
                if let Some(p) = x0.get(*v as usize) {
                    m = v3::add(m, *p);
                }
            }
            let m = v3::scale(m, 1.0 / l.ict.len().max(1) as f32);
            (crate::field::mul_v(rotation, m), l.target, l.weight)
        })
        .collect();
    let w: f32 = pts.iter().map(|p| p.2).sum::<f32>().max(1e-9);
    let ca = v3::scale(
        pts.iter()
            .fold([0.0; 3], |s, p| v3::add(s, v3::scale(p.0, p.2))),
        1.0 / w,
    );
    let cb = v3::scale(
        pts.iter()
            .fold([0.0; 3], |s, p| v3::add(s, v3::scale(p.1, p.2))),
        1.0 / w,
    );
    let (mut num, mut den) = (0.0f32, 0.0f32);
    for (a, b, wt) in &pts {
        let (da, db) = (v3::sub(*a, ca), v3::sub(*b, cb));
        num += wt * v3::dot(da, db);
        den += wt * v3::dot(da, da);
    }
    let s = (num / den.max(1e-12)).max(0.0);
    let sq: f32 = pts
        .iter()
        .map(|(a, b, wt)| {
            let d = v3::sub(v3::add(cb, v3::scale(v3::sub(*a, ca), s)), *b);
            wt * v3::dot(d, d)
        })
        .sum();
    (sq / w).sqrt()
}

/// Ours: the time one head may take in a batch (the slowest passing head took 50 s on 4
/// threads); a head over it is waited for once more at the batch's drain
/// ([`run_head`], [`HeadOutcome::Deferred`]; FACE-02-REST) and failed only then.
pub const HEAD_BUDGET: std::time::Duration = std::time::Duration::from_secs(120);

/// Run `work` on its own thread and wait at most `budget` for it. `None` when it did not
/// finish in time: the thread is then left behind (Rust cannot stop a thread) and ends with the
/// process; the caller moves on.
pub fn with_budget<T: Send + 'static>(
    budget: std::time::Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (send, receive) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("face-head".into())
        .spawn(move || {
            let _ = send.send(work());
        });
    if spawned.is_err() {
        return None;
    }
    receive.recv_timeout(budget).ok()
}

/// [`run`] within `budget`: a head that takes longer comes back failed (`timeout`) and never
/// holds up the caller.
pub fn run_with_budget(
    template: std::sync::Arc<Template>,
    src: HeadSources,
    settings: Settings,
    budget: std::time::Duration,
) -> HeadResult {
    match run_head(template, src, settings, budget) {
        HeadOutcome::Ready(r) => r,
        HeadOutcome::Deferred(d) => d.wait(),
    }
}

/// What [`run_head`] did with one head.
pub enum HeadOutcome {
    /// The head finished within the budget.
    Ready(HeadResult),
    /// The head's wall-time budget ran out. Its thread keeps running (Rust cannot stop a
    /// thread); the caller collects it with [`DeferredHead::wait`] when the rest of the batch
    /// is done, instead of dropping it (FACE-02-REST: the budget exists so one runaway head -
    /// hours on a degenerate host before the pre-fit check - never hangs the run; it must not
    /// drop a head that only ran slow because the machine was loaded. Normal play shows a head
    /// when its fit arrives, and so does the drain).
    Deferred(DeferredHead),
}

/// A head still fitting on its own thread.
pub struct DeferredHead {
    stem: String,
    budget: std::time::Duration,
    receive: std::sync::mpsc::Receiver<HeadResult>,
}

impl DeferredHead {
    /// The head's stem.
    pub fn stem(&self) -> &str {
        &self.stem
    }

    /// Waits once more, the budget again: the head has already had `budget` of wall time while
    /// the batch went on, so on a machine merely loaded the second window is generous; a head
    /// that is genuinely runaway (the budget's real purpose) is failed here, twice over.
    pub fn wait(self) -> HeadResult {
        self.receive
            .recv_timeout(self.budget)
            .unwrap_or_else(|_| HeadResult {
                stem: self.stem.clone(),
                error: Some(format!(
                    "over the time budget of {} s twice (the drain waited in vain)",
                    self.budget.as_secs()
                )),
                seconds: self.budget.as_secs_f32() * 2.0,
                timed_out: true,
                ..HeadResult::default()
            })
    }
}

/// Spawns `run` for the head on its own thread and waits `budget` of wall time. A head still
/// running comes back as [`HeadOutcome::Deferred`], never as a dropped `timeout` result.
pub fn run_head(
    template: std::sync::Arc<Template>,
    src: HeadSources,
    settings: Settings,
    budget: std::time::Duration,
) -> HeadOutcome {
    let stem = src.stem.clone();
    let (send, receive) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("face-head".into())
        .spawn(move || {
            let _ = send.send(run(&template, &src, &settings));
        });
    if spawned.is_err() {
        return HeadOutcome::Ready(HeadResult {
            error: Some("the head thread could not be spawned".into()),
            ..HeadResult::default()
        });
    }
    match receive.recv_timeout(budget) {
        Ok(r) => HeadOutcome::Ready(r),
        Err(_) => HeadOutcome::Deferred(DeferredHead {
            stem,
            budget,
            receive,
        }),
    }
}

/// The host a head is fitted to, as [`run`] makes it from the sources; `notes` gets what was
/// changed on the way.
pub fn host_of(src: &HeadSources, notes: &mut String) -> R<Host> {
    let mut host = Host::from_bytes(
        &src.stem,
        &src.msb,
        &src.bsi,
        &src.bor,
        src.texture.as_ref().map(|(_, bytes)| bytes.as_slice()),
        None,
    )?;
    host.set_layer_textures(&|name| {
        src.layers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, b)| b.clone())
    });
    // FACE-02-22: the player's override is applied (it was only hashed before).
    if let Some(text) = &src.user_override {
        if let Err(e) = host.set_user_override(text) {
            notes.push_str(&format!("player override not applied ({e})\n"));
        }
    }
    if let Some(hd) = &src.hd {
        if let Err(e) = host.use_hd(hd, &format!("{}.glb", src.stem)) {
            notes.push_str(&format!("no HD host ({e}); the shipped mesh\n"));
        }
    }
    // FACE-02-55: the mouth goes onto the painted lip line where the finder missed it.
    if let Some((moved, off)) = crate::lipline::placed(&host) {
        host = moved;
        notes.push_str(&format!(
            "mouth moved {off:+.3} head widths onto the painted lip line (FACE-02-55)\n"
        ));
    }
    // FACE-02-38: a painted row of bared teeth off the rig's lips is the mouth; the gate
    // measures the host the insert was built on.
    if let Some(moved) = crate::orc::bare_painted_mouth(&host) {
        host = moved;
        notes.push_str("mouth moved onto the painted row of bared teeth (FACE-02-38)\n");
    }
    Ok(host)
}

fn run_into(
    template: &Template,
    src: &HeadSources,
    settings: &Settings,
    out: &mut HeadResult,
) -> R<()> {
    let t0 = std::time::Instant::now();
    let trace = |what: &str| {
        if std::env::var_os("OPENFORCE_FACE_TRACE").is_some() {
            eprintln!(
                "face {}: {what} at {:.1} s",
                src.stem,
                t0.elapsed().as_secs_f32()
            );
        }
    };
    let host = host_of(src, &mut out.notes)?;
    trace(&format!(
        "host loaded (head width {}, {} fitted triangles, rig repair failed {})",
        host.rig.head_width,
        host.smooth.triangles.len(),
        host.rig_repair.failed
    ));
    // FACE-02-27: orcs and trolls are fitted with the orc variant of the template.
    let variant = crate::orc::variant_for(&src.stem, template);
    let template = variant.as_ref().unwrap_or(template);
    if let Some(why) = unfittable(template, &host) {
        trace(&format!("unfittable: {why}"));
        out.gate = Some(Gate {
            rig_failed: host.rig_repair.failed,
            fails: vec![if why.starts_with(RIG_MISFIT) {
                RIG_MISFIT
            } else {
                "degenerate"
            }],
            ..Gate::default()
        });
        out.notes.push_str(&format!("unfittable: {why}\n"));
        return Ok(());
    }
    trace("landmarks checked");
    // FACE-02-35: an orc whose snarl the closed lips cannot follow rests open.
    let ins = if variant.is_some() {
        let options = FitOptions::default();
        crate::orc::build(template, &host, &options, Paint::Texture, MAX_LANDMARK_RMS).0
    } else {
        insert::build(template, &host, &FitOptions::default(), Paint::Texture)
    };
    trace(&format!(
        "fitted (landmark rms {})",
        ins.stats.fit.landmark_rms
    ));
    if let (true, Some(spec)) = (settings.cut, crate::cut::spec(&src.stem)) {
        return cut_into(spec, src, &host, &ins, settings, out);
    }
    let mut gate = if Gate::is_degenerate(&ins) {
        Gate::degenerate(&host, &ins)
    } else {
        Gate::measure(&host, &ins)
    };
    filter_approved(&src.stem, &mut gate, &mut out.notes);
    trace("gate measured");
    let passed = gate.passed();
    out.gate = Some(gate);
    if !passed && !settings.keep_failed {
        return Ok(());
    }
    // The game draws the HD mesh only when the host was fitted to it.
    let hd_used = (ins.host_version.source == crate::host::HostSource::Hd)
        .then_some(src.hd.as_deref())
        .flatten();
    let game = GameHost::new(&host, hd_used, &src.bor)?;
    let exported = export::export(&host, &ins, &game, &src.stem, settings.nearest_weights);
    out.notes.push_str(&exported.notes);
    out.full_vertices = exported.asset.vertex_count();
    trace("exported");
    let bytes = match &settings.pack {
        Some(options) => {
            let packed = pack::pack(&exported, options)?;
            out.notes.push_str(&packed.notes);
            packed.glb
        }
        None => sf_face::head_asset::write_glb(&exported.asset)?,
    };
    trace("packed");
    let back = export::check_readback(&bytes, &game)?;
    trace("read back");
    out.vertices = back.vertex_count();
    out.gpu_bytes = pack::gpu_bytes(&back);
    out.texture_bytes = back
        .textures
        .iter()
        .map(|t| t.width as usize * t.height as usize * 4)
        .sum();
    if settings.picture {
        let poses: [&[&str]; 3] = [&[], &["jawOpen"], &["eyeBlink_L", "eyeBlink_R"]];
        out.picture = Some(export::readback_picture(&back, &game, &host, &poses, 420).to_png()?);
    }
    out.glb = Some(bytes);
    Ok(())
}

/// What one cut head may cost (lead's ruling 2026-12-27; FACE-02-72): morph entries, bytes of its
/// file, and bytes of its morph buffer on the GPU (32 an entry, 8 a morphed corner). A head above
/// them is written and listed, never dropped silently or made worse.
pub const MAX_CUT_ENTRIES: usize = 450_000;
pub const MAX_CUT_FILE: usize = 5_000_000;
pub const MAX_CUT_MORPH: usize = 15 << 20;

/// Which of the limits a cut head breaks.
fn cut_gate(entries: usize, file: usize, morph: usize) -> Gate {
    let checks = [
        ("cut-entries", entries > MAX_CUT_ENTRIES),
        ("cut-file-size", file > MAX_CUT_FILE),
        ("cut-morph-buffer", morph > MAX_CUT_MORPH),
    ];
    Gate {
        fails: checks.iter().filter(|c| c.1).map(|c| c.0).collect(),
        ..Gate::default()
    }
}

/// Clear the gate failures the lead approved for this head only, naming them in the notes
/// (FACE-02-72: the approval table in `sf_face::approvals`; no limit is widened).
fn filter_approved(stem: &str, gate: &mut Gate, notes: &mut String) {
    let approved: Vec<&'static str> = gate
        .fails
        .iter()
        .copied()
        .filter(|f| sf_face::approvals::approved(stem, f))
        .collect();
    if approved.is_empty() {
        return;
    }
    gate.fails
        .retain(|f| !sf_face::approvals::approved(stem, f));
    for f in approved {
        if let Some(reason) = sf_face::approvals::reason(stem, f) {
            notes.push_str(&format!("approved {f}: {reason}\n"));
        }
    }
}

/// The head cut out of its own model (FACE-02-72). The fitted face only lends it its motion, so the
/// gate, which asks how well that face sits in the host, does not judge it: the lines were read
/// and every head looked at, one by one.
fn cut_into(
    spec: &crate::cut::Spec,
    src: &HeadSources,
    host: &Host,
    ins: &Insert,
    settings: &Settings,
    out: &mut HeadResult,
) -> R<()> {
    let hd = src.hd.as_deref();
    let hd = hd.ok_or_else(|| fail("no converted model: the shipped head stays"))?;
    if Gate::is_degenerate(ins) {
        out.gate = Some(Gate::degenerate(host, ins));
        return Ok(());
    }
    let mesh = sf_assets::gltf::read_glb(hd)?;
    let game = GameHost::new(host, Some(hd), &src.bor)?;
    let fit = export::export(host, ins, &game, &src.stem, false);
    let face_name = src.texture.as_ref().map(|t| t.0.as_str());
    let pictures: Vec<Option<crate::cut::Picture<'_>>> = mesh
        .submeshes
        .iter()
        .map(|s| {
            let name = texture_stem(s.texture.as_deref()?).to_ascii_lowercase();
            if Some(name.as_str()) == face_name {
                return Some(crate::cut::Picture {
                    image: host.texture.as_ref()?,
                    cuts_out: host.face_alpha_tested,
                });
            }
            let named = |l: &&crate::host::Layer| l.texture_name.as_ref() == Some(&name);
            let layer = host.layers.iter().find(named)?;
            Some(crate::cut::Picture {
                image: layer.texture.as_ref()?,
                cuts_out: layer.blend <= 2,
            })
        })
        .collect();
    let asset = crate::cut::make_with(
        &src.stem,
        spec,
        &mesh,
        &pictures,
        &fit,
        crate::cut::CutOptions::final_cuts(),
    )?;
    let reference = crate::cut::make_with(
        &src.stem,
        spec,
        &mesh,
        &pictures,
        &fit,
        crate::cut::CutOptions::before_cuts(),
    )?;
    out.full_vertices = asset.vertex_count();
    let bytes = sf_face::head_asset::write_glb_packed(&asset)?;
    let back = export::check_readback(&bytes, &game)?;
    out.vertices = back.vertex_count();
    out.gpu_bytes = pack::gpu_bytes(&back);
    let texels = |t: &sf_face::head_asset::HeadTexture| t.width as usize * t.height as usize;
    out.texture_bytes = back.textures.iter().map(texels).sum::<usize>() * 4;
    let entries: usize = back.all_targets().map(|t| t.deltas.len()).sum();
    out.notes.push_str(&format!(
        "cut out of its own model (FACE-02-72): {} corners, {} triangles, {entries} morph entries\n",
        back.vertex_count(),
        back.triangle_count()
    ));
    let morph = pack::morph_bytes(&back);
    out.notes.push_str(&format!(
        "file {:.2} MB, morph buffer {:.2} MB\n",
        bytes.len() as f64 / 1e6,
        morph as f64 / 1e6
    ));
    let mut gate = cut_gate(entries, bytes.len(), morph);
    let mouth = crate::cut::gate::mouth_check(&asset, &mesh, &reference);
    gate.fails.extend(mouth.fails.iter().copied());
    filter_approved(&src.stem, &mut gate, &mut out.notes);
    out.notes.push_str(&format!(
        "mouth check a {}: jaw 0.51 bad {:>3} (ref {:>3}), jaw 1.00 bad {:>3} (ref {:>3}); max area diff {:.1}%, outline {:.1}%\n",
        if mouth.fails.is_empty() { "OK" } else { "FAIL" },
        mouth.now.iter().filter(|v| v.jaw < 0.8).map(|v| v.bad()).max().unwrap_or(0),
        mouth.reference.iter().filter(|v| v.jaw < 0.8).map(|v| v.bad()).max().unwrap_or(0),
        mouth.now.iter().filter(|v| v.jaw > 0.8).map(|v| v.bad()).max().unwrap_or(0),
        mouth.reference.iter().filter(|v| v.jaw > 0.8).map(|v| v.bad()).max().unwrap_or(0),
        100.0 * mouth.now.iter().zip(&mouth.reference).map(|(a, b)| {
            (a.mouth_area() as f64 - b.mouth_area() as f64).abs() / b.mouth_area().max(1) as f64
        }).fold(0.0f64, f64::max),
        100.0 * mouth.now.iter().zip(&mouth.reference).map(|(a, b)| {
            (a.covered_px as f64 - b.covered_px as f64).abs() / b.covered_px.max(1) as f64
        }).fold(0.0f64, f64::max),
    ));
    let passed = gate.passed();
    // A head over the size limits is written and listed (its verdict names the limit), not
    // dropped silently; only a real gate failure (check a) keeps it out.
    let hard_failed = gate.fails.iter().any(|f| !f.starts_with("cut-"));
    out.gate = Some(gate);
    if settings.picture {
        let shown = crate::cut::as_primitives(&back, &mesh, &pictures);
        let poses: [&[&str]; 3] = [&[], &["jawOpen"], &["eyeBlink_L", "eyeBlink_R"]];
        out.picture = Some(export::readback_picture(&shown, &game, host, &poses, 420).to_png()?);
    }
    if passed || settings.keep_failed || !hard_failed {
        out.glb = Some(bytes);
    }
    Ok(())
}

/// Read a head's sources from an unpacked corpus folder and the HD folder (the examples and
/// the corpus tests; the game's tool reads the mounted install).
pub fn gather_from_corpus(corpus: &Path, stem: &str, hd_dir: Option<&Path>) -> R<HeadSources> {
    let read = |p: &str| std::fs::read(corpus.join(p)).ok();
    let hd = hd_dir.and_then(|d| std::fs::read(d.join(format!("{stem}.glb"))).ok());
    gather(stem, &read, hd, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn work_within_the_budget_comes_back() {
        assert_eq!(with_budget(Duration::from_secs(10), || 7), Some(7));
    }

    #[test]
    fn work_over_the_budget_is_given_up_without_waiting() {
        let started = std::time::Instant::now();
        let r = with_budget(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_secs(3));
            1
        });
        assert_eq!(r, None);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_timed_out_head_is_failed_as_timeout() {
        let r = HeadResult {
            stem: "x".into(),
            error: Some("over the time budget of 120 s".into()),
            timed_out: true,
            ..HeadResult::default()
        };
        assert_eq!(r.verdict(), "fail: timeout");
    }

    #[test]
    fn a_degenerate_gate_fails_whatever_its_numbers() {
        let g = Gate {
            landmark_rms: f32::NAN,
            fails: vec!["degenerate"],
            ..Gate::default()
        };
        assert!(!g.passed());
        assert_eq!(g.verdict(), "fail: degenerate");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod cut_tests {
    use super::*;

    #[test]
    fn a_head_is_made_again_when_its_lines_or_the_way_change() {
        let src = |stem: &str| HeadSources {
            stem: stem.into(),
            ..HeadSources::default()
        };
        let head = src("figure_hero_male_head_bald");
        let (off, on) = (
            SourceHashes::of(&head, 1, false),
            SourceHashes::of(&head, 1, true),
        );
        assert_eq!(off.cut, 0);
        assert!(!off.describe().contains(" cut "), "{}", off.describe());
        assert_ne!(off.combined(), on.combined());
        let other = SourceHashes::of(&src("figure_hero_male_head_stern_grey"), 1, true);
        assert_ne!(on.cut, other.cut, "lines of its own");
        // A figure without lines is made as before.
        let none = src("figure_animal_wolf");
        assert_eq!(
            SourceHashes::of(&none, 1, true),
            SourceHashes::of(&none, 1, false)
        );
    }

    #[test]
    fn a_head_above_a_limit_fails_by_name() {
        assert!(cut_gate(MAX_CUT_ENTRIES, MAX_CUT_FILE, MAX_CUT_MORPH).passed());
        let all = cut_gate(MAX_CUT_ENTRIES + 1, MAX_CUT_FILE + 1, MAX_CUT_MORPH + 1);
        assert_eq!(
            all.verdict(),
            "fail: cut-entries,cut-file-size,cut-morph-buffer"
        );
    }
}
