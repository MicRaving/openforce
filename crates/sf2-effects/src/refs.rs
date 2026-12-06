// SPDX-License-Identifier: GPL-3.0-or-later
//! The references an effect names, and how each is resolved against an install.
//!
//! Four kinds appear in the shipped files (`SF2-EFFECTS.md`, SF2-FX-REFS):
//!
//! * an element's `resource`: a **texture** for `Emitter`/`Satellite`/`Billboard`/`Decal`
//!   (`std_particles.dds`), a **model** for `Mesh`/`AnimatedMesh` (`ME_Spirale.drs`);
//! * an `AnimatedMesh`'s `anim`: an `.ska` clip (`./addon1/gfx/effects/…ska`);
//! * an embedded `Effect` element's `file`: the sub-effect it was copied from (only interesting
//!   when `embedded="0"`, which Gold never writes);
//! * a `SoundFilename` static: the effect's **sound set** XML (`base/sound/04_spells/…xml`).
//!
//! The names are written loosely: bare (`std_particles.dds`), prefixed
//! (`base/gfx/effects/std_particles.dds`), with either slash style, sometimes with a build machine's
//! absolute path in front (`\project\spellforce2\main\redist\base\gfx\effects\…`). [`candidate_paths`]
//! lists the forms a mount lookup should try, in order, and the corpus test counts which form hits.

use crate::model::{Effect, Element, ElementKind};

/// What an effect names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RefKind {
    /// A texture (a particle, billboard or decal map).
    Texture,
    /// A model (a `.drs` mesh or animated mesh).
    Model,
    /// A clip (`AnimatedMesh`'s `anim`).
    Animation,
    /// A sound set XML.
    Sound,
    /// A sub-effect XML named by an `Effect` element.
    SubEffect,
    /// A resource on a kind this crate does not know.
    Unknown,
}

impl RefKind {
    /// A short name for reports.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Texture => "texture",
            Self::Model => "model",
            Self::Animation => "animation",
            Self::Sound => "sound",
            Self::SubEffect => "sub-effect",
            Self::Unknown => "unknown",
        }
    }
}

/// One reference, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// What kind of file it points at.
    pub kind: RefKind,
    /// The value exactly as the file spells it.
    pub name: String,
}

/// Every reference an effect names, in depth-first order.
#[must_use]
pub fn references(effect: &Effect) -> Vec<Reference> {
    let mut out = Vec::new();
    for element in effect.elements() {
        collect_element(element, &mut out);
    }
    for statik in effect.statics() {
        if statik.kind == "SoundFilename" && !statik.value.is_empty() {
            out.push(Reference {
                kind: RefKind::Sound,
                name: statik.value.clone(),
            });
        }
    }
    out
}

fn collect_element(element: &Element, out: &mut Vec<Reference>) {
    if let Some(resource) = element.resource() {
        let kind = match element.kind {
            ElementKind::Emitter | ElementKind::Satellite | ElementKind::Billboard => {
                RefKind::Texture
            }
            ElementKind::Decal => RefKind::Texture,
            ElementKind::Mesh | ElementKind::AnimatedMesh => RefKind::Model,
            ElementKind::Effect => RefKind::SubEffect,
            ElementKind::Light | ElementKind::Unknown(_) => RefKind::Unknown,
        };
        out.push(Reference {
            kind,
            name: resource.to_string(),
        });
    }
    if let Some(anim) = element.anim() {
        out.push(Reference {
            kind: RefKind::Animation,
            name: anim.to_string(),
        });
    }
    if element.kind == ElementKind::Effect {
        if let Some(file) = element.file() {
            // An embedded effect carries its body inline; the file is a note of its origin, so it
            // only counts as a reference when the body is *not* inline.
            if !element.embedded() {
                out.push(Reference {
                    kind: RefKind::SubEffect,
                    name: file.to_string(),
                });
            }
        }
    }
}

/// Where the install may keep a referenced file, in the order a lookup should try.
///
/// The names are written loosely: bare (`std_particles.dds`), prefixed
/// (`base/gfx/effects/std_particles.dds`), with either slash style, or with a build machine's
/// absolute path in front (`\project\spellforce2\main\redist\base\gfx\effects\…`). A mount lookup
/// only ever sees a normalised, lower-case, backslash path.
#[must_use]
pub fn candidate_paths(reference: &Reference) -> Vec<String> {
    let mut out = Vec::new();
    let normalised = normalise(&reference.name);
    let base = basename(&normalised).to_string();
    match reference.kind {
        RefKind::Texture | RefKind::Model | RefKind::Animation | RefKind::SubEffect => {
            push_unique(&mut out, normalised.clone());
            for dir in ["base/gfx/effects/", "addon1/gfx/effects/"] {
                push_unique(&mut out, format!("{dir}{base}"));
            }
            if reference.kind == RefKind::Model && !base.to_ascii_lowercase().ends_with(".drs") {
                push_unique(&mut out, format!("base/gfx/effects/{base}.drs"));
                push_unique(&mut out, format!("addon1/gfx/effects/{base}.drs"));
            }
            if reference.kind == RefKind::Texture && !base.contains('.') {
                push_unique(&mut out, format!("base/gfx/effects/{base}.dds"));
            }
        }
        RefKind::Sound | RefKind::Unknown => {
            push_unique(&mut out, normalised);
            push_unique(&mut out, format!("base/sound/{base}"));
        }
    }
    out
}

/// `\` → `/`, drop a leading `./`, and cut a build machine's prefix at the last `base/` or
/// `addon1/` in the name.
fn normalise(name: &str) -> String {
    let mut text = name.replace('\\', "/");
    while text.starts_with("./") {
        text = text.trim_start_matches("./").to_string();
    }
    for root in ["base/", "addon1/"] {
        if let Some(at) = text.rfind(root) {
            if at > 0 {
                text = text[at..].to_string();
            }
            return text;
        }
    }
    text
}

/// The last path segment.
fn basename(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

fn push_unique(out: &mut Vec<String>, value: String) {
    if !value.is_empty() && !out.contains(&value) {
        out.push(value);
    }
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
    use crate::parse;

    #[test]
    fn a_bare_texture_tries_the_effects_folders() {
        let reference = Reference {
            kind: RefKind::Texture,
            name: "std_particles.dds".to_string(),
        };
        let paths = candidate_paths(&reference);
        assert_eq!(
            paths,
            vec![
                "std_particles.dds",
                "base/gfx/effects/std_particles.dds",
                "addon1/gfx/effects/std_particles.dds"
            ]
        );
    }

    #[test]
    fn a_build_machine_prefix_is_cut() {
        let reference = Reference {
            kind: RefKind::Texture,
            name: r"\project\spellforce2\main\redist\base\gfx\effects\std_particles.dds"
                .to_string(),
        };
        assert_eq!(
            candidate_paths(&reference).first().map(String::as_str),
            Some("base/gfx/effects/std_particles.dds")
        );
    }

    #[test]
    fn a_model_gets_its_extension() {
        let reference = Reference {
            kind: RefKind::Model,
            name: "ME_Spirale".to_string(),
        };
        assert!(candidate_paths(&reference)
            .iter()
            .any(|path| path == "base/gfx/effects/ME_Spirale.drs"));
    }

    #[test]
    fn references_come_out_of_the_tree() {
        let text = r#"<Effect name="x">
  <Static type="SoundFilename" value="base/sound/04_spells/a.xml" />
  <Element type="Emitter" resource="p.dds" particles="3" name="e">
    <Element type="Mesh" resource="ME_Spirale.drs" name="m" />
    <Element type="AnimatedMesh" resource="AM.drs" anim="./addon1/gfx/effects/x.ska" name="a" />
  </Element>
</Effect>"#;
        let effect = parse::parse(text.as_bytes(), None).expect("parsed");
        let refs = references(&effect);
        assert_eq!(refs.len(), 5, "sound, emitter, mesh, model clip");
        assert!(refs.iter().any(|r| r.kind == RefKind::Sound));
        assert!(refs.iter().any(|r| r.kind == RefKind::Model));
        assert!(refs.iter().any(|r| r.kind == RefKind::Animation));
        assert!(refs.iter().any(|r| r.kind == RefKind::Texture));
    }
}
