// SPDX-License-Identifier: GPL-3.0-or-later
//! A measurement, not a gate: which component order is a `.bob` rotation key stored in?
//!
//! `crates/sf-assets/src/bob.rs` documents `(ix, iy, iz, real)`; `crates/sf-render` measured
//! `(real, ix, iy, iz)` on two same-stem pairs. Both orders yield valid quaternions, so
//! plausibility decides nothing — but a `.bor` **names its own components** (`Rre` is the real
//! part, `Rim` the imaginary vector), and a `.bob`'s first rotation key is the same pose as the
//! `.bor`'s reference pose. So the corpus decides: for every same-stem pair, compare the first
//! rotation key against the reference pose under both orders and count.
//!
//! Run: `cargo run --release -p sf-assets --example bob_order` (needs `SPELLFORCE_CORPUS`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_assets::{BobDocument, BorDocument};

const TOLERANCE: f32 = 1e-3;

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| {
            let pinned = PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked");
            pinned.is_dir().then_some(pinned)
        })
}

fn files_with(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            files_with(&path, ext, out, depth + 1);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case(ext))
            .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= TOLERANCE
}

fn main() {
    let Some(root) = corpus() else {
        println!("no corpus; set SPELLFORCE_CORPUS");
        return;
    };
    let mut bobs = Vec::new();
    files_with(&root, "bob", &mut bobs, 0);
    bobs.sort();
    println!("{} .bob files under {}", bobs.len(), root.display());

    let mut pairs = 0usize;
    let mut bones = 0usize;
    // Per order: how many (pair, bone) comparisons match the `.bor` reference pose.
    let mut matches = [0usize; 2]; // [0] = (real, ix, iy, iz), [1] = (ix, iy, iz, real)
    let mut distinguishable = 0usize;
    let mut examples = Vec::new();

    for bob_path in &bobs {
        let Some(stem) = bob_path.file_stem() else {
            continue;
        };
        let bor_path = bob_path.with_file_name(format!("{}.bor", stem.to_string_lossy()));
        if !bor_path.is_file() {
            continue;
        }
        let Ok(bob) = BobDocument::load(bob_path) else {
            continue;
        };
        let Ok(bor) = BorDocument::load(&bor_path) else {
            continue;
        };
        pairs += 1;
        let bor_bones = bor.bones();
        for track in &bob.tracks {
            let Some(bone) = bor_bones.get(track.bone_index) else {
                continue;
            };
            let Some(reference) = bone.reference.as_ref() else {
                continue;
            };
            let Some(first) = track.rotations.first() else {
                continue;
            };
            let v = first.quaternion();
            bones += 1;
            // The `.bor` says which part is real, by name.
            let real_first = [v[0], v[1], v[2], v[3]];
            let imag_first = [v[3], v[0], v[1], v[2]];
            let matches_real_first = close(real_first[0], reference.rotation_real)
                && close(real_first[1], reference.rotation_imaginary[0])
                && close(real_first[2], reference.rotation_imaginary[1])
                && close(real_first[3], reference.rotation_imaginary[2]);
            let matches_imag_first = close(imag_first[0], reference.rotation_real)
                && close(imag_first[1], reference.rotation_imaginary[0])
                && close(imag_first[2], reference.rotation_imaginary[1])
                && close(imag_first[3], reference.rotation_imaginary[2]);
            if matches_real_first {
                matches[0] += 1;
            }
            if matches_imag_first {
                matches[1] += 1;
            }
            if matches_real_first != matches_imag_first {
                distinguishable += 1;
            }
            if examples.len() < 3 && matches_real_first != matches_imag_first {
                examples.push(format!(
                    "{} bone {}: bob={:?} bor=(real {}, imag {:?})",
                    stem.to_string_lossy(),
                    track.bone_index,
                    v,
                    reference.rotation_real,
                    reference.rotation_imaginary
                ));
            }
        }
    }

    println!("same-stem pairs: {pairs}, bones compared: {bones}");
    println!(
        "  (real, ix, iy, iz) matches the .bor reference: {}",
        matches[0]
    );
    println!(
        "  (ix, iy, iz, real) matches the .bor reference: {}",
        matches[1]
    );
    println!("  comparisons that can tell the orders apart: {distinguishable}");
    for e in examples {
        println!("  {e}");
    }
}
