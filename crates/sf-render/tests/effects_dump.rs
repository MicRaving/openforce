// SPDX-License-Identifier: GPL-3.0-or-later
//! Dumps one effect's draws over time (research aid, G3 spellfx2-r39): `FX_DUMP=kind:line`
//! (e.g. `13:0`), `FX_DUMP_T=0.1,0.5,...`. Prints; skips without `SPELLFORCE_INSTALL`.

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

#[test]
fn dump_an_effect() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
        return;
    };
    let Ok(spec) = std::env::var("FX_DUMP") else {
        return;
    };
    let install = std::path::PathBuf::from(install);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let lib = EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let (k, l) = spec.split_once(':').unwrap();
    let (kind, line): (u32, u32) = (k.parse().unwrap(), l.parse().unwrap());
    let object = lib.lookup(kind, line).expect("no such effect");
    let end: f32 = std::env::var("FX_DUMP_END")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2.5);
    let times: Vec<f32> = std::env::var("FX_DUMP_T")
        .unwrap_or_else(|_| "0.1,0.5,1.0,1.5,2.0".into())
        .split(',')
        .map(|v| v.parse().unwrap())
        .collect();
    let floor = |_: f32, _: f32| 5.0;
    for t in times {
        let inst = EffectInstance {
            object,
            key: 7,
            begin: 0.0,
            end,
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
        println!("t={t}: {} draws", out.draws.len());
        for d in &out.draws {
            match d {
                Draw::Billboard {
                    centre,
                    width,
                    height,
                    colour,
                    mesh,
                    heading,
                } => println!(
                    "  B {mesh} at {:.2},{:.2},{:.2} w{width:.2} h{height:.2} yaw{heading:.2} c{:.2},{:.2},{:.2},{:.2}",
                    centre[0], centre[1], centre[2], colour[0], colour[1], colour[2], colour[3]
                ),
                Draw::Mesh { frame, colour, mesh } | Draw::Decal { frame, colour, mesh } => println!(
                    "  M {mesh} at {:.2},{:.2},{:.2} c{:.2},{:.2},{:.2},{:.2}",
                    frame.pos[0], frame.pos[1], frame.pos[2], colour[0], colour[1], colour[2], colour[3]
                ),
            }
        }
    }
}

/// Every registered effect object evaluated over its first seconds: the objects that emit draws
/// but never anything visible (every draw zero-sized or fully transparent), and any non-finite
/// number. Prints; `FX_SCAN=1` turns it on.
#[test]
fn scan_every_effect_for_invisible_or_broken_draws() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
        return;
    };
    if std::env::var_os("FX_SCAN").is_none() {
        return;
    }
    let install = std::path::PathBuf::from(install);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let lib = EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let floor = |_: f32, _: f32| 5.0;
    let mut report = String::new();
    for object in 0..lib.objects.len() {
        let mut drawn = 0usize;
        let mut visible = 0usize;
        let mut broken = 0usize;
        let (mut max_w, mut max_a) = (0.0f32, 0.0f32);
        for k in 0..30 {
            let t = k as f32 * 0.1;
            let inst = EffectInstance {
                object,
                key: 7,
                begin: 0.0,
                end: 3.0,
                power: 1.0,
                alpha: 1.0,
                kind: 0,
                line: 0,
                target: Placement::Figure(Box::new(Anchor::standing(
                    Frame::turned([100.0, 100.0, 5.0], 0.3),
                    3.0,
                ))),
                source: Some(Placement::Figure(Box::new(Anchor::standing(
                    Frame::turned([90.0, 100.0, 5.0], 0.3),
                    3.0,
                )))),
            };
            let mut out = Emitted::default();
            evaluate(&lib, &inst, t, &floor, &mut out);
            for d in &out.draws {
                drawn += 1;
                match d {
                    Draw::Billboard {
                        centre,
                        width,
                        height,
                        colour,
                        ..
                    } => {
                        if !(centre.iter().chain(colour.iter()).all(|v| v.is_finite())
                            && width.is_finite()
                            && height.is_finite())
                        {
                            broken += 1;
                        }
                        max_w = max_w.max(width.max(*height));
                        max_a = max_a.max(colour[3]);
                        if width.max(*height) > 0.02 && colour[3] > 0.02 {
                            visible += 1;
                        }
                    }
                    Draw::Mesh { colour, .. } | Draw::Decal { colour, .. } => {
                        max_a = max_a.max(colour[3]);
                        if colour[3] > 0.02 {
                            visible += 1;
                        }
                    }
                }
            }
        }
        if drawn > 0 && (visible == 0 || broken > 0) {
            report += &format!(
                "object {object}: {drawn} draws, {visible} visible, {broken} broken, max size {max_w:.3}, max alpha {max_a:.3}\n"
            );
        }
    }
    println!("{report}");
}

/// The saved effects that draw an alpha-blended billboard or a decal (EFFECT-02-17, -18), with
/// what each draws and the strongest alpha it reaches. Prints; `FX_PICTURES=1` turns it on.
#[test]
fn list_the_effects_that_blend_a_picture_on_the_screen_value() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
        return;
    };
    if std::env::var_os("FX_PICTURES").is_none() {
        return;
    }
    let install = std::path::PathBuf::from(install);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let lib = EffectLibrary::load(&|p: &str| art.read(p)).unwrap();
    let fx = sf_render::effects::EffectArt::load(&art, &lib);
    let floor = |_: f32, _: f32| 5.0;
    let place = |x: f32| {
        Placement::Figure(Box::new(Anchor::standing(
            Frame::turned([x, 100.0, 5.0], 0.3),
            1.9,
        )))
    };
    for (object, name) in lib.saved_names() {
        let mut seen = std::collections::BTreeMap::<String, f32>::new();
        for k in 0..30 {
            let inst = EffectInstance {
                object,
                key: 7,
                begin: 0.0,
                end: 3.0,
                power: 1.0,
                alpha: 1.0,
                kind: 0,
                line: 0,
                target: place(100.0),
                source: Some(place(90.0)),
            };
            let mut out = Emitted::default();
            evaluate(&lib, &inst, k as f32 * 0.1, &floor, &mut out);
            for d in &out.draws {
                let (what, mesh, alpha) = match d {
                    Draw::Billboard { mesh, colour, .. } => ("billboard", mesh, colour[3]),
                    Draw::Decal { mesh, colour, .. } => ("decal", mesh, colour[3]),
                    Draw::Mesh { .. } => continue,
                };
                let blends = fx.mesh_info(mesh).map(|m| m.0).unwrap_or_default();
                let over = blends.iter().any(|p| p.0 == sf_render::scene::Blend::Alpha);
                if alpha > 0.02 && (over || what == "decal") {
                    let kind = if over { "alpha" } else { "other blend" };
                    let most = seen.entry(format!("{what} {mesh} ({kind})")).or_default();
                    *most = most.max(alpha);
                }
            }
        }
        for (what, alpha) in seen {
            println!("PIC {name}: {what} {alpha:.2}");
        }
    }
}
