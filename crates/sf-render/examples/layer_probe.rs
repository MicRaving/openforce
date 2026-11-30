// SPDX-License-Identifier: GPL-3.0-or-later
//! Layers of one submesh of a figure and how far they pass through each other in a clip.
//! `layer_probe` with `SPELLFORCE_INSTALL`; `UNIT=1377` (default), `SUB=<n>` (the figure
//! mesh's submesh index, default the one `layer_fix` names), `CLIP=talk`. A tool, not a gate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_render::layer_fix;
use sf_render::{Art, FigureModel, HeroLook};
use std::path::PathBuf;

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let unit: u16 = std::env::var("UNIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1377);
    let figure = sf_game::Figure {
        owner: 0,
        unit_id: unit,
        ..sf_game::Figure::default()
    };
    let recipe = art.dress(&figure, HeroLook::default()).unwrap();
    println!("meshes {:?}", recipe.meshes);
    let model = FigureModel::load(&art, &recipe).unwrap();
    let sub: usize = std::env::var("SUB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1);
    let layers = layer_fix::layers_of(&model.mesh, sub);
    for (i, l) in layers.iter().enumerate() {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for &v in &l.vertices {
            let p = model.mesh.vertices[v as usize].position;
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        println!(
            "layer {i}: {} verts {} tris box {:.3?}..{:.3?}",
            l.vertices.len(),
            l.triangles,
            lo,
            hi
        );
    }
    if std::env::var_os("GAPS").is_some() {
        for (a, b) in [(0, 4), (4, 0), (1, 5), (5, 1), (0, 3), (1, 2)] {
            let g = layer_fix::gaps(&model.mesh, &layers[a], &layers[b]);
            let q = |f: f32| {
                g.get(((g.len() as f32) * f) as usize)
                    .copied()
                    .unwrap_or(0.0)
            };
            println!(
                "{a}->{b}: n {} min {:.4} p25 {:.4} med {:.4} p75 {:.4} max {:.4}",
                g.len(),
                q(0.0),
                q(0.25),
                q(0.5),
                q(0.75),
                q(0.999)
            );
        }
        return;
    }
    if std::env::var_os("SUMMARY").is_some() {
        use sf_render::figure_anim::ClipKind;
        let mut line = String::new();
        for kind in [
            ClipKind::Talk,
            ClipKind::Walk,
            ClipKind::Run,
            ClipKind::Idle,
        ] {
            let dur = model.clip_duration(kind).unwrap_or(1.0);
            let mut total = 0usize;
            let mut worst = 0usize;
            let mut by_pair: std::collections::BTreeMap<(usize, usize), usize> = Default::default();
            for s in 0..20 {
                let posed = model.pose(Some(kind), dur * s as f32 / 20.0, 0.0);
                let c = layer_fix::crossings(&posed, &layers);
                let n: usize = c.iter().map(|x| x.2).sum();
                total += n;
                worst = worst.max(n);
                for (a, b, k) in c {
                    *by_pair.entry((a, b)).or_default() += k;
                }
            }
            line += &format!("{kind:?}: sum {total} worst {worst} {by_pair:?}; ");
        }
        println!("{line}");
        return;
    }
    let kind = match std::env::var("CLIP").unwrap_or_default().as_str() {
        "walk" => sf_render::figure_anim::ClipKind::Walk,
        "run" => sf_render::figure_anim::ClipKind::Run,
        "idle" => sf_render::figure_anim::ClipKind::Idle,
        _ => sf_render::figure_anim::ClipKind::Talk,
    };
    let dur = model.clip_duration(kind).unwrap_or(1.0);
    println!("clip {kind:?} {dur:.2}s");
    let bind = model.pose(None, 0.0, 0.0);
    println!("bind crossings {:?}", layer_fix::crossings(&bind, &layers));
    let steps = 24;
    for s in 0..steps {
        let t = dur * s as f32 / steps as f32;
        let posed = model.pose(Some(kind), t, 0.0);
        let r = layer_fix::penetration(&model.mesh, &posed, &layers);
        let flat: Vec<String> = r
            .iter()
            .filter(|p| p.deepest > 0.0015)
            .map(|p| {
                format!(
                    "{}>{}: {}/{} deepest {:.3}",
                    p.inner, p.outer, p.flipped, p.vertices, p.deepest
                )
            })
            .collect();
        println!(
            "t {t:5.2}: {} || crossings {:?}",
            flat.join(" | "),
            layer_fix::crossings(&posed, &layers)
        );
    }
}
