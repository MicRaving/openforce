// SPDX-License-Identifier: GPL-3.0-or-later
//! FACE-02-26: the head bone's jaw bones on shipped figures (skipped without
//! `SPELLFORCE_CORPUS`). The dryad's jaw (`Bone09`) is skinned into her face and counts as head;
//! ponytails, beards, hood flaps, a beast's rigid jaw and a body hung under a `Head` bone do not.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::{BorDocument, BsiDocument, MsbDocument};
use sf_face::head::{jaw_bones, HeadMesh};
use std::path::PathBuf;

fn load(corpus: &std::path::Path, stem: &str) -> Option<(MsbDocument, BsiDocument, BorDocument)> {
    let read = |p: String| std::fs::read(corpus.join(p)).ok();
    let msb = MsbDocument::parse(&read(format!("skinning/b20/{stem}.msb"))?).ok()?;
    let bsi = BsiDocument::parse(&read(format!("skinning/b20/{stem}.bsi"))?).ok()?;
    let bor = BorDocument::parse(&read(format!("animation/{stem}.bor"))?).ok()?;
    Some((msb, bsi, bor))
}

#[test]
fn only_a_jaw_skinned_into_the_face_joins_the_head() {
    let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from) else {
        eprintln!("SPELLFORCE_CORPUS not set: skipped");
        return;
    };
    let cases: [(&str, &[&str]); 9] = [
        ("figure_boss_dryade", &["Bone09"]),
        ("figure_boss_dryade_ghost", &["Bone09"]),
        // Rigid beast jaws: no vertex shares them with the head bone.
        ("figure_npc_kithar", &[]),
        ("figure_boss_fial_darg", &[]),
        ("figure_npc_toad_05", &[]),
        // The body hangs under `53 Head`.
        ("figure_npc_giantspider_black_ghost", &[]),
        // Ponytails, a beard, hood flaps.
        ("figure_hero_female_head_longpigtail", &[]),
        ("figure_npc_giant_cloth1", &[]),
        ("figure_human_enchanter_cold", &[]),
    ];
    for (stem, want) in cases {
        let Some((msb, bsi, bor)) = load(&corpus, stem) else {
            eprintln!("{stem}: not in the corpus, skipped");
            continue;
        };
        let names = bor.bone_names();
        let got: Vec<&str> = jaw_bones(&msb, &bsi, &bor)
            .iter()
            .filter_map(|b| names.get(*b).map(String::as_str))
            .collect();
        assert_eq!(got, want, "{stem}");
        let head = HeadMesh::extract(&msb, &bsi, &bor);
        assert_eq!(head.jaw_bones, want, "{stem}");
    }
    // The dryad's head now holds her chin: 36 more vertices mostly on the head (539 -> 575).
    if let Some((msb, bsi, bor)) = load(&corpus, "figure_boss_dryade") {
        assert_eq!(HeadMesh::extract(&msb, &bsi, &bor).head_vertex_count(), 575);
    }
}
