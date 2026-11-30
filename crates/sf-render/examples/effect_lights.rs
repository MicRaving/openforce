// SPDX-License-Identifier: GPL-3.0-or-later
//! What the shipped effect scripts ask their lights to be (EFFECT-01-01): every
//! `SetSphericalLight` the library recorded, grouped by effect object.
//!
//! `effect_lights` with `SPELLFORCE_INSTALL` set. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::art::Art;
use sf_render::effects::{EffectArt, EffectLibrary, Element};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("install"));
    let mut paks: Vec<_> = std::fs::read_dir(install.join("pak"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_render::art::sort_paks(&mut paks);
    let mut vfs = sf_io::vfs::Vfs::new();
    for pak in &paks {
        vfs.add_pak("", pak).unwrap();
    }
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::from_vfs(vfs, &db).unwrap();
    let read = |path: &str| art.read(path);
    let lib = EffectLibrary::load(&read).unwrap();
    let fx = EffectArt::load(&art, &lib);
    println!(
        "{} effect meshes, {} missing: {:?}",
        fx.mesh_count(),
        fx.missing.len(),
        fx.missing
    );
    let mut names: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for (name, &number) in lib.script_effect_names() {
        let _ = number;
        if let Some(o) = lib.named(name) {
            names.entry(o).or_default().push(name.clone());
        }
    }
    let mut with_lights = 0;
    for (i, object) in lib.objects.iter().enumerate() {
        let lights: Vec<_> = object
            .elements
            .iter()
            .filter_map(|e| match e {
                Element::Light(l) => Some(*l),
                _ => None,
            })
            .collect();
        if lights.is_empty() {
            continue;
        }
        with_lights += 1;
        let label = names
            .get(&i)
            .map(|n| n.join(", "))
            .unwrap_or_else(|| "?".to_string());
        println!("object {i} [{label}] restriction {}:", object.restriction);
        for l in lights {
            println!(
                "    near {:.3} far {:.3} ambient ({:.3}, {:.3}, {:.3}) directed ({:.3}, {:.3}, {:.3})",
                l.near,
                l.far,
                l.ambient[0],
                l.ambient[1],
                l.ambient[2],
                l.directed[0],
                l.directed[1],
                l.directed[2]
            );
        }
    }
    println!(
        "{with_lights} of {} objects carry a light",
        lib.objects.len()
    );
    println!("notes: {}", lib.notes.len());
    for note in lib.notes.iter().take(20) {
        println!("  {note}");
    }
}
