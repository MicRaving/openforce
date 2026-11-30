// SPDX-License-Identifier: GPL-3.0-or-later
//! Research probe (decal-r45): the black-sheet verdict of every map object's texture, and the
//! blend the material ends up with — the rule that turns a cut-out into an alpha-blended sheet
//! (RENDER-01-07). A texture wrongly judged a sheet paints its whole quad translucent, and over
//! the sky it reads as a dark patch.
//!
//!     cargo run -p sf-render --example sheet_audit -- <install> <corpus> <map> [filter]

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(install), Some(corpus), Some(map)) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: sheet_audit <install> <corpus> <map> [filter]");
        return;
    };
    let filter = args.next().unwrap_or_default().to_ascii_lowercase();
    let install = PathBuf::from(install);
    let corpus = PathBuf::from(corpus);
    let Ok(doc) = sf_map::MapDocument::load(&corpus.join(&map)) else {
        eprintln!("no map");
        return;
    };
    let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
        eprintln!("no database");
        return;
    };
    let Ok(art) = sf_render::art::Art::open(&install, &db) else {
        eprintln!("no art");
        return;
    };
    let Ok(grid) = sf_game::map::MapGrid::from_map(&doc) else {
        eprintln!("no grid");
        return;
    };
    let world = sf_game::World::new(grid, sf_game::JobTable::from_millis(&[]));
    let art_ref = sf_render::live::LiveArt::from_map(&art, &doc);
    let Ok(scene) = sf_render::live::build_live_scene_with(&world, None, Some(&art_ref)) else {
        eprintln!("no scene");
        return;
    };
    let scene = &scene.scene;
    let mut objects = 0;
    for (i, t) in scene.textures.iter().enumerate() {
        let name = t.name.to_ascii_lowercase();
        if !filter.is_empty() && !name.contains(&filter) {
            continue;
        }
        let Ok(tex) = t.texels() else {
            println!("{i} {}: undecodable", t.name);
            continue;
        };
        let n = (t.width as usize) * (t.height as usize);
        let (mut zero, mut faint, mut black_faint, mut solid) = (0usize, 0usize, 0usize, 0usize);
        for px in tex.as_chunks::<4>().0 {
            match px[3] {
                0 => zero += 1,
                255 => solid += 1,
                a if a <= 48 => {
                    faint += 1;
                    let luma = (u32::from(px[0]) + u32::from(px[1]) + u32::from(px[2])) / 3;
                    if luma <= 50 {
                        black_faint += 1;
                    }
                }
                _ => {}
            }
        }
        let sheet = sf_render::black_sheet::is_black_sheet(t);
        let decal = sf_render::black_sheet::is_ground_decal_sheet(t);
        let users: Vec<String> = scene
            .materials
            .iter()
            .filter(|m| m.texture == Some(i))
            .map(|m| format!("{:?}", m.blend))
            .collect();
        if !sheet && !decal {
            continue;
        }
        objects += 1;
        println!(
            "{i} {} {}x{}: zero {:.1}% solid {:.1}% faint {:.1}% (black {:.0}% of faint) sheet {sheet} decal {decal} blends {:?}",
            t.name,
            t.width,
            t.height,
            100.0 * zero as f64 / n as f64,
            100.0 * solid as f64 / n as f64,
            100.0 * faint as f64 / n as f64,
            if faint > 0 {
                100.0 * black_faint as f64 / faint as f64
            } else {
                0.0
            },
            users
        );
    }
    println!("{objects} black sheets or decal washes");
}
