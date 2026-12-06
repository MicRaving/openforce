// SPDX-License-Identifier: GPL-3.0-or-later
//! What `.spt` gives: the textures, the spine curves and the scalar chunk ids, over all 509 files.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::PathBuf;

fn mount() -> sf2_pak::Mount {
    let install = std::env::var("SPELLFORCE2_INSTALL").expect("SPELLFORCE2_INSTALL");
    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = PathBuf::from(&install).join(dir);
        if path.is_dir() {
            mount.mount_dir(&path).expect("mount");
        }
    }
    mount.mount_loose(&install);
    mount
}

fn main() {
    let mount = mount();
    let names: Vec<String> = mount
        .keys()
        .into_iter()
        .filter(|key| key.ends_with(".spt"))
        .map(str::to_string)
        .collect();
    let mut files = 0usize;
    let mut closed = 0usize;
    let mut with_signature = 0usize;
    let mut splines = 0usize;
    let mut textures: BTreeMap<String, usize> = BTreeMap::new();
    let mut ids: BTreeMap<u32, usize> = BTreeMap::new();
    let mut points = 0usize;
    let mut sample = String::new();
    for name in &names {
        let Ok(bytes) = mount.read(name) else {
            continue;
        };
        files += 1;
        let spt = sf2_assets::spt::Spt::read(&bytes).expect("spt");
        if spt.closed {
            closed += 1;
        }
        if spt.signature.as_deref() == Some(sf2_assets::spt::SPT_SIGNATURE) {
            with_signature += 1;
        }
        for id in &spt.ids {
            *ids.entry(*id).or_default() += 1;
        }
        for spline in spt.splines() {
            splines += 1;
            points += spline.points.len();
        }
        for texture in spt.textures() {
            *textures.entry(texture.to_string()).or_default() += 1;
        }
        if sample.is_empty() && spt.textures().len() > 1 {
            sample = format!(
                "{name}: {} texts, {} splines, textures {:?}",
                spt.texts.len(),
                spt.splines().count(),
                spt.textures()
            );
        }
    }
    println!("files {files}, stream closed {closed}, signature {with_signature}");
    println!(
        "splines {splines} with {points} points; distinct textures {}",
        textures.len()
    );
    println!("untyped chunk ids: {ids:?}");
    println!("{sample}");
}
