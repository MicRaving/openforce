// SPDX-License-Identifier: GPL-3.0-or-later
//! Research probe (decal-r45): every field of a `.msb` material block that differs from the
//! all-zero block, so a decal block can be compared with the blocks of other meshes.
//!
//!     cargo run -p sf-render --example decal_block -- <corpus> <mesh-stem>...
#![allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]

use sf_assets::msb::MsbDocument;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(corpus) = args.next() else {
        eprintln!("usage: decal_block <corpus> <mesh-stem>...");
        return;
    };
    let corpus = PathBuf::from(corpus);
    for stem in args {
        let path = corpus.join("mesh").join(format!("{stem}.msb"));
        let Ok(bytes) = std::fs::read(&path) else {
            println!("{stem}: no file");
            continue;
        };
        let Ok(doc) = MsbDocument::parse(&bytes) else {
            println!("{stem}: unparseable");
            continue;
        };
        for (i, sm) in doc.submeshes.iter().enumerate() {
            let raw = &sm.material_raw;
            let mut diffs = String::new();
            for (at, b) in raw.iter().enumerate() {
                if *b != 0 && at > 0x10 {
                    diffs.push_str(&format!("{at:#04x}={b:#04x} "));
                }
            }
            println!(
                "{stem} [{i}] len {} name {:?} tex {:?}\n   {diffs}",
                raw.len(),
                sm.material_name(),
                sm.material_texture_name()
            );
        }
    }
}
