// SPDX-License-Identifier: GPL-3.0-or-later
//! Converts the corpus' figures (`skinning/b20/figure_*.msb`) and says how each went (FACE-02-71):
//! `figures <out folder | -> <segments> <smooth | patches> [stem ...]`. Reads `SPELLFORCE_CORPUS`.
//! One line a figure: stem, file triangles, segments, seconds, box ratio, `smooth` or `FALLBACK`.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use sf_assets::{bor::BorDocument, bsi::BsiDocument, gltf::write_glb, msb::MsbDocument};
use sf_meshhd::{build, Category, ControlNormals, HdOptions};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").expect("SPELLFORCE_CORPUS"));
    let meshes = corpus.join("skinning").join("b20");
    let opts = HdOptions {
        figure_segments: Some(args[1].parse().expect("segments")),
        // Naming the patches' normals asks for the patches of ASSETS-03-17.
        pn_control: (args[2] == "patches").then_some(ControlNormals::Artist),
        ..HdOptions::default()
    };
    let mut stems: Vec<String> = args[3..].to_vec();
    if stems.is_empty() {
        stems = std::fs::read_dir(&meshes)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter_map(|n| Some(n.strip_suffix(".msb")?.to_string()))
            .filter(|n| Category::of_name(n) == Category::Figure)
            .collect();
        stems.sort();
    }
    let read = |path: PathBuf| std::fs::read(path).ok();
    let one = |stem: &str, out: Option<&Path>| -> Option<String> {
        let msb = MsbDocument::parse(&read(meshes.join(format!("{stem}.msb")))?).ok()?;
        let bsi =
            read(meshes.join(format!("{stem}.bsi"))).and_then(|b| BsiDocument::parse(&b).ok());
        let bor = read(corpus.join("animation").join(format!("{stem}.bor")))
            .and_then(|b| BorDocument::parse(&b).ok());
        let start = Instant::now();
        let (mesh, stats) = build(&msb, bsi.as_ref(), bor.as_ref(), Category::Figure, &opts);
        let seconds = start.elapsed().as_secs_f64();
        if let Some(out) = out {
            std::fs::write(out.join(format!("{stem}.glb")), write_glb(&mesh)).unwrap();
        }
        Some(format!(
            "{stem} {} {} {seconds:.2} {:.4} {}",
            stats.source_triangles,
            stats.segments,
            stats.bbox_ratio,
            if stats.smooth { "smooth" } else { "FALLBACK" }
        ))
    };
    let out = (args[0] != "-").then(|| PathBuf::from(&args[0]));
    if let Some(out) = &out {
        std::fs::create_dir_all(out).unwrap();
    }
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(stem) = stems.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let line = one(stem, out.as_deref()).unwrap_or(format!("{stem} UNREADABLE"));
                    println!("{line}");
                }
            });
        }
    });
}
