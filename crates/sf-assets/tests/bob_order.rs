// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.bob` rotation component order, pinned against the `.bor` reference pose.
//!
//! Both candidate orders (`(real, ix, iy, iz)` and `(ix, iy, iz, real)`) are valid
//! quaternions, so this cannot be decided by plausibility — but a `.bor` **names** its
//! components (`Rre` real, `Rim` imaginary), and a `.bob`'s first rotation key is the same
//! pose. Measured over the whole corpus (36 same-stem pairs, 812 bones): `(real, ix, iy, iz)`
//! matches **659** and the other order **2**, with 661 comparisons able to tell them apart.
//!
//! The thresholds below are deliberately loose (the corpus is the evidence, not this test):
//! the reader's documented order must win decisively, and the other must lose decisively.
//! Skips when the corpus is absent.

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
    let env = std::env::var_os("SPELLFORCE_CORPUS")
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    env.or_else(|| {
        let pinned = PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked");
        pinned.is_dir().then_some(pinned)
    })
}

fn collect(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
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
            collect(&path, ext, out, depth + 1);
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

#[test]
fn the_documented_rotation_order_wins_against_the_bor_reference() {
    let Some(root) = corpus() else {
        println!("skip: the corpus is absent");
        return;
    };
    let mut bobs = Vec::new();
    collect(&root, "bob", &mut bobs, 0);
    bobs.sort();

    let mut real_first = 0usize;
    let mut imag_first = 0usize;
    let mut distinguishable = 0usize;
    let mut pairs = 0usize;
    for bob_path in &bobs {
        let Some(stem) = bob_path.file_stem() else {
            continue;
        };
        let bor_path = bob_path.with_file_name(format!("{}.bor", stem.to_string_lossy()));
        if !bor_path.is_file() {
            continue;
        }
        let (Ok(bob), Ok(bor)) = (BobDocument::load(bob_path), BorDocument::load(&bor_path)) else {
            continue;
        };
        pairs += 1;
        let bones = bor.bones();
        for track in &bob.tracks {
            let Some(reference) = bones
                .get(track.bone_index)
                .and_then(|b| b.reference.as_ref())
            else {
                continue;
            };
            let Some(first) = track.rotations.first() else {
                continue;
            };
            let v = first.quaternion();
            let as_real_first = [v[0], v[1], v[2], v[3]];
            let as_imag_first = [v[3], v[0], v[1], v[2]];
            let matches = |q: [f32; 4]| {
                close(q[0], reference.rotation_real)
                    && close(q[1], reference.rotation_imaginary[0])
                    && close(q[2], reference.rotation_imaginary[1])
                    && close(q[3], reference.rotation_imaginary[2])
            };
            let (a, b) = (matches(as_real_first), matches(as_imag_first));
            if a {
                real_first += 1;
            }
            if b {
                imag_first += 1;
            }
            if a != b {
                distinguishable += 1;
            }
        }
    }

    println!(
        "pairs {pairs}: (real, ix, iy, iz) matched {real_first}, (ix, iy, iz, real) matched \
         {imag_first}, distinguishable {distinguishable}"
    );
    assert!(pairs >= 1, "no .bob/.bor pair was present");
    assert!(
        distinguishable >= 10,
        "too few comparisons can tell the orders apart to decide anything: {distinguishable}"
    );
    assert!(
        real_first > imag_first * 10,
        "the documented order must win decisively: real-first {real_first}, imag-first \
         {imag_first}"
    );
}
