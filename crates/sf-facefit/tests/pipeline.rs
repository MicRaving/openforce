// SPDX-License-Identifier: GPL-3.0-or-later
//! The per-head chain of `face.insert` (FACE-02-17) on one corpus head: Rohen fits, passes the
//! gate, packs to a version 2 head that reads back with fewer vertices, and its hashes follow
//! its sources. Skips without `SPELLFORCE_CORPUS` or the ICT-FaceKit checkout.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use sf_facefit::host;
use sf_facefit::ict::{Template, EXPRESSIONS};
use sf_facefit::pipeline::{self, Settings, SourceHashes};

#[test]
fn rohen_goes_through_the_chain_packed() {
    let Some(corpus) = host::corpus_dir() else {
        eprintln!("skip: SPELLFORCE_CORPUS not set");
        return;
    };
    let ict = host::ict_dir();
    if !ict.join("generic_neutral_mesh.obj").exists() {
        eprintln!("skip: no ICT-FaceKit at {}", ict.display());
        return;
    }
    let stem = "figure_boss_rohen";
    let hd = host::hd_dir_shard().filter(|d| d.join(format!("{stem}.glb")).exists());
    let src = pipeline::gather_from_corpus(&corpus, stem, hd.as_deref()).unwrap();
    let template = Template::load(&ict, &EXPRESSIONS).unwrap();
    let r = pipeline::run(&template, &src, &Settings::default());
    assert!(r.error.is_none(), "{:?}", r.error);
    let gate = r.gate.clone().unwrap();
    assert!(gate.passed(), "{}", gate.verdict());
    let glb = r.glb.as_ref().expect("a passing head is written");
    let back = sf_face::head_asset::read_glb(glb).unwrap();
    assert!(back.vertex_count() < r.full_vertices, "{}", r.notes);
    assert!(back.vertex_count() == r.vertices);
    assert!(!back.shapes().is_empty());
    // The packed file is version 2.
    assert!(glb.windows(11).any(|w| w == b"\"quantized\""));
    // The hashes follow the sources.
    let h = SourceHashes::of(&src, 1, false);
    let mut other = src.clone();
    other.user_override = Some("{}".into());
    assert_ne!(h.combined(), SourceHashes::of(&other, 1, false).combined());
    assert_ne!(h.combined(), SourceHashes::of(&src, 2, false).combined());
    assert_eq!(h.combined(), SourceHashes::of(&src, 1, false).combined());
}
