// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: every `.drs`, `.ska` and `.ams` of the retail install, when it is present.
//!
//! Without `SPELLFORCE2_INSTALL` the test reports that it skipped. The install is opened read-only
//! and nothing is written anywhere.
//!
//! The report is the acceptance evidence of `SF2\docs\spec\SF2-ASSETS.md`:
//!
//! * per format: files, closed, failed (grouped by reason), and the revisions/classes seen;
//! * every `.drs` rebuilt from the model and compared **byte for byte** with the file;
//! * every named node's class word equal to the CRC-32 of its name;
//! * the figure classes' cross-checks (skin count = geometry vertices, every render vertex finding
//!   a skin entry).
//!
//! Run with `cargo test -p sf2-assets --test corpus -- --nocapture` to see the report.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf2_assets::drs::{Drs, Payload};
use sf2_assets::figure::Figure;
use sf2_assets::srrd::Srrd;

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

fn mount(install: &Path) -> sf2_pak::Mount {
    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            mount
                .mount_dir(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
    mount.mount_loose(install);
    mount
}

/// A per-format tally.
#[derive(Default)]
struct Tally {
    files: usize,
    closed: usize,
    failed: BTreeMap<String, usize>,
    examples: Vec<String>,
    notes: BTreeMap<String, usize>,
}

impl Tally {
    fn ok(&mut self) {
        self.files += 1;
        self.closed += 1;
    }

    fn fail(&mut self, reason: String, example: String) {
        self.files += 1;
        *self.failed.entry(reason).or_default() += 1;
        if self.examples.len() < 12 {
            self.examples.push(example);
        }
    }

    fn note(&mut self, what: String) {
        *self.notes.entry(what).or_default() += 1;
    }

    fn report(&self, name: &str) {
        println!(
            "\n{name}: {} files, {} closed, {} failed",
            self.files,
            self.closed,
            self.files - self.closed
        );
        for (reason, count) in &self.failed {
            println!("   failed {count:>5}  {reason}");
        }
        for example in &self.examples {
            println!("      e.g. {example}");
        }
        for (note, count) in &self.notes {
            println!("   note   {count:>5}  {note}");
        }
    }
}

#[test]
fn every_drawing_resource_closes() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: corpus test skipped");
        return;
    };
    let mount = mount(&install);

    let mut drs_tally = Tally::default();
    let mut srrd_tally = Tally::default();
    let mut ska_tally = Tally::default();
    let mut ams_tally = Tally::default();
    let mut spt_tally = Tally::default();
    let mut classes: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut undecoded: BTreeMap<String, usize> = BTreeMap::new();
    let mut mesh_variant: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut streams: BTreeMap<(u32, u32), usize> = BTreeMap::new();
    let mut skeleton_versions: BTreeMap<u32, usize> = BTreeMap::new();
    let mut material_blocks: BTreeMap<u32, usize> = BTreeMap::new();
    let mut clip_types: BTreeMap<u32, usize> = BTreeMap::new();
    let mut locator_versions: BTreeMap<u32, usize> = BTreeMap::new();
    let mut figures = 0usize;
    let mut figure_missed = 0usize;

    let names: Vec<String> = mount.keys().into_iter().map(str::to_string).collect();

    for name in &names {
        let lower = name.to_ascii_lowercase();
        let Ok(bytes) = mount.read(name) else {
            continue;
        };

        if lower.ends_with(".drs") {
            if Srrd::is_srrd(&bytes) {
                match Srrd::parse(&bytes) {
                    Ok(srrd) => {
                        srrd_tally.ok();
                        for chunk in srrd.chunks() {
                            *classes.entry(chunk.payload.kind()).or_default() += 1;
                        }
                        if Figure::from_srrd(&srrd).is_some() {
                            figures += 1;
                        }
                    }
                    Err(error) => srrd_tally.fail(error.to_string(), name.clone()),
                }
                continue;
            }
            match Drs::parse(&bytes) {
                Ok(drs) => {
                    // The round trip: the model must rebuild the exact bytes.
                    if drs.to_bytes() != bytes {
                        drs_tally.fail("round trip differs".to_string(), name.clone());
                        continue;
                    }
                    drs_tally.ok();
                    for node in drs.nodes() {
                        *classes.entry(node.payload.kind()).or_default() += 1;
                        if node.payload == Payload::Undecoded && !node.name.is_empty() {
                            *undecoded.entry(node.name.clone()).or_default() += 1;
                        }
                        if !node.class_matches_name() {
                            drs_tally
                                .fail("class word is not the name hash".to_string(), name.clone());
                        }
                        match &node.payload {
                            Payload::MeshFile(mesh_file) => {
                                *mesh_variant
                                    .entry(match mesh_file.variant {
                                        sf2_assets::mesh::MeshVariant::Marker { .. } => "marker",
                                        sf2_assets::mesh::MeshVariant::PlainCount => "plain count",
                                    })
                                    .or_default() += 1;
                                for mesh in &mesh_file.meshes {
                                    *material_blocks.entry(mesh.material.block).or_default() += 1;
                                    for stream in &mesh.streams {
                                        *streams
                                            .entry((stream.revision, stream.stride))
                                            .or_default() += 1;
                                    }
                                }
                            }
                            Payload::Skeleton(skeleton) => {
                                *skeleton_versions.entry(skeleton.version).or_default() += 1;
                            }
                            Payload::Locators(locators) => {
                                *locator_versions.entry(locators.version).or_default() += 1;
                            }
                            _ => {}
                        }
                    }
                    if let Some(figure) = Figure::from_drs(&drs) {
                        figures += 1;
                        if figure.skin.vertices.len() != figure.geometry.vertices.len() {
                            figure_missed += 1;
                            println!(
                                "   {}: skin {} entries, geometry {} vertices",
                                name,
                                figure.skin.vertices.len(),
                                figure.geometry.vertices.len()
                            );
                        }
                        for (mesh_index, mesh) in figure.mesh_file.meshes.iter().enumerate() {
                            for vertex in 0..mesh.vertex_count as usize {
                                if figure.skin_for_vertex(mesh_index, vertex).is_none() {
                                    figure_missed += 1;
                                    println!(
                                        "   {name}: mesh {mesh_index} vertex {vertex} no skin"
                                    );
                                    break;
                                }
                            }
                        }
                    }
                    if !drs.trailing().is_empty() {
                        drs_tally.note(format!("{} B after the name table", drs.trailing().len()));
                    }
                }
                Err(error) => drs_tally.fail(error.to_string(), name.clone()),
            }
        } else if lower.ends_with(".ska") {
            match sf2_assets::ska::Clip::read(&bytes) {
                Ok(clip) => {
                    ska_tally.ok();
                    *clip_types.entry(clip.clip_type).or_default() += 1;
                    // Sampling must stay inside the keys and produce finite numbers.
                    for track in &clip.tracks {
                        // The key search runs inside one track's own times.
                        let times = track.range().and_then(|r| clip.times.get(r));
                        if times.is_some_and(|t| t.windows(2).any(|w| w[1] < w[0])) {
                            ska_tally.fail("a track's times fall".to_string(), name.clone());
                        }
                        for step in 0..=8 {
                            let t = step as f32 / 8.0;
                            if let Some(value) = clip.sample_track(track, t) {
                                if !value.iter().all(|v| v.is_finite()) {
                                    ska_tally
                                        .fail("sample is not finite".to_string(), name.clone());
                                }
                            }
                        }
                    }
                }
                Err(error) => ska_tally.fail(error.to_string(), name.clone()),
            }
        } else if lower.ends_with(".ams") {
            let set = sf2_assets::ams::AnimSet::parse(&bytes);
            if set.animations.is_empty() {
                ams_tally.fail("no animation entries".to_string(), name.clone());
            } else {
                ams_tally.ok();
            }
        } else if lower.ends_with(".spt") {
            match sf2_assets::spt::Spt::read(&bytes) {
                Ok(spt) => {
                    if spt.signature.as_deref() != Some(sf2_assets::spt::SPT_SIGNATURE) {
                        spt_tally.fail("no signature chunk".to_string(), name.clone());
                        continue;
                    }
                    if spt.texts.is_empty() {
                        spt_tally.fail("no text chunk".to_string(), name.clone());
                        continue;
                    }
                    spt_tally.ok();
                    if !spt.closed {
                        spt_tally.note("scalar stream open (SF2-ASSETS-SPT)".to_string());
                    }
                }
                Err(error) => spt_tally.fail(error.to_string(), name.clone()),
            }
        }
    }

    drs_tally.report("drs");
    srrd_tally.report("srrd");
    ska_tally.report("ska");
    ams_tally.report("ams");
    spt_tally.report("spt (text chunks framed)");

    println!("\nclasses read (node/chunk count):");
    for (kind, count) in &classes {
        println!("   {count:>6}  {kind}");
    }
    println!("\nundecoded classes, by name:");
    for (name, count) in undecoded.iter().take(20) {
        println!("   {count:>6}  {name}");
    }
    println!("\nmesh body forms: {mesh_variant:?}");
    println!("vertex streams (revision, stride): {streams:?}");
    println!("material blocks: {material_blocks:?}");
    println!("skeleton versions: {skeleton_versions:?}");
    println!("locator versions: {locator_versions:?}");
    println!("clip types: {clip_types:?}");
    println!("figures assembled: {figures}, skin misses: {figure_missed}");

    assert!(
        drs_tally.failed.is_empty(),
        "drs failures: {:?}",
        drs_tally.failed
    );
    assert!(
        srrd_tally.failed.is_empty(),
        "srrd failures: {:?}",
        srrd_tally.failed
    );
    assert!(
        ska_tally.failed.is_empty(),
        "ska failures: {:?}",
        ska_tally.failed
    );
    assert!(
        ams_tally.failed.is_empty(),
        "ams failures: {:?}",
        ams_tally.failed
    );
    assert!(
        spt_tally.failed.is_empty(),
        "spt failures: {:?}",
        spt_tally.failed
    );
    assert_eq!(figure_missed, 0, "skin misses");
}
