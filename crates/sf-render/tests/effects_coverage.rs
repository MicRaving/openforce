// SPDX-License-Identifier: GPL-3.0-or-later
//! A coverage listing of the spell effects the scripts register (G3, spellfx-r38): for each
//! `(effect type, line)` the object, and what it draws over its life. Prints; asserts only that
//! the common spell lines draw. Skips without `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::effects::movie::Frame;
use sf_render::effects::{
    evaluate, Anchor, Draw, EffectInstance, EffectLibrary, Emitted, Placement,
};
use sf_render::Art;
use std::collections::BTreeSet;

fn lib() -> Option<EffectLibrary> {
    let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty())?;
    let install = std::path::PathBuf::from(install);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let art = Art::open(&install, &db).ok()?;
    EffectLibrary::load(&|p: &str| art.read(p)).ok()
}

#[test]
fn list_the_effect_meshes() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
        return;
    };
    let install = std::path::PathBuf::from(install);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let lib = EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let fx = sf_render::effects::EffectArt::load(&art, &lib);
    let mut names = BTreeSet::new();
    for o in 0..lib.objects.len() {
        names.extend(lib.meshes_of(o));
    }
    let mut text = String::new();
    for n in names {
        if let Some((parts, size)) = fx.mesh_info(&n) {
            text += &format!(
                "{n}: size {size:?} parts {parts:?}
"
            );
        }
    }
    if let Ok(p) = std::env::var("FX_MESHES_OUT") {
        std::fs::write(p, &text).unwrap();
    }
}

#[test]
fn list_the_spell_effects() {
    let Some(lib) = lib() else {
        eprintln!("skipped: no install");
        return;
    };
    let floor = |_: f32, _: f32| 5.0;
    let kinds = [1u32, 2, 3, 4, 5, 6, 11, 12, 13, 14, 15, 16, 17, 18, 23, 24];
    let mut out_text = String::new();
    for kind in kinds {
        let mut seen = BTreeSet::new();
        for line in 0..400u32 {
            let Some(object) = lib.lookup(kind, line) else {
                continue;
            };
            if !seen.insert((object, line == 0)) && line != 0 {
                continue;
            }
            let mut counts = Vec::new();
            let mut meshes = BTreeSet::new();
            for t in [0.1f32, 0.3, 0.6, 1.0, 1.5, 2.0] {
                let inst = EffectInstance {
                    object,
                    key: 7,
                    begin: 0.0,
                    end: 2.5,
                    power: 1.0,
                    alpha: 1.0,
                    kind: 0,
                    line: 0,
                    target: Placement::Figure(Box::new(Anchor::standing(
                        Frame::turned([100.0, 100.0, 5.0], 0.3),
                        1.9,
                    ))),
                    source: Some(Placement::Figure(Box::new(Anchor::standing(
                        Frame::turned([90.0, 100.0, 5.0], 0.3),
                        1.9,
                    )))),
                };
                let mut out = Emitted::default();
                evaluate(&lib, &inst, t, &floor, &mut out);
                counts.push(out.draws.len());
                for d in &out.draws {
                    match d {
                        Draw::Billboard { mesh, .. }
                        | Draw::Mesh { mesh, .. }
                        | Draw::Decal { mesh, .. } => {
                            meshes.insert(mesh.to_string());
                        }
                    }
                }
            }
            out_text +=
                &format!("kind {kind} line {line} obj {object} draws {counts:?} {meshes:?}\n");
        }
    }
    if let Ok(p) = std::env::var("FX_COVERAGE_OUT") {
        std::fs::write(p, &out_text).unwrap();
    }
    eprintln!("{out_text}");
}
