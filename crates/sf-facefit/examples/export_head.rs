// SPDX-License-Identifier: GPL-3.0-or-later
//! One face head asset (FACE-02-20) from the unpacked corpus: `export_head <out_dir> <stem>`
//! with `SPELLFORCE_CORPUS` set. A thin wrapper over [`sf_facefit::pipeline`] (the chain of
//! `sfkit face.insert`): writes `<out_dir>/<stem>.glb`, `<stem>_export.txt` and the read-back
//! picture `<stem>_readback.png`. Game-derived: point it under `target\`, never into the source
//! tree.
//!
//! - `SHIPPED_HOST=1`: fit the shipped mesh even when the HD file exists.
//! - `NEAREST_WEIGHTS=1`: skin by the closest host vertex (the old rule, to compare).
//! - `FULL=1`: write the full head (version 1) instead of the packed one (version 2).
//! - `KEEP_FAILED=1`: write the head even when the gate fails.
//! - `CUT=1`: cut the head out of its own model (version 3, FACE-02-72).
//!
//! ICT-FaceKit (USC ICT, MIT) is the template; its data reaches only the output file.

// A review tool over our own pictures (the compare sheet indexes pixels it made itself).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;

use sf_facefit::host;
use sf_facefit::ict::{Template, EXPRESSIONS, TEMPLATE_CREDIT};
use sf_facefit::pipeline::{self, Settings};

fn main() {
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("out dir"));
    let stem = args.next().unwrap_or_else(|| "figure_boss_rohen".into());
    std::fs::create_dir_all(&out).unwrap();
    let template = Template::load(&host::ict_dir(), &EXPRESSIONS).expect("template");
    println!("template loaded ({TEMPLATE_CREDIT})");
    let env = |k: &str| std::env::var_os(k).is_some();
    let hd_dir = host::hd_dir().filter(|_| !env("SHIPPED_HOST"));
    let mut src = pipeline::gather_from_corpus(&corpus, &stem, hd_dir.as_deref()).expect("sources");
    if src.hd.is_none() && !env("SHIPPED_HOST") {
        // A packed install: the HD model inside the curated game folder's models_hd.ofpak
        // (`OPENFORCE_GAMEDATA`, or the shard).
        if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
            src.hd = gamedata
                .sources()
                .read(&format!("models_hd/{}.glb", stem.to_ascii_lowercase()));
            if src.hd.is_some() {
                println!("{stem}: HD model from {}", gamedata.root().display());
            }
        }
    }
    let settings = Settings {
        nearest_weights: env("NEAREST_WEIGHTS"),
        pack: (!env("FULL")).then(Default::default),
        keep_failed: env("KEEP_FAILED"),
        picture: true,
        cut: env("CUT"),
    };
    if env("COMPARE") {
        compare(&template, &src, &out);
        return;
    }
    let r = pipeline::run(&template, &src, &settings);
    let report = format!(
        "{}{}: {} in {:.1} s; gate {:?}\nvertices {} -> {}, GPU {:.2} MB + textures {:.2} MB\n",
        r.notes,
        stem,
        r.verdict(),
        r.seconds,
        r.gate,
        r.full_vertices,
        r.vertices,
        r.gpu_bytes as f32 / 1e6,
        r.texture_bytes as f32 / 1e6,
    );
    print!("{report}");
    std::fs::write(out.join(format!("{stem}_export.txt")), &report).unwrap();
    if let Some(glb) = &r.glb {
        let path = out.join(format!("{stem}.glb"));
        std::fs::write(&path, glb).unwrap();
        println!("{} ({:.2} MB)", path.display(), glb.len() as f32 / 1e6);
    }
    if let Some(png) = &r.picture {
        let path = out.join(format!("{stem}_readback.png"));
        std::fs::write(&path, png).unwrap();
        println!("{}", path.display());
    }
}

/// `COMPARE=1`: one fit, exported full (version 1) and packed (version 2), both read back and
/// drawn the same way: `<out_dir>/<stem>.png` with the columns full front, full three-quarter,
/// packed front, packed three-quarter, and the difference (x4) of each view; rows neutral,
/// jawOpen 1, mouthFunnel 1, eyeBlink 1. The previewer computes its own normals, so the normal
/// deltas the packing narrows do not show here.
fn compare(template: &Template, src: &pipeline::HeadSources, out: &std::path::Path) {
    use sf_facefit::{export, insert, pack};
    let corpus = host::corpus_dir().expect("SPELLFORCE_CORPUS");
    let host = match (&src.hd, host::hd_dir()) {
        (Some(_), Some(dir)) => host::Host::load_hd(&corpus, &src.stem, &dir)
            .or_else(|_| host::Host::load(&corpus, &src.stem)),
        _ => host::Host::load(&corpus, &src.stem),
    }
    .expect("host");
    let ins = insert::build(
        template,
        &host,
        &sf_facefit::fit::FitOptions::default(),
        insert::Paint::Texture,
    );
    let hd_used = (ins.host_version.source == host::HostSource::Hd)
        .then_some(src.hd.as_deref())
        .flatten();
    let game = export::GameHost::new(&host, hd_used, &src.bor).expect("game host");
    let exported = export::export(&host, &ins, &game, &src.stem, false);
    let full_glb = sf_face::head_asset::write_glb(&exported.asset).expect("full glb");
    let packed = pack::pack(&exported, &pack::PackOptions::default()).expect("pack");
    let full = export::check_readback(&full_glb, &game).expect("full read back");
    let small = export::check_readback(&packed.glb, &game).expect("packed read back");
    let poses: [&[&str]; 4] = [
        &[],
        &["jawOpen"],
        &["mouthFunnel"],
        &["eyeBlink_L", "eyeBlink_R"],
    ];
    let cell = 520u32;
    let a = export::readback_picture(&full, &game, &host, &poses, cell);
    let b = export::readback_picture(&small, &game, &host, &poses, cell);
    let mut sheet = sf_face::plot::Canvas::new(a.width * 3, a.height, [24, 26, 30, 255]);
    let mut changed = 0usize;
    for y in 0..a.height {
        for x in 0..a.width {
            let i = ((y * a.width + x) * 4) as usize;
            let pa = &a.pixels[i..i + 4];
            let pb = &b.pixels[i..i + 4];
            let d: [u8; 4] = std::array::from_fn(|k| {
                if k == 3 {
                    255
                } else {
                    (pa[k].abs_diff(pb[k]) as u32 * 4).min(255) as u8
                }
            });
            if (0..3).any(|k| pa[k].abs_diff(pb[k]) > 24) {
                changed += 1;
            }
            let c = |p: &[u8]| [p[0], p[1], p[2], p[3]];
            sheet.put(x as i32, y as i32, c(pa));
            sheet.put((x + a.width) as i32, y as i32, c(pb));
            sheet.put((x + 2 * a.width) as i32, y as i32, d);
        }
    }
    for (k, label) in ["FULL V1", "PACKED V2", "DIFF X4"].iter().enumerate() {
        sheet.text(
            k as i32 * a.width as i32 + 8,
            8,
            3,
            label,
            [255, 255, 255, 255],
        );
    }
    // Where the packed bytes go: the same asset with each texture 1x1, and without targets.
    let mut bare = packed.asset.clone();
    for t in &mut bare.textures {
        *t = sf_face::head_asset::HeadTexture {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        };
    }
    let no_tex = sf_face::head_asset::write_glb_packed(&bare)
        .expect("glb")
        .len();
    for p in &mut bare.primitives {
        p.targets.clear();
    }
    let mesh_only = sf_face::head_asset::write_glb_packed(&bare)
        .expect("glb")
        .len();
    let entries: usize = packed
        .asset
        .primitives
        .iter()
        .flat_map(|p| &p.targets)
        .map(|t| t.deltas.len())
        .sum();
    println!(
        "packed bytes: textures {:.2} MB, morph targets {:.2} MB ({entries} entries), mesh {:.2} MB",
        (packed.glb.len() - no_tex) as f32 / 1e6,
        (no_tex - mesh_only) as f32 / 1e6,
        mesh_only as f32 / 1e6
    );
    print!("{}", packed.notes);
    for (i, t) in packed.asset.textures.iter().enumerate() {
        let mut one = packed.asset.clone();
        for (k, u) in one.textures.iter_mut().enumerate() {
            if k != i {
                *u = sf_face::head_asset::HeadTexture {
                    width: 1,
                    height: 1,
                    rgba: vec![0; 4],
                };
            }
        }
        let alone = sf_face::head_asset::write_glb_packed(&one)
            .expect("glb")
            .len();
        println!(
            "texture {i}: {}x{}, {:.2} MB in the file",
            t.width,
            t.height,
            alone.saturating_sub(no_tex) as f32 / 1e6
        );
    }
    let path = out.join(format!("{}.png", src.stem));
    std::fs::write(&path, sheet.to_png().expect("png")).unwrap();
    println!(
        "{}: full {:.2} MB {} v, packed {:.2} MB {} v; pixels off by > 24: {} of {}",
        path.display(),
        full_glb.len() as f32 / 1e6,
        full.vertex_count(),
        packed.glb.len() as f32 / 1e6,
        small.vertex_count(),
        changed,
        a.width * a.height
    );
}
