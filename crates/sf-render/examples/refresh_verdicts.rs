// SPDX-License-Identifier: GPL-3.0-or-later
//! Rewrite the `OFVerdicts` key of converted textures from their **decoded mip 0** (round 46):
//! `refresh_verdicts <gamedata folder> [--dry]`. The key a file carries lets a streaming load
//! answer the black-sheet and ground-decal rules without a decode (PERF-01-RAM); a file written
//! before the converter read them from the decoded copy carries the source's verdict, which
//! differs after the BC7 encode for about a hundred textures. Only a file whose verdicts change is
//! rewritten (to a temporary file, then renamed, so a reader never sees a half-written one); the
//! blocks are written back as they were read. `--dry` counts and writes nothing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_image::ktx2::{AlphaClass, Ktx2Format, Ktx2Image};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The converter's zstd level (`assets_convert::ZSTD_LEVEL`).
const ZSTD_LEVEL: i32 = 3;

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".ktx2") && !lower.ends_with(".r.ktx2") && !lower.ends_with(".rg.ktx2") {
            out.push(path);
        }
    }
}

/// `Some(true)` when the file's verdicts were rewritten (or would be, `dry`), `Some(false)` when
/// they already match, `None` when the file is not a texture this tool judges.
fn refresh(path: &Path, dry: bool) -> Option<bool> {
    let bytes = std::fs::read(path).ok()?;
    let (format, w, h, alpha) = Ktx2Image::shape_with_alpha(&bytes).ok()?;
    if format != Ktx2Format::Bc7Srgb || alpha == AlphaClass::Opaque {
        return None;
    }
    let image = Ktx2Image::parse_mip0(&bytes).ok()?;
    let decoded = image.into_block_image().decode_mip0().ok()?;
    let black =
        sf_render::black_sheet::is_black_sheet_texels(&decoded.pixels, w as usize, h as usize);
    let decal = sf_render::black_sheet::is_ground_decal_sheet_texels(
        &decoded.pixels,
        w as usize,
        h as usize,
    );
    let held = sf_image::ktx2::verdicts_of(&bytes);
    if held.is_some_and(|v| v.black_sheet == black && v.ground_decal == decal) {
        return Some(false);
    }
    if dry {
        return Some(true);
    }
    let mut full = Ktx2Image::parse(&bytes).ok()?;
    full.verdicts = Some((black, decal));
    let out = full.write(ZSTD_LEVEL).ok()?;
    let tmp = path.with_extension("ktx2.verdict-tmp");
    std::fs::write(&tmp, out).ok()?;
    std::fs::rename(&tmp, path).ok()?;
    Some(true)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dry = args.iter().any(|a| a == "--dry");
    let Some(root) = args.iter().find(|a| !a.starts_with("--")) else {
        eprintln!("usage: refresh_verdicts <gamedata folder> [--dry]");
        std::process::exit(2);
    };
    let mut files = Vec::new();
    collect(Path::new(root), &mut files);
    files.sort();
    let next = AtomicUsize::new(0);
    let (changed, same, skipped) = (
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    );
    let started = std::time::Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(path) = files.get(i) else {
                    break;
                };
                match refresh(path, dry) {
                    Some(true) => {
                        changed.fetch_add(1, Ordering::Relaxed);
                        println!("changed {}", path.display());
                    }
                    Some(false) => {
                        same.fetch_add(1, Ordering::Relaxed);
                    }
                    None => {
                        skipped.fetch_add(1, Ordering::Relaxed);
                    }
                }
                if i % 500 == 499 {
                    eprintln!(
                        "{} of {} files, {:.0} s",
                        i + 1,
                        files.len(),
                        started.elapsed().as_secs_f64()
                    );
                }
            });
        }
    });
    println!(
        "{} files: {} {}, {} already right, {} not judged (opaque, sidecar or not BC7); {:.1} s",
        files.len(),
        changed.load(Ordering::Relaxed),
        if dry { "would change" } else { "rewritten" },
        same.load(Ordering::Relaxed),
        skipped.load(Ordering::Relaxed),
        started.elapsed().as_secs_f64()
    );
}
