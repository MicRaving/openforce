// SPDX-License-Identifier: GPL-3.0-or-later
//! The visual cue of a spell line (EFFECT-01): the effect library the shipped
//! `object/object_effect_*.lua` scripts build, keyed by `(effect type, line)`.
//!
//! The cue is **data in the install**: the scripts register an effect object per record type and
//! line (`SpellEffect{...}`), each a tree of elements (billboards, decals, meshes, skins, sub
//! objects, lights) around a particle movie whose tracks carry colours, counts, sizes and
//! timings (EFFECT-01-01..-05). A mod may shadow a script (MODS §4); the editor reads the
//! install's library and does not write effect Lua yet, so the panel is read-only.
//!
//! What is **not** data: the record type and the moment a spell produces it are the handler's
//! rule in `sf-game` (SPELL-01-10, T2), and the drawing of an emitted element is the renderer
//! (RENDER-01). The panel says which is which.

use std::path::Path;

use sf_data::Database;
use sf_render::effects::library::{ObjectId, SPELL_CAST, SPELL_HIT, SPELL_RESOLVE};
use sf_render::effects::movie::{Dim, Play, Shape, Spin, TrackId, TrackKind, Trail};
use sf_render::effects::{EffectLibrary, Element};

/// Record types the engine's spell handlers emit; a line's cue is looked up by this and the
/// line id (0 is the type's default; EFFECT-01-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CueKind {
    /// `kGdEffect*` (consts.rs, registered at 0x006905C5).
    pub value: u32,
    pub label: &'static str,
    /// Which spell moment produces the record.
    pub when: &'static str,
}

/// The record types a spell line can show, in the order the panel lists them.
pub const KINDS: &[CueKind] = &[
    CueKind {
        value: SPELL_CAST,
        label: "cast",
        when: "while the caster winds up (job 103)",
    },
    CueKind {
        value: SPELL_RESOLVE,
        label: "resolve",
        when: "when the slot's handler first acts",
    },
    CueKind {
        value: SPELL_HIT,
        label: "hit (a figure)",
        when: "a hit record on its target",
    },
    CueKind {
        value: 2,
        label: "hit (the world)",
        when: "an area mark on the ground",
    },
    CueKind {
        value: 4,
        label: "damage over time",
        when: "each tick of a lasting damage spell",
    },
    CueKind {
        value: 11,
        label: "resisted",
        when: "the resist roll refuses the hit",
    },
    CueKind {
        value: 12,
        label: "resolve (self)",
        when: "the caster is the target",
    },
];

/// The cue of one line for one record type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cue {
    pub kind: u32,
    pub label: &'static str,
    /// The effect object the library resolves (`(kind, line)`, else `(kind, 0)`).
    pub object: Option<ObjectId>,
    /// The line has no object of its own: the type's default is shown.
    pub default: bool,
}

/// One indented line of an effect object's description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueLine {
    pub depth: u8,
    pub text: String,
}

/// Load the install's effect library. This runs the shipped scripts once; it is the renderer's
/// own loader and needs the install's paks (`Art::open`).
pub fn load(install: &Path, db: &Database) -> Result<EffectLibrary, String> {
    let art = crate::install::open_art(install, db).map_err(|e| e.to_string())?;
    EffectLibrary::load(&|path: &str| art.read(path))
}

/// The cue objects of a spell line, one entry per [`KINDS`] member.
pub fn cues(library: &EffectLibrary, line: u16) -> Vec<Cue> {
    let line = u32::from(line);
    KINDS
        .iter()
        .map(|kind| {
            let own = library.lookup(kind.value, line);
            let default = library.lookup(kind.value, 0);
            Cue {
                kind: kind.value,
                label: kind.label,
                object: own,
                default: own.is_some() && own == default,
            }
        })
        .collect()
}

/// The when-rule of a cue kind.
pub fn when(kind: u32) -> &'static str {
    KINDS
        .iter()
        .find(|k| k.value == kind)
        .map_or("", |k| k.when)
}

/// A cue kind's word ("hit (a figure)"), or "cue" for a kind the list does not name.
pub fn label(kind: u32) -> &'static str {
    KINDS
        .iter()
        .find(|k| k.value == kind)
        .map_or("cue", |k| k.label)
}

/// The effect a line's record type names in the register file: the line's own registration, else
/// the type's default (line 0). `None` when no registration names an effect object (an engine
/// `RegisterEffect` without a name, or no cue at all). `editable` is not required: a read-only
/// registration's effect can still be previewed and shown in the Effects editor (UX-16).
pub fn effect_name(regs: &[crate::luadata::cue::Reg], line: u16, kind: u32) -> Option<String> {
    regs.iter()
        .find(|reg| reg.kind == kind && reg.line == u32::from(line))
        .or_else(|| regs.iter().find(|reg| reg.kind == kind && reg.line == 0))
        .and_then(|reg| reg.name.clone())
}

/// Describe one effect object and its tree: the object's restrictions, its movie and each
/// element. The walk is bounded in depth and length (a sub-object chain cannot stall a frame).
pub fn object_lines(library: &EffectLibrary, object: ObjectId) -> Vec<CueLine> {
    let mut out = Vec::new();
    walk(library, object, 0, &mut out);
    out
}

const MAX_DEPTH: u8 = 4;
const MAX_LINES: usize = 160;

fn walk(library: &EffectLibrary, object: ObjectId, depth: u8, out: &mut Vec<CueLine>) {
    if depth > MAX_DEPTH || out.len() >= MAX_LINES {
        return;
    }
    let Some(entry) = library.objects.get(object) else {
        push(out, depth, format!("object #{object}: not in the library"));
        return;
    };
    push(
        out,
        depth,
        format!(
            "object #{object}: {}, radius {:.2}, bone {}",
            restrictions(entry.restriction),
            entry.radius,
            entry.bone
        ),
    );
    if let Some(movie_id) = entry.movie {
        if let Some(movie) = library.movies.get(movie_id) {
            push(
                out,
                depth + 1,
                format!(
                    "movie: {} particles, {} transform track{}",
                    movie.particles,
                    movie.transforms.len(),
                    crate::ui::widgets::plural_suffix(movie.transforms.len())
                ),
            );
            for (role, track) in [
                ("colour", movie.colour),
                ("target colour", movie.target_colour),
                ("count factor", movie.numbers),
                ("choose", movie.choose),
                ("global trail", movie.global_trail),
            ] {
                if let Some(track) = track {
                    if let Some(text) = track_text(library, track) {
                        push(out, depth + 2, format!("{role}: {text}"));
                    }
                }
            }
            for track in &movie.transforms {
                if let Some(text) = track_text(library, *track) {
                    push(out, depth + 2, text);
                }
                if out.len() >= MAX_LINES {
                    return;
                }
            }
        }
    }
    for element in &entry.elements {
        if out.len() >= MAX_LINES {
            return;
        }
        match element {
            Element::Billboard(mesh) => push(
                out,
                depth + 1,
                format!("billboard {mesh} (a camera-facing mesh)"),
            ),
            Element::Decal(mesh) => push(out, depth + 1, format!("decal {mesh} (on the ground)")),
            Element::Mesh(mesh) => push(out, depth + 1, format!("mesh {mesh}")),
            Element::Skin(mesh) => push(out, depth + 1, format!("skin {mesh} (animated)")),
            Element::Light(light) => push(
                out,
                depth + 1,
                format!(
                    "light {:.2}..{:.2}, ambient {}, directed {}",
                    light.near,
                    light.far,
                    rgb(light.ambient),
                    rgb(light.directed)
                ),
            ),
            Element::Sub(other) => {
                push(out, depth + 1, format!("sub-object #{other}"));
                walk(library, *other, depth + 2, out);
            }
        }
    }
}

fn push(out: &mut Vec<CueLine>, depth: u8, text: String) {
    if out.len() < MAX_LINES {
        out.push(CueLine { depth, text });
    }
}

/// A track's role and its timing, as the panel shows it.
fn track_text(library: &EffectLibrary, id: TrackId) -> Option<String> {
    let track = library.tracks.get(id)?;
    let body = match &track.kind {
        TrackKind::Rotation { from, to, spin } => format!(
            "rotation [{}] -> [{}] ({})",
            quat(*from),
            quat(*to),
            spin_name(*spin)
        ),
        TrackKind::Translation { from, to } => {
            format!("translation {} -> {}", vec3(*from), vec3(*to))
        }
        TrackKind::Scale { from, to } => format!("scale {} -> {}", vec3(*from), vec3(*to)),
        TrackKind::Colour { from, to } => {
            format!("colour {} -> {}", rgba(*from), rgba(*to))
        }
        TrackKind::Float { from, to } => format!("value {from} -> {to}"),
        TrackKind::Table { points } => format!(
            "path table of {} point{}",
            points.len(),
            crate::ui::widgets::plural_suffix(points.len())
        ),
        TrackKind::Choose => "chooses one element".to_string(),
        TrackKind::Sound { id } => format!("sound cue {id}"),
        TrackKind::Other => "sound or mesh animation".to_string(),
    };
    let timing = &track.timing;
    let trail = match timing.trail {
        Trail::Off => String::new(),
        Trail::Constant(v) => format!(", trail {v}"),
        Trail::Variable(t) => format!(", trail from track {t}"),
    };
    Some(format!(
        "{body} [{}..{} s, {}, {}, {}{trail}]",
        timing.start,
        timing.end,
        play_name(timing.play),
        shape_name(timing.shape),
        dim_name(timing.dim)
    ))
}

fn restrictions(bits: u32) -> String {
    use sf_render::effects::library::restriction as r;
    let names = [
        (r::WORLD, "world"),
        (r::BONE, "bone"),
        (r::FLOOR, "floor"),
        (r::OBJECT, "object"),
        (r::RESET_ROTATION, "reset rotation"),
        (r::AIM, "aim"),
        (r::PROJECTILE, "projectile"),
        (r::SPAN, "span"),
        (r::SWAP, "swap"),
        (r::TINT_TARGET, "tint target"),
    ];
    let listed: Vec<&str> = names
        .iter()
        .filter(|(bit, _)| bits & bit != 0)
        .map(|(_, name)| *name)
        .collect();
    if listed.is_empty() {
        "no restriction".to_string()
    } else {
        listed.join("|")
    }
}

fn play_name(play: Play) -> &'static str {
    match play {
        Play::Once => "once",
        Play::Looped => "looped",
        Play::Bounce => "bounce",
        Play::Clamped => "clamped",
        Play::Stretched => "stretched",
        Play::Continuous => "continuous",
    }
}

fn shape_name(shape: Shape) -> &'static str {
    match shape {
        Shape::Linear => "linear",
        Shape::Cosine => "cosine",
        Shape::Sine => "sine",
        Shape::Parabola => "parabola",
        Shape::NegParabola => "neg-parabola",
        Shape::Random => "random",
    }
}

fn dim_name(dim: Dim) -> &'static str {
    match dim {
        Dim::Time => "time",
        Dim::Particle => "particle",
        Dim::Power => "power",
        Dim::TimeToEnd => "time to end",
        Dim::TimeScaled => "scaled time",
        Dim::TimeAbsolute => "absolute time",
        Dim::Random => "random",
        Dim::TargetSize => "target size",
        Dim::Player => "player colour",
    }
}

fn spin_name(spin: Spin) -> &'static str {
    match spin {
        Spin::Far => "far way",
        Spin::Near => "near way",
        Spin::AsIs => "as the quaternions stand",
    }
}

fn vec3(v: [f32; 3]) -> String {
    format!("({:.2}, {:.2}, {:.2})", v[0], v[1], v[2])
}

fn quat(q: [f32; 4]) -> String {
    format!("{:.2}, {:.2}, {:.2}, {:.2}", q[0], q[1], q[2], q[3])
}

fn rgba(c: [f32; 4]) -> String {
    format!("({:.2}, {:.2}, {:.2}, {:.2})", c[0], c[1], c[2], c[3])
}

fn rgb(c: [f32; 3]) -> String {
    format!("({:.2}, {:.2}, {:.2})", c[0], c[1], c[2])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn install() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    /// The shipped effect scripts build the library EFFECT-01-01 cites, and a spell line
    /// resolves to objects whose tree the panel can describe within its bounds.
    #[test]
    fn the_install_builds_the_spell_cue_library() {
        let Some(install) = install() else {
            println!("skip: the corpus is absent");
            return;
        };
        let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let library = match load(&install, &db) {
            Ok(library) => library,
            Err(e) => {
                println!("skip: {e}");
                return;
            }
        };
        assert!(
            library.objects.len() > 2000,
            "objects: {}",
            library.objects.len()
        );
        assert!(
            library.movies.len() > 1500,
            "movies: {}",
            library.movies.len()
        );
        assert!(
            library.tracks.len() > 4000,
            "tracks: {}",
            library.tracks.len()
        );

        // Fireburst (line 1) has a cue for at least one record type, and every cue it has
        // describes to a bounded number of lines.
        let cues = cues(&library, 1);
        assert_eq!(cues.len(), KINDS.len());
        let resolved = cues.iter().filter(|c| c.object.is_some()).count();
        assert!(resolved >= 1, "line 1 resolves no cue");
        for cue in cues.iter().filter(|c| c.object.is_some()) {
            let lines = object_lines(&library, cue.object.unwrap_or(0));
            assert!(!lines.is_empty(), "cue {} has no description", cue.kind);
            assert!(lines.len() <= MAX_LINES);
            assert!(lines.iter().any(|l| l.text.starts_with("object #")));
        }
    }

    #[test]
    fn a_cue_list_is_one_entry_per_kind() {
        let library = EffectLibrary::default();
        let empty = cues(&library, 18);
        assert_eq!(empty.len(), KINDS.len());
        assert!(empty.iter().all(|c| c.object.is_none() && !c.default));
        assert_eq!(when(SPELL_CAST), "while the caster winds up (job 103)");
        assert_eq!(when(9999), "");
    }

    /// The effect name comes from the line's own registration, else the type's default one; a
    /// registration without a name answers nothing (UX-16's effect link).
    #[test]
    fn the_effect_name_prefers_the_lines_registration_then_the_default() {
        use crate::luadata::cue::Reg;
        let regs = [
            Reg {
                kind: SPELL_HIT,
                line: 0,
                name: Some("DefaultHit".to_string()),
                field: Some("hit"),
                editable: false,
            },
            Reg {
                kind: SPELL_HIT,
                line: 18,
                name: Some("PainHit".to_string()),
                field: Some("hit"),
                editable: true,
            },
            Reg {
                kind: SPELL_CAST,
                line: 18,
                name: None,
                field: None,
                editable: false,
            },
        ];
        assert_eq!(
            effect_name(&regs, 18, SPELL_HIT).as_deref(),
            Some("PainHit")
        );
        assert_eq!(
            effect_name(&regs, 19, SPELL_HIT).as_deref(),
            Some("DefaultHit"),
            "another line uses the type's default registration"
        );
        assert_eq!(effect_name(&regs, 18, SPELL_CAST), None);
        assert_eq!(effect_name(&regs, 18, SPELL_RESOLVE), None);
    }
}
