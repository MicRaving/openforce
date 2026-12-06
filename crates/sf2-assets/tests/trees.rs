// SPDX-License-Identifier: GPL-3.0-or-later
//! The trees of the retail data: the `.spt` dimension header and picture names, the per-folder
//! `data.txt` atlas sheets, and the database model -> file resolution
//! (`docs/spec/SF2-ASSETS.md`, SF2-ASSETS-SPT and SF2-ASSETS-TREEART).
//!
//! Needs `SPELLFORCE2_INSTALL` (the Gold PAKs); the loose Faith in Destiny and Demons of the Past
//! sets run when their variables name one and are skipped otherwise.
//!
//! Run with `cargo test -p sf2-assets --test all trees:: -- --nocapture` to see the report.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{dotp_install, fid_install, files_with, install, mount};
use sf2_assets::spt::{Spt, SptTextures};
use sf2_assets::treeatlas::{Atlas, Names, TreeFiles};
use sf2_data::tables::{ObjectRecord, ResourceRecord};
use sf2_data::Database;

/// The database chunks that name a tree model: `9014` objects and `9015` resources.
const OBJECTS: u16 = 9014;
const RESOURCES: u16 = 9015;

/// The asset set of a mount, as [`Names`] holds paths.
fn names_of(mount: &sf2_pak::Mount) -> Names {
    Names::new(mount.keys())
}

/// Whether a database model path is a plant: the tree models sit under `gfx/plants` and
/// `gfx/objects/trees` (`target\sf2-effort\sf2treesR\REPORT.md` §1).
fn is_plant(path: &str) -> bool {
    let path = path.to_ascii_lowercase().replace('\\', "/");
    path.contains("/gfx/plants/") || path.contains("/objects/trees")
}

/// Every tree model path of the databases the mount carries, lower case with `/`, distinct.
fn tree_models(mount: &sf2_pak::Mount) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for name in [
        "base/data/gamedata.cff",
        "addon1/data/gamedata.cff",
        "addon2/data/gamedata.cff",
    ] {
        let Ok(bytes) = mount.read(name) else {
            continue;
        };
        let Ok(db) = Database::from_bytes(&bytes) else {
            println!("{name}: does not decode");
            continue;
        };
        if let Some(records) = db.records(OBJECTS) {
            for record in records {
                if let Some(object) = ObjectRecord::of(record) {
                    for path in object.model_paths() {
                        if is_plant(path) {
                            out.insert(path.to_ascii_lowercase().replace('\\', "/"));
                        }
                    }
                }
            }
        }
        if let Some(records) = db.records(RESOURCES) {
            for record in records {
                if let Some(resource) = ResourceRecord::of(record) {
                    for path in resource.model_paths() {
                        if is_plant(path) {
                            out.insert(path.to_ascii_lowercase().replace('\\', "/"));
                        }
                    }
                }
            }
        }
    }
    out
}

/// Every tree model of the Gold databases, resolved against the Gold mount and with its own `.spt`
/// read for the bark and leaf names.
fn resolved_trees(mount: &sf2_pak::Mount) -> Vec<TreeFiles> {
    let names = names_of(mount);
    tree_models(mount)
        .into_iter()
        .map(|model| {
            let mut files = TreeFiles::resolve(&model, &names);
            if let Some(spt) = &files.spt {
                if let Ok(bytes) = mount.read(spt) {
                    if let Ok(spt) = Spt::read(&bytes) {
                        files.attach(&spt, &names);
                    }
                }
            }
            files
        })
        .collect()
}

/// The plant class a model path belongs to, by its folder (`sf2treesR` §1/§2).
fn class(path: &str) -> &'static str {
    if path.contains("/objects/trees") {
        "objects/trees"
    } else if path.contains("/broadleaves/") {
        "broadleaf"
    } else if path.contains("/conifers/") {
        "conifer"
    } else if path.contains("bush") {
        "bush"
    } else if path.contains("/grass/") {
        "cactus (plants/grass)"
    } else {
        "other"
    }
}

#[test]
fn every_spt_has_a_closed_header_and_a_picture_set() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: .spt test skipped");
        return;
    };
    let mount = mount(&install);
    let mut files = 0usize;
    let mut heights = 0usize;
    let mut with_self_shadow = 0usize;
    let mut blank_bark = 0usize;
    for name in mount.keys() {
        if !name.to_ascii_lowercase().ends_with(".spt") {
            continue;
        }
        let bytes = mount.read(name).unwrap();
        let spt = Spt::read(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        let header = spt
            .header
            .as_ref()
            .unwrap_or_else(|| panic!("{name}: the dimension header is not framed"));
        let (start, end) = spt
            .header_span
            .unwrap_or_else(|| panic!("{name}: no header span"));
        assert!(header.closed(), "{name}: header tail {:02x?}", header.tail);
        assert_eq!(
            header.write().as_slice(),
            &bytes[start..end],
            "{name}: the header does not round trip"
        );
        let [height, width] = spt
            .size()
            .unwrap_or_else(|| panic!("{name}: no [height, width]"));
        assert!(
            height.is_finite() && width.is_finite() && height > 0.0 && width > 0.0,
            "{name}: size {height} x {width}"
        );
        assert!(
            (0.005..=1_100.5).contains(&height) && (0.005..=100.5).contains(&width),
            "{name}: size {height} x {width} outside the corpus' range"
        );
        assert!(spt.seed().is_some(), "{name}: no seed");
        let SptTextures {
            bark,
            leaves,
            fronds,
            self_shadow,
        } = spt.textures_by_id();
        assert_eq!(bark.len(), 1, "{name}: {} bark names", bark.len());
        assert!(!leaves.is_empty(), "{name}: no leaf names");
        if !fronds.is_empty() {
            assert!(fronds.len() <= 3, "{name}: {} frond names", fronds.len());
        }
        if bark[0].eq_ignore_ascii_case("blank.tga") {
            blank_bark += 1;
        }
        if !self_shadow.is_empty() {
            with_self_shadow += 1;
        }
        heights += 1;
        files += 1;
    }
    println!(
        "Gold .spt: {files} files, {heights} with [height, width], {blank_bark} with the blank \
         bark name, {with_self_shadow} with a self-shadow map"
    );
    assert_eq!(files, 509, "{files} .spt");
    assert_eq!(heights, 509);
    assert_eq!(with_self_shadow, 75);
}

#[test]
fn the_loose_installs_ship_the_same_headers() {
    for (label, install) in [
        ("Faith in Destiny", fid_install()),
        ("Demons of the Past", dotp_install()),
    ] {
        let Some(install) = install else {
            println!("{label}: not set, .spt test skipped");
            continue;
        };
        let mut files = 0usize;
        for (path, name) in files_with(&install, "spt") {
            let bytes = std::fs::read(&path).unwrap();
            let spt = Spt::read(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
            let header = spt
                .header
                .as_ref()
                .unwrap_or_else(|| panic!("{name}: no header"));
            assert!(header.closed(), "{name}: header tail {:02x?}", header.tail);
            let (start, end) = spt
                .header_span
                .unwrap_or_else(|| panic!("{name}: no header span"));
            assert_eq!(
                header.write().as_slice(),
                &bytes[start..end],
                "{name}: the header does not round trip"
            );
            let [height, width] = spt.size().unwrap_or_else(|| panic!("{name}: no size"));
            assert!(height > 0.0 && width > 0.0, "{name}: {height} x {width}");
            assert!(spt.seed().is_some(), "{name}: no seed");
            files += 1;
        }
        println!("{label} .spt: {files} files");
        assert_eq!(files, 509, "{label}: {files} .spt");
    }
}

#[test]
fn every_atlas_sheet_parses_and_its_cells_stay_inside_the_map() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: data.txt test skipped");
        return;
    };
    let mount = mount(&install);
    let mut sheets = 0usize;
    let (mut models, mut leaves, mut fronds, mut billboards) = (0usize, 0, 0, 0);
    for name in mount.keys() {
        if !name.to_ascii_lowercase().ends_with("data.txt") {
            continue;
        }
        let bytes = mount.read(name).unwrap();
        let atlas = Atlas::parse(&String::from_utf8_lossy(&bytes))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let (l, f, b) = atlas.cells();
        for model in &atlas.models {
            for cell in model
                .leaves
                .iter()
                .chain(model.fronds.iter())
                .chain(model.billboards.iter())
            {
                assert!(
                    cell.iter().all(|value| (0.0..=1.0).contains(value)),
                    "{name} {}: a cell outside 0..1: {cell:?}",
                    model.name
                );
            }
        }
        models += atlas.models.len();
        leaves += l;
        fronds += f;
        billboards += b;
        sheets += 1;
    }
    println!(
        "Gold data.txt: {sheets} sheets, {models} model blocks, {leaves} leaves / {fronds} fronds \
         / {billboards} billboards cells"
    );
    assert_eq!(sheets, 59, "{sheets} sheets");
    assert_eq!((models, leaves, fronds, billboards), (317, 412, 345, 37));

    for (label, install) in [
        ("Faith in Destiny", fid_install()),
        ("Demons of the Past", dotp_install()),
    ] {
        let Some(install) = install else {
            continue;
        };
        let mut loose = 0usize;
        for (path, name) in files_with(&install, "txt") {
            if !name.to_ascii_lowercase().ends_with("data.txt") {
                continue;
            }
            let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).to_string();
            let atlas = Atlas::parse(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!atlas.models.is_empty(), "{name}: no model blocks");
            loose += 1;
        }
        println!("{label} data.txt: {loose} loose sheets");
    }
}

#[test]
fn every_tree_model_resolves_to_its_own_art() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: tree model test skipped");
        return;
    };
    let mount = mount(&install);
    let files = resolved_trees(&mount);
    let mut with_spt = 0usize;
    let (mut bark, mut leaf, mut composite, mut data_txt) = (0, 0, 0, 0);
    let (mut both, mut nothing) = (0, 0);
    let mut missing = Vec::new();
    for tree in &files {
        if tree.spt.is_none() {
            continue;
        }
        with_spt += 1;
        bark += usize::from(tree.has_bark());
        leaf += usize::from(tree.leaf.is_some());
        composite += usize::from(tree.composite.is_some());
        data_txt += usize::from(tree.data_txt.is_some());
        both += usize::from(tree.has_bark() && tree.has_foliage());
        nothing += usize::from(tree.is_empty());
        if tree.is_empty() {
            missing.push(tree.model.clone());
        }
    }
    println!(
        "tree models: {} named, {with_spt} with a .spt, {bark} trunk pictures, {leaf} separate \
         leaves, {composite} composite maps, {data_txt} sheets, {both} trunk+foliage, {nothing} \
         with nothing",
        files.len()
    );
    for model in &missing {
        println!("   nothing: {model}");
    }
    assert_eq!(files.len(), 453, "{} tree models", files.len());
    assert_eq!(with_spt, 430);
    assert_eq!(bark, 357);
    assert_eq!(leaf, 108);
    assert_eq!(composite, 364);
    assert_eq!(data_txt, 420);
    assert_eq!(both, 356);
    assert_eq!(nothing, 14);
    // Every resolved path is a file the install really ships.
    for tree in &files {
        for path in [
            &tree.spt,
            &tree.composite,
            &tree.data_txt,
            &tree.bark,
            &tree.leaf,
        ]
        .into_iter()
        .flatten()
        {
            assert!(
                mount.read(path).is_ok(),
                "{}: {path} does not read",
                tree.model
            );
        }
    }
}

/// The median of a sorted, non-empty list: the middle value, or the mean of the two middle values.
fn median(sorted: &[f32]) -> f32 {
    match sorted.len() {
        0 => 0.0,
        len if len % 2 == 1 => sorted[len / 2],
        len => (sorted[len / 2 - 1] + sorted[len / 2]) / 2.0,
    }
}

#[test]
fn the_height_classes_have_the_measured_medians() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: height class test skipped");
        return;
    };
    let mount = mount(&install);
    let mut by_class: BTreeMap<&str, Vec<f32>> = BTreeMap::new();
    for tree in resolved_trees(&mount) {
        let Some(spt) = &tree.spt else {
            continue;
        };
        let bytes = mount.read(spt).unwrap();
        let spt = Spt::read(&bytes).unwrap();
        let [height, ..] = spt.size().expect("a size");
        by_class.entry(class(&tree.model)).or_default().push(height);
    }
    let mut counts = Vec::new();
    for (name, heights) in &mut by_class {
        heights.sort_by(f32::total_cmp);
        let median = median(heights);
        println!("{name:22} n={:3} median={median:9.3}", heights.len());
        counts.push((*name, heights.len(), median));
    }
    let measured: [(&str, usize, f32); 6] = [
        ("broadleaf", 185, 82.767),
        ("bush", 51, 16.719),
        ("cactus (plants/grass)", 54, 9.082),
        ("conifer", 84, 65.564),
        ("objects/trees", 55, 2.143),
        ("other", 1, 114.003),
    ];
    assert_eq!(counts.len(), measured.len(), "{counts:?}");
    for ((name, count, median), (wanted, wanted_count, wanted_median)) in
        counts.iter().zip(measured)
    {
        assert_eq!(*name, wanted);
        assert_eq!(*count, wanted_count, "{name}: {count} models");
        assert!(
            (median - wanted_median).abs() < 0.002,
            "{name}: median {median}, measured {wanted_median}"
        );
    }
}
