// SPDX-License-Identifier: GPL-3.0-or-later
//! The animation family census over the real corpus: the numbers the knowledge base states,
//! re-measured here (`docs/FORMATS.md` §9).
//!
//! Read semantics for every assertion below: `SPELLFORCE_CORPUS` =
//! `game_data\unpacked`; `animation` holds `.bob`/`.bor`, `skinning` holds `.bsi` + its paired
//! `skin\*.msb`, `mesh` holds `.msb` + `.msh`. Tests skip with a printed reason when the
//! corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_assets::bob::BobDocument;
use sf_assets::bor::BorDocument;
use sf_assets::bsi::{BsiDocument, SkinPairing};
use sf_assets::msh::MshDocument;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn files_with(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    fn go(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                go(&p, ext, out, depth.saturating_add(1));
            } else if p
                .extension()
                .map(|x| x.eq_ignore_ascii_case(ext))
                .unwrap_or(false)
            {
                out.push(p);
            }
        }
    }
    go(dir, ext, &mut out, 0);
    out.sort();
    out
}

#[test]
#[ignore = "heavy: walks the animation corpus, minutes"]
fn bob_census_reproduces_the_knowledge_base_exactly() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let dir = root.join("animation");
    if !dir.is_dir() {
        println!("skip: no animation directory");
        return;
    }
    let files = files_with(&dir, "bob");
    let mut identical = 0usize;
    let mut tracks = 0usize;
    let mut keys = 0usize;
    let mut rotations = 0usize;
    let mut positions = 0usize;
    let mut failures: Vec<String> = Vec::new();
    for f in &files {
        let Ok(bytes) = std::fs::read(f) else {
            failures.push(format!("read {}", f.display()));
            continue;
        };
        match BobDocument::parse(&bytes) {
            Ok(d) => {
                if d.write() == bytes {
                    identical += 1;
                } else {
                    failures.push(format!("{}: re-encode differs", f.display()));
                }
                if let Err(e) = d.validate() {
                    failures.push(format!("{}: {}", f.display(), e.join("; ")));
                }
                tracks += d.track_count();
                keys += d.key_count();
                rotations += d.rotation_key_count();
                positions += d.position_key_count();
            }
            Err(e) => failures.push(format!("{}: {e}", f.display())),
        }
    }
    assert_eq!(files.len(), 1665, "the [RW]-stated .bob population");
    assert_eq!(tracks, 115_506, "the [RW]-stated track count");
    assert_eq!(keys, 3_299_927, "the [RW]-stated total key count");
    assert_eq!(identical, 1665, "write(parse(f)) == f on every file");
    assert!(
        failures.is_empty(),
        "{} failures: {:?}",
        failures.len(),
        failures.iter().take(5).collect::<Vec<_>>()
    );
    println!(
        "bob census: {files_len} files, {tracks} tracks, {keys} keys ({rotations} rotation + {positions} position), {identical} byte-identical re-encodes",
        files_len = files.len()
    );
}

#[test]
#[ignore = "heavy: walks the animation corpus, minutes"]
fn bor_census_reads_every_skeleton_and_its_records() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let dir = root.join("animation");
    if !dir.is_dir() {
        println!("skip: no animation directory");
        return;
    }
    let files = files_with(&dir, "bor");
    let mut records = 0usize;
    let mut all_zero = true;
    let mut failures: Vec<String> = Vec::new();
    let mut identical = 0usize;
    let mut multi_root = 0usize;
    let mut root_histogram: BTreeMap<usize, usize> = BTreeMap::new();
    for f in &files {
        let Ok(bytes) = std::fs::read(f) else {
            failures.push(format!("read {}", f.display()));
            continue;
        };
        match BorDocument::parse(&bytes) {
            Ok(d) => {
                if d.write() == bytes {
                    identical += 1;
                }
                if let Err(e) = d.validate() {
                    failures.push(format!("{}: {}", f.display(), e.join("; ")));
                }
                // The forest is the shape of the skeleton: a figure is usually one tree, a
                // building or a composite several. Both load; neither is a special case.
                match d.forest() {
                    Ok(forest) => {
                        if forest.root_count() > 1 {
                            multi_root += 1;
                        }
                        *root_histogram.entry(forest.root_count()).or_insert(0) += 1;
                    }
                    Err(e) => failures.push(format!(
                        "{}: the forest does not close: {}",
                        f.display(),
                        e.join("; ")
                    )),
                }
                records += d.record_count();
                // Every `[SV<n>]` reference-pose record is `T = 0` in the whole corpus.
                for block in d.bone_blocks() {
                    for child in block.children() {
                        let t = child.record("T").and_then(|r| r.as_f32());
                        if let Some(t) = t {
                            if t != 0.0 {
                                all_zero = false;
                            }
                        }
                    }
                }
            }
            Err(e) => failures.push(format!("{}: {e}", f.display())),
        }
    }
    assert_eq!(files.len(), 1044, "the [RW]-stated .bor population");
    assert_eq!(
        records, 61_017,
        "the [RW]-stated reference-pose record count"
    );
    assert!(all_zero, "every reference-pose record is T = 0");
    assert_eq!(identical, 1044, "write(parse(f)) == f on every file");
    assert_eq!(
        multi_root, 1017,
        "the measured multi-root population: {root_histogram:?}"
    );
    assert_eq!(
        root_histogram,
        BTreeMap::from([
            (1, 27),
            (2, 949),
            (3, 27),
            (4, 7),
            (5, 4),
            (6, 18),
            (7, 1),
            (8, 1),
            (9, 2),
            (10, 1),
            (14, 2),
            (18, 5),
        ]),
        "the measured root-count histogram over 1,044 skeletons"
    );
    assert!(
        failures.is_empty(),
        "{} failures: {:?}",
        failures.len(),
        failures.iter().take(5).collect::<Vec<_>>()
    );
    println!(
        "bor census: {files_len} files, {records} records (all T=0), {multi_root} multi-root forests, {identical} byte-identical re-encodes",
        files_len = files.len()
    );
}

#[test]
#[ignore = "heavy: walks the animation corpus, minutes"]
fn the_781_bsi_sidecars_pair_one_to_one_with_skinning_meshes() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let dir = root.join("skinning");
    if !dir.is_dir() {
        println!("skip: no skinning directory");
        return;
    }
    let bsis = files_with(&dir, "bsi");
    let pairing = SkinPairing::walk(&dir);
    assert_eq!(bsis.len(), 781, "the [RW]-stated .bsi population");
    assert_eq!(pairing.paired(), 781, "one .bsi per skin\\*.msb");
    assert_eq!(
        pairing.closed(),
        781,
        "every pair closes (submesh count + closures)"
    );
    assert!(pairing.ok(), "{:?}", pairing.failures());
    assert_eq!(pairing.submeshes(), 3102, "the [RW]-stated submesh count");
    assert_eq!(pairing.vertices(), 626_663, "the [RW]-stated vertex count");
    println!(
        "bsi census: {} sidecars, {} map entries, {} influences, {} paired meshes",
        bsis.len(),
        pairing.map_entries(),
        pairing.influences(),
        pairing.paired()
    );
    for f in bsis.iter().take(1) {
        let bytes = std::fs::read(f).expect("the file walked above");
        let d = BsiDocument::parse(&bytes).expect("the census parsed it above");
        assert!(d.validate().is_ok(), "{:?}", d.audit());
    }
}

#[test]
#[ignore = "heavy: loads every skeleton, minutes"]
fn the_model_loader_loads_every_skeleton_and_binds_or_refuses_every_paired_animation() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    if !root.join("animation").is_dir() {
        println!("skip: no animation directory");
        return;
    }
    let census = sf_assets::model_census(&root);
    assert!(
        census.ok(),
        "skeleton failures {:?}, binding failures {:?}",
        census.skeleton_failures,
        census.binding_failures
    );
    assert_eq!(
        census.skeletons_loaded, 1044,
        "every .bor in the corpus loads and its forest closes"
    );
    assert_eq!(census.multi_root_skeletons, 1017);
    assert_eq!(census.roots, 2323, "the roots summed over 1,044 forests");
    assert_eq!(census.animations, 1665, "the .bob population");
    assert_eq!(
        census.animations_with_skeleton, 36,
        "the same-stem .bob/.bor population"
    );
    assert_eq!(
        census.animations_without_skeleton, 1629,
        "a .bob without a same-stem .bor is named by figure data, not by its stem"
    );

    // The binding rule: 31 of 36 pairs keep the ordinal binding; the 5 that do not are refused
    // by name instead of being truncated or padded.
    assert_eq!(census.bindings.len(), 36);
    assert_eq!(census.bound(), 31, "the ordinal pairs are unchanged");
    assert_eq!(census.refused(), 5);
    let refused: Vec<&str> = census
        .bindings
        .iter()
        .filter(|b| !b.is_bound())
        .map(|b| b.stem.as_str())
        .collect();
    assert_eq!(
        refused,
        vec![
            "building_elf_sawmill",
            "building_elf_sawmill_snow",
            "building_human_foodstore",
            "building_human_smeltingworks",
            "building_orc_foodstore",
        ],
        "the refused population is named, not counted only"
    );
    for row in census.bindings.iter().filter(|b| !b.is_bound()) {
        assert!(
            row.tracks > row.bones,
            "{}: every measured mismatch has surplus tracks ({} vs {})",
            row.stem,
            row.tracks,
            row.bones
        );
        let reason = row.refusal.as_deref().unwrap_or_default();
        assert!(
            reason.contains(&row.tracks.to_string()) && reason.contains(&row.bones.to_string()),
            "{}: the refusal carries its counts: {reason}",
            row.stem
        );
    }

    // The scene clips: every refused pair is a scene clip over a sibling skeleton, and the
    // arithmetic `bones(base) + bones(sibling) - attachment merges` closes on its track count.
    //
    // Measured here, over the whole corpus: the sibling is found by the arithmetic (several
    // skeletons close it) and then by the clip reproducing that skeleton's bones.
    struct SceneClipExpectation {
        stem: &'static str,
        tracks: usize,
        base_bones: usize,
        siblings: &'static [&'static str],
        sibling_bones: usize,
        merges: usize,
        tracks_outside: usize,
        bones_not_reproduced: usize,
    }
    let expected = [
        SceneClipExpectation {
            stem: "building_elf_sawmill",
            tracks: 35,
            base_bones: 19,
            siblings: &["building_elf_sawmill_saw", "building_elf_sawmill_saw_snow"],
            sibling_bones: 18,
            merges: 2,
            tracks_outside: 0,
            bones_not_reproduced: 0,
        },
        SceneClipExpectation {
            stem: "building_elf_sawmill_snow",
            tracks: 35,
            base_bones: 19,
            siblings: &["building_elf_sawmill_saw", "building_elf_sawmill_saw_snow"],
            sibling_bones: 18,
            merges: 2,
            tracks_outside: 0,
            bones_not_reproduced: 0,
        },
        SceneClipExpectation {
            stem: "building_human_foodstore",
            tracks: 34,
            base_bones: 26,
            siblings: &["building_human_foodstore_crane"],
            sibling_bones: 9,
            merges: 1,
            tracks_outside: 9,
            bones_not_reproduced: 7,
        },
        SceneClipExpectation {
            stem: "building_human_smeltingworks",
            tracks: 56,
            base_bones: 26,
            siblings: &["building_human_smeltingworks_ramp"],
            sibling_bones: 31,
            merges: 1,
            tracks_outside: 10,
            bones_not_reproduced: 8,
        },
        SceneClipExpectation {
            stem: "building_orc_foodstore",
            tracks: 26,
            base_bones: 21,
            siblings: &["building_orc_foodstore_box"],
            sibling_bones: 7,
            merges: 2,
            tracks_outside: 0,
            bones_not_reproduced: 0,
        },
    ];
    for expected in &expected {
        let stem = expected.stem;
        let row = census
            .bindings
            .iter()
            .find(|b| b.stem == stem)
            .unwrap_or_else(|| panic!("{stem} is in the refused population"));
        assert_eq!(
            row.tracks, expected.tracks,
            "{stem}: the clip's track count"
        );
        assert_eq!(
            row.bones, expected.base_bones,
            "{stem}: the base skeleton's bone count"
        );
        let scene = row
            .scene_clip
            .as_ref()
            .unwrap_or_else(|| panic!("{stem}: a refused pair is measured"));
        assert!(
            scene.arithmetic_closes(),
            "{stem}: the scene arithmetic closes for a sibling"
        );
        let reproduced: Vec<&str> = scene
            .reproduced_siblings()
            .iter()
            .filter_map(|d| d.member(1).map(|m| m.skeleton.as_str()))
            .collect();
        assert_eq!(
            reproduced, expected.siblings,
            "{stem}: the skeleton the clip reproduces (the twins are pose-identical)"
        );
        for diagnosis in scene.reproduced_siblings() {
            assert!(diagnosis.arithmetic_closes());
            assert_eq!(
                diagnosis.attachment_merges, expected.merges,
                "{stem}: the merges"
            );
            assert_eq!(
                diagnosis.member(1).map(|m| m.bones),
                Some(expected.sibling_bones)
            );
            assert_eq!(
                diagnosis.tracks_outside_members, expected.tracks_outside,
                "{stem}: the tracks that reproduce no shipped pose"
            );
            assert_eq!(
                diagnosis.bones_not_reproduced, expected.bones_not_reproduced,
                "{stem}: the bones no track reproduces"
            );
            // The models' tracks interleave, so there is no split point to recover.
            assert!(
                !diagnosis.split_is_contiguous(),
                "{stem}: the two models' tracks are not two blocks"
            );
            assert!(
                diagnosis.model_switches() > 1,
                "{stem}: the tracks interleave"
            );
        }
    }

    // The clips with no same-stem skeleton: a figure names its clip through its own data, and
    // the naming reaches 674 of the 1,629. The rest are counted, not guessed.
    assert_eq!(
        census.figure_clips.clips, 1629,
        "the clips with no same-stem skeleton"
    );
    assert_eq!(
        census.figure_clips.named_by_figure_stem, 674,
        "the clips whose figure stem names one skeleton with a matching bone count"
    );
    assert_eq!(
        census.figure_clips.ambiguous, 6,
        "the clips two figure stems name, with equal bone counts"
    );
    assert_eq!(
        census.figure_clips.count_mismatch, 9,
        "the clips a figure stem names, whose bone count does not match"
    );
    assert_eq!(
        census.figure_clips.no_skeleton, 940,
        "the clips whose figure's skeleton is not in the corpus"
    );
    assert_eq!(
        census.figure_clips.named_by_figure_stem
            + census.figure_clips.ambiguous
            + census.figure_clips.count_mismatch
            + census.figure_clips.no_skeleton,
        census.figure_clips.clips,
        "the four groups partition the clips with no same-stem skeleton"
    );
    println!(
        "model census: {loaded}/{files} .bor loaded ({multi} multi-root), {bound}/{pairs} .bob bound \
         ordinally, {refused} refused by name, {unpaired} .bob named by figure data",
        loaded = census.skeletons_loaded,
        files = 1044,
        multi = census.multi_root_skeletons,
        bound = census.bound(),
        pairs = census.bindings.len(),
        refused = census.refused(),
        unpaired = census.animations_without_skeleton,
    );
}

#[test]
#[ignore = "heavy: walks the animation corpus, minutes"]
fn the_figure_rig_binding_covers_the_clips_with_no_same_stem_skeleton() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    if !root.join("animation").is_dir() {
        println!("skip: no animation directory");
        return;
    }
    let census = sf_assets::model_census(&root);
    let rigs = &census.figure_rigs;

    // Every clip with no same-stem skeleton is measured against every shipped rig.
    assert_eq!(rigs.clips, 1629, "the clips with no same-stem skeleton");
    assert_eq!(
        rigs.bound + rigs.ambiguous + rigs.contradicted + rigs.absent,
        rigs.clips,
        "the four verdicts partition the clips"
    );
    assert_eq!(
        rigs.bound, 1620,
        "the clips whose figure names the clip's rig"
    );
    assert_eq!(
        rigs.ambiguous, 0,
        "no clip's figure names a skeleton another skeleton of the same size explains as well: \
         the clip's own track order settles the tie the score cannot"
    );
    assert_eq!(
        rigs.contradicted, 0,
        "no clip's figure is refuted once the rival is measured by skeleton and not by mesh"
    );
    assert_eq!(
        rigs.absent, 9,
        "the clips whose figure names no rig of their size"
    );
    assert_eq!(
        rigs.figures, 107,
        "the distinct figure stems the clips name"
    );
    assert_eq!(rigs.rigs, 487, "the distinct rigs (meshes) in the corpus");
    assert_eq!(
        rigs.skeletons, 285,
        "the distinct skeletons (bone sets) in the corpus"
    );

    // The rest-pose signature's own verdict, kept so the change is auditable: the same
    // measurement with the mesh's field instead of the skeleton's.
    assert_eq!(
        (
            rigs.previous_bound,
            rigs.previous_ambiguous,
            rigs.previous_contradicted,
            rigs.previous_absent
        ),
        (1507, 31, 82, 9),
        "the rest-pose signature's own verdict over the 1,629"
    );
    assert_eq!(
        (
            rigs.moved_by_skeleton,
            rigs.moved_by_alignment,
            rigs.moved_by_rest_pose
        ),
        (100, 13, 0),
        "the verdicts that moved, by their reason"
    );
    assert_eq!(
        rigs.shifted, 13,
        "the clips whose track list sits away from the rig's bone list"
    );

    // The previous wave's comparison, measured the same way — the named skeleton against the
    // **best** rival of the same size. The previous wave compared against a single rival,
    // which is why its wins are more; the losses and the zeros are the same population.
    assert_eq!(
        (rigs.named_wins, rigs.named_ties, rigs.named_losses),
        (432, 193, 49),
        "the 674 named clips against the best rival of the same size"
    );
    assert_eq!(
        rigs.named_zero, 13,
        "the named clips whose skeleton reproduces nothing"
    );

    // The same comparison under the corrected rule: the named file's best alignment against
    // the best file of every **other skeleton** of the same size.
    assert_eq!(
        (
            rigs.skeleton_wins,
            rigs.skeleton_ties,
            rigs.skeleton_losses,
            rigs.skeleton_zero
        ),
        (660, 14, 0, 0),
        "the 674 named clips against the best other skeleton of the same size"
    );

    // The 940 the previous wave could not name: their rigs are shipped under the mesh
    // variant's names, so the name relation runs the other way.
    let mut no_skeleton = (0usize, 0usize, 0usize, 0usize);
    let mut named = (0usize, 0usize, 0usize, 0usize);
    for row in &rigs.rows {
        let target = match &row.naming {
            Some(sf_assets::sceneclip::FigureClipNaming::Named { .. }) => &mut named,
            Some(sf_assets::sceneclip::FigureClipNaming::Ambiguous { .. }) => continue,
            Some(sf_assets::sceneclip::FigureClipNaming::CountMismatch { .. }) => continue,
            _ => &mut no_skeleton,
        };
        match row.verdict {
            sf_assets::figureclip::FigureVerdict::Bound => target.0 += 1,
            sf_assets::figureclip::FigureVerdict::Ambiguous => target.1 += 1,
            sf_assets::figureclip::FigureVerdict::Contradicted => target.2 += 1,
            sf_assets::figureclip::FigureVerdict::Absent => target.3 += 1,
        }
    }
    assert_eq!(
        no_skeleton,
        (940, 0, 0, 0),
        "the 940: bound, ambiguous, contradicted, absent — none is absent"
    );
    assert_eq!(
        named,
        (674, 0, 0, 0),
        "the 674: bound, ambiguous, contradicted, absent"
    );

    // The four the previous wave left ambiguous: the muscleman's crossbow animations tied
    // with the desert warrior's rig, which is the same 61 bones with the shield bone at
    // another index. The clip's **own track order** settles them.
    //
    // The "before" is kept: the skeleton rule on its own — the score comparison without the
    // track order — leaves exactly these four ambiguous.
    assert_eq!(
        (rigs.skeleton_ambiguous, rigs.skeleton_contradicted),
        (4, 0),
        "the skeleton rule on its own leaves four clips ambiguous and none contradicted"
    );
    assert_eq!(
        rigs.bound_by_track_order, 4,
        "four clips are bound because the clip's own track order refutes the rival's bone order"
    );
    let by_track_order: Vec<&str> = rigs
        .rows
        .iter()
        .filter(|row| row.bound_by_track_order)
        .map(|row| row.clip.as_str())
        .collect();
    assert_eq!(
        by_track_order,
        vec![
            "figure_npc_muscleman_attackcrossbow",
            "figure_npc_muscleman_attackcrossbow2",
            "figure_npc_muscleman_attackcrossbow_aim_1",
            "figure_npc_muscleman_attackcrossbow_shoot_1",
        ],
        "the clips the track order settles are named, not counted only"
    );
    for row in rigs.rows.iter().filter(|row| row.bound_by_track_order) {
        assert_eq!(
            row.skeleton_verdict,
            sf_assets::figureclip::FigureVerdict::Ambiguous,
            "the score comparison alone could not settle this one"
        );
        assert_eq!(row.family_score, row.outside_score.unwrap_or_default());
        assert_eq!(
            row.order_witnesses,
            vec![
                "figure_human_worker_cold".to_string(),
                "figure_human_worker_cold2".to_string(),
                "figure_human_worker_empyria_blue".to_string(),
                "figure_human_worker_empyria_green".to_string(),
                "figure_human_worker_empyria_red".to_string(),
                "figure_human_worker_warm".to_string(),
            ],
            "the mesh the clip was cut on: six files, one bone order"
        );
        assert_eq!(
            row.witnessed_order.len(),
            26,
            "the clip's static tracks witness 26 positions"
        );
        // The three permuted positions: the witness carries the shield at 49, and the
        // desert warrior carries it at 51 — that is what the clip's own tracks say.
        let witnessed = |index: usize| {
            row.witnessed_order
                .iter()
                .find(|(position, _)| *position == index)
                .map(|(_, name)| name.as_str())
        };
        assert_eq!(witnessed(49), Some("bip_human L Forearm shield"));
        assert_eq!(witnessed(50), Some("bip_human Bone12"));
        assert_eq!(witnessed(51), Some("bip_human Bone13"));
        assert_eq!(
            row.order_refuted,
            vec![
                "figure_npc_desertwarrior1".to_string(),
                "figure_npc_desertwarrior2".to_string(),
            ],
            "the rivals the clip's track order refutes"
        );
        assert_eq!(
            row.rig.as_deref(),
            Some("figure_npc_muscleman"),
            "the clip binds to the muscleman's own rig"
        );
    }

    // The ambiguous population is empty: no clip's figure names a skeleton another skeleton
    // of the same size explains as well.
    let ambiguous: Vec<&str> = rigs
        .rows
        .iter()
        .filter(|row| row.verdict == sf_assets::figureclip::FigureVerdict::Ambiguous)
        .map(|row| row.clip.as_str())
        .collect();
    assert!(
        ambiguous.is_empty(),
        "no clip is left ambiguous: {ambiguous:?}"
    );

    // The thirteen that needed the alignment: the elf queen's clips sit one place along the
    // queen's bone list, and the queen's own rig then explains them.
    let shifted: Vec<&str> = rigs
        .rows
        .iter()
        .filter(|row| row.family_shift != 0)
        .map(|row| row.clip.as_str())
        .collect();
    assert_eq!(shifted.len(), 13, "the elf queen's clips");
    assert!(
        shifted
            .iter()
            .all(|clip| clip.starts_with("figure_npc_elf_queen")),
        "only the elf queen's clips sit away from the bone list"
    );
    for row in rigs.rows.iter().filter(|row| row.family_shift != 0) {
        assert_eq!(row.family_shift, -1, "the clip sits one place along");
        assert!(
            row.family_score >= 19,
            "the queen's own rig explains the clip"
        );
        assert_eq!(
            row.change,
            Some(sf_assets::figureclip::RigChange::ShiftedAlignment),
            "the verdict moved because of the alignment"
        );
    }

    // The nine clips whose figure names no rig of their size: the aria fountain's levels
    // (six tracks against a four-bone rig), the giant bronze's idle-still (79 tracks against
    // a 55-bone rig) and the muscleman's resolve-friend (60 tracks against 61 bones).
    let absent: Vec<&str> = rigs
        .rows
        .iter()
        .filter(|row| row.verdict == sf_assets::figureclip::FigureVerdict::Absent)
        .map(|row| row.clip.as_str())
        .collect();
    assert_eq!(
        absent,
        vec![
            "figure_boss_giant_bronce_idle_still",
            "figure_npc_muscleman_resolvefriend",
            "worlditem_ariafountain_level01",
            "worlditem_ariafountain_level02",
            "worlditem_ariafountain_level03",
            "worlditem_ariafountain_level04",
            "worlditem_ariafountain_level05",
            "worlditem_ariafountain_level06",
            "worlditem_ariafountain_level07",
        ],
        "the absent clips are named, not counted only"
    );

    // The nine absent clips carry a **measured null**: the release ships the figure's rig,
    // but not one of the clip's size, and the measurement says how far any shipped rig gets.
    for row in rigs
        .rows
        .iter()
        .filter(|row| row.verdict == sf_assets::figureclip::FigureVerdict::Absent)
    {
        let evidence = row
            .absent_evidence
            .as_ref()
            .expect("an absent clip carries its measured null");
        assert_eq!(evidence.tracks, row.tracks);
        assert!(
            !evidence.figure_bone_counts.is_empty(),
            "{}: the release ships the figure's rig",
            row.clip
        );
        assert!(
            !evidence.figure_bone_counts.contains(&evidence.tracks),
            "{}: the figure's rigs hold {:?} bones, none of them the clip's {}",
            row.clip,
            evidence.figure_bone_counts,
            evidence.tracks
        );
        assert_eq!(
            evidence.same_size_score, 0,
            "{}: no rig of the clip's size explains a single track",
            row.clip
        );
    }
    let null = |stem: &str| {
        rigs.rows
            .iter()
            .find(|row| row.clip == stem)
            .and_then(|row| row.absent_evidence.clone())
            .expect("the clip is in the absent population")
    };
    // The aria fountain: six tracks; the fountain's own four bones explain the first four
    // tracks and the release ships no two-bone rig for the other two.
    let fountain = null("worlditem_ariafountain_level01");
    assert_eq!(fountain.figure_bone_counts, vec![4]);
    assert_eq!(fountain.any_rig_score, 4);
    assert_eq!(fountain.any_rig, vec!["worlditem_ariafountain".to_string()]);
    // The giant bronze's idle-still: 55 tracks against a 79-bone rig, and no rig of any size
    // explains more than one track.
    let bronze = null("figure_boss_giant_bronce_idle_still");
    assert_eq!(bronze.figure_bone_counts, vec![79]);
    assert_eq!(bronze.any_rig_score, 1);
    // The muscleman's resolve-friend: 60 tracks against a 61-bone rig; the only rigs of 60
    // bones are the orc siege's, and they explain nothing, while the bip_human rigs (61
    // bones) explain 12 — the clip's track list is the bip_human list with one bone fewer.
    let resolve = null("figure_npc_muscleman_resolvefriend");
    assert_eq!(resolve.figure_bone_counts, vec![61]);
    assert_eq!(resolve.same_size_score, 0);
    assert_eq!(
        resolve.same_size_rigs,
        vec![
            "figure_orc_siege_cold".to_string(),
            "figure_orc_siege_cold2".to_string(),
            "figure_orc_siege_warm".to_string(),
            "figure_orc_siege_warm2".to_string(),
        ],
        "the only rigs of 60 bones are the orc siege's"
    );
    assert_eq!(resolve.any_rig_score, 12);

    // A bound clip carries its figure's name and the rig it binds to.
    let bear = rigs
        .rows
        .iter()
        .find(|row| row.clip == "figure_animal_bear_idle")
        .expect("the bear's idle clip is in the population");
    assert_eq!(bear.figure(), Some("figure_animal_bear"));
    assert!(bear.is_bound());
    assert_eq!(
        bear.family,
        vec![
            "figure_animal_bear_black".to_string(),
            "figure_animal_bear_brown".to_string(),
            "figure_animal_bear_ice".to_string(),
        ],
        "the bear's rig is shipped under the mesh variant's names"
    );
    println!(
        "figure rigs: {clips} clips, {bound} bound, {ambiguous} ambiguous, {contradicted} \
         contradicted, {absent} absent; {figures} figure stems, {rig_count} distinct rigs \
         (meshes), {skeleton_count} distinct skeletons (bones)",
        clips = rigs.clips,
        bound = rigs.bound,
        ambiguous = rigs.ambiguous,
        contradicted = rigs.contradicted,
        absent = rigs.absent,
        figures = rigs.figures,
        rig_count = rigs.rigs,
        skeleton_count = rigs.skeletons,
    );
}

/// The **skeleton identity** — the check the corrected rule stands on — asserted on the
/// corpus, with a planted wrong binding that has to fail it.
#[test]
#[ignore = "heavy: walks the animation corpus, minutes"]
fn the_skeleton_identity_separates_the_bones_from_the_mesh() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    if !root.join("animation").is_dir() {
        println!("skip: no animation directory");
        return;
    }
    let summaries = sf_assets::skeleton_summaries(&root);
    let find = |stem: &str| {
        summaries
            .iter()
            .find(|summary| summary.stem == stem)
            .unwrap_or_else(|| panic!("the corpus ships {stem}"))
    };

    // The bear's two fur variants: one skeleton, two meshes.
    let bear_black = find("figure_animal_bear_black");
    let bear_brown = find("figure_animal_bear_brown");
    assert!(sf_assets::same_skeleton(bear_black, bear_brown));
    assert!(!sf_assets::same_rig(bear_black, bear_brown), "two meshes");
    // The ice bear is another model with its own bone set: every bone is renamed after it.
    let bear_ice = find("figure_animal_bear_ice");
    assert!(
        !sf_assets::same_skeleton(bear_black, bear_ice),
        "the ice bear renames every bone after itself"
    );
    assert_eq!(
        sf_assets::count_skeletons(&summaries),
        285,
        "the corpus carries 285 bone sets, not 487 meshes"
    );

    // The muscleman and the human: one skeleton, two meshes — the muscleman is a
    // re-proportioned human, so the reference poses differ by up to 1.4.
    let muscleman = find("figure_npc_muscleman");
    let human = find("figure_human_mentalist_cold");
    assert!(
        sf_assets::same_skeleton(muscleman, human),
        "the same 61 bones under a figure's own name"
    );
    assert!(!sf_assets::same_rig(muscleman, human), "two meshes");

    // The elf and the darkelf: different skeletons.
    let elf = find("figure_elf_ranger_cold");
    let darkelf = find("figure_darkelf_siege_cold");
    assert!(!sf_assets::same_skeleton(elf, darkelf));

    // The elf and the dervish: the same skeleton under another name.
    let dervish = find("figure_npc_dervish");
    assert!(sf_assets::same_skeleton(elf, dervish));

    // The elf queen: the elf skeleton with the root and the pelvis renamed after the druid.
    let queen = find("figure_npc_elf_queen");
    assert!(sf_assets::same_skeleton(elf, queen));

    // The desert warrior: the same 61 bones as the muscleman, but the shield bone sits at
    // another index. A different **order** is a different skeleton, because the ordinal
    // binding depends on it — and this is the check that keeps the four muscleman crossbow
    // clips ambiguous instead of binding them to the desert warrior.
    let desert = find("figure_npc_desertwarrior1");
    assert!(
        !sf_assets::same_skeleton(muscleman, desert),
        "a permuted bone order is another skeleton"
    );

    // The planted wrong binding: a rig of another skeleton must not pass for the figure's
    // own. Bind the bear's idle clip to the bear's rig and check that the wolf's rig is not
    // taken for the same skeleton.
    let bear_clip = sf_assets::bob::BobDocument::load(
        &root.join("animation").join("figure_animal_bear_idle.bob"),
    )
    .expect("the bear's idle clip reads");
    let row = sf_assets::bind_figure_clip("figure_animal_bear_idle", &bear_clip, &summaries);
    assert_eq!(row.verdict, sf_assets::figureclip::FigureVerdict::Bound);
    assert!(
        !row.same_skeleton_rivals
            .contains(&"figure_animal_wolf_grey".to_string()),
        "the wolf's rig is another skeleton, not a rival of the same bones"
    );
    let wolf = find("figure_animal_wolf_grey");
    assert!(!sf_assets::same_skeleton(bear_black, wolf));

    // The planted wrong binding the corpus actually carries: the muscleman's clip is cut on
    // the human's proportions, and the rest-pose signature would bind it to the human's rig.
    // The skeleton identity must refuse that binding: the two carry the same bones, so the
    // human's file is not a second rig of the clip.
    let muscleman_clip = sf_assets::bob::BobDocument::load(
        &root.join("animation").join("figure_npc_muscleman_idle.bob"),
    )
    .expect("the muscleman's idle clip reads");
    let row = sf_assets::bind_figure_clip("figure_npc_muscleman_idle", &muscleman_clip, &summaries);
    assert_eq!(row.verdict, sf_assets::figureclip::FigureVerdict::Bound);
    assert_eq!(
        row.family,
        vec!["figure_npc_muscleman".to_string()],
        "the muscleman's clip binds to the muscleman's own rig"
    );
    assert!(
        row.same_skeleton_rivals
            .contains(&"figure_human_mentalist_cold".to_string()),
        "the human's rig is the same bones, so it is not a rival"
    );
    assert_eq!(
        row.previous_verdict,
        sf_assets::figureclip::FigureVerdict::Contradicted,
        "the rest-pose signature would have bound it to the human's rig"
    );

    // The two partitions of the corpus: the meshes (the rest poses) and the skeletons (the
    // bone sets). The rest-pose classes refine the skeleton classes, with one exception: a
    // pair of files with identical poses and 16 different bone names.
    let mixed = sf_assets::mixed_rig_classes(&summaries);
    assert_eq!(
        mixed,
        vec!["figure_npc_treewraith".to_string()],
        "one rest-pose class holds two skeletons"
    );
}

#[test]
#[ignore = "heavy: walks the animation corpus, minutes"]
fn the_meshes_bone_palette_names_the_rigs_own_bones() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let pairs = sf_assets::bone_palette_census(&root);
    assert_eq!(
        pairs.len(),
        781,
        "every .bsi has a same-stem .bor, and every pair is measured"
    );
    let wrong: Vec<&str> = pairs
        .iter()
        .filter(|pair| !pair.ids_are_rig_bones)
        .map(|pair| pair.stem.as_str())
        .collect();
    assert!(
        wrong.is_empty(),
        "every palette id is an index of the rig's own bone list: {wrong:?}"
    );
    // The claim is not the trivial one: 776 of the 781 palettes are a *sparse* subset of
    // the rig's bone list, so they do not merely number the bones from zero.
    let sparse = pairs
        .iter()
        .filter(|pair| {
            let all: Vec<u32> = (0..pair.bones as u32).collect();
            pair.palette_ids != all
        })
        .count();
    assert_eq!(
        sparse, 776,
        "the palettes are sparse subsets of the rig's bones"
    );

    // The muscleman and the desert warrior: the mesh's skinning and the rig's own bone
    // list, and the three bones whose index the two rigs disagree about.
    let find = |stem: &str| {
        pairs
            .iter()
            .find(|pair| pair.stem == stem)
            .unwrap_or_else(|| panic!("the corpus pairs {stem}"))
    };
    let muscleman = find("figure_npc_muscleman");
    assert_eq!(muscleman.bones, 61);
    assert_eq!(muscleman.skinned(), 30);
    assert!(
        muscleman.palette_only().is_empty(),
        "the muscleman's palette names exactly the bones its mesh skins"
    );
    assert!(
        !muscleman.skinned_bones.contains(&49)
            && !muscleman.skinned_bones.contains(&50)
            && !muscleman.skinned_bones.contains(&51),
        "the muscleman's mesh skins none of the three bones the two rigs permute"
    );
    for stem in ["figure_npc_desertwarrior1", "figure_npc_desertwarrior2"] {
        let desert = find(stem);
        assert_eq!(desert.bones, 61);
        assert_eq!(desert.skinned(), 33);
        assert!(
            desert.palette_only().is_empty(),
            "{stem}: the palette names exactly the bones its mesh skins"
        );
        assert!(
            desert.skinned_bones.contains(&49),
            "{stem}: the mesh skins the bone at its own index 49"
        );
    }
    println!(
        "bone palettes: {} pairs, {} sparse; the muscleman's mesh skins {} bones, the desert \
         warrior's {}",
        pairs.len(),
        sparse,
        find("figure_npc_muscleman").skinned(),
        find("figure_npc_desertwarrior1").skinned(),
    );
}

#[test]
#[ignore = "heavy: walks the archives, minutes"]
fn the_archives_name_no_animation_file_the_loose_tree_lacks() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let Some(pak_dir) = pak_dir(&root) else {
        println!("skip: no pak directory beside the corpus");
        return;
    };
    let names = sf_assets::pak_animation_names(&pak_dir);
    assert!(
        names.skipped.is_empty(),
        "every archive's name table reads: {:?}",
        names.skipped
    );
    assert_eq!(names.archives, 23, "the archive count of the release");
    assert_eq!(names.entries, 59_587, "the entries the archives name");
    let mut skeleton_stems = names.skeleton_stems();
    skeleton_stems.sort();
    skeleton_stems.dedup();
    let mut clip_stems = names.clip_stems();
    clip_stems.sort();
    clip_stems.dedup();
    assert_eq!(
        skeleton_stems.len(),
        1042,
        "the .bor names the release ships"
    );
    assert_eq!(clip_stems.len(), 1665, "the .bob names the release ships");

    // The loose tree against the archives: the release ships nothing the loose tree lacks.
    let loose_skeletons = loose_stems(&root.join("animation"), "bor");
    let loose_clips = loose_stems(&root.join("animation"), "bob");
    let only_archives: Vec<&String> = skeleton_stems
        .iter()
        .filter(|stem| !loose_skeletons.contains(stem))
        .collect();
    assert!(
        only_archives.is_empty(),
        "no skeleton is shipped only in the archives: {only_archives:?}"
    );
    let only_archives: Vec<&String> = clip_stems
        .iter()
        .filter(|stem| !loose_clips.contains(stem))
        .collect();
    assert!(
        only_archives.is_empty(),
        "no clip is shipped only in the archives: {only_archives:?}"
    );
    // The loose tree carries two extra files the release does not ship under that name: the
    // Explorer copies of `building_dwarf_headquarter_medium` and
    // `figure_hero_female_chest_plate_silver`.
    let only_loose: Vec<&String> = loose_skeletons
        .iter()
        .filter(|stem| !skeleton_stems.contains(stem))
        .collect();
    assert_eq!(
        only_loose,
        vec![
            "building_dwarf_headquarter_medium (2)",
            "figure_hero_female_chest_plate_silver (2)",
        ],
        "the loose tree's two local copies"
    );
    println!(
        "pak name tables: {archives} archives, {entries} entries, {bytes} bytes read; \
         {skeletons} .bor names, {clips} .bob names",
        archives = names.archives,
        entries = names.entries,
        bytes = names.bytes_read,
        skeletons = skeleton_stems.len(),
        clips = clip_stems.len(),
    );
}

/// The PAK directory: the install's `pak` folder, or the one beside the corpus.
fn pak_dir(corpus_root: &Path) -> Option<PathBuf> {
    if let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    {
        let inside = install.join("pak");
        if inside.is_dir() {
            return Some(inside);
        }
        if install
            .extension()
            .map(|e| e.eq_ignore_ascii_case("pak"))
            .unwrap_or(false)
        {
            return Some(install);
        }
    }
    let beside = corpus_root
        .parent()
        .map(|p| p.join("gamefiles_shard").join("pak"))
        .filter(|p| p.is_dir());
    beside
}

/// The file stems under `dir` with the given extension.
fn loose_stems(dir: &Path, ext: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path
            .extension()
            .map(|e| e.eq_ignore_ascii_case(ext))
            .unwrap_or(false)
        {
            if let Some(stem) = path.file_stem() {
                out.push(stem.to_string_lossy().to_lowercase());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[test]
#[ignore = "heavy: walks every mesh, minutes"]
fn msh_census_reads_every_krass_mesh_and_preserves_its_sections() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let dir = root.join("mesh");
    if !dir.is_dir() {
        println!("skip: no mesh directory");
        return;
    };
    let files = files_with(&dir, "msh");
    let mut sections = sf_assets::msh::MshSectionCensus::default();
    let mut vertices = 0usize;
    let mut polygons = 0usize;
    let mut materials = 0usize;
    let mut failures: Vec<String> = Vec::new();
    let mut identical = 0usize;
    for f in &files {
        let Ok(bytes) = std::fs::read(f) else {
            failures.push(format!("read {}", f.display()));
            continue;
        };
        match MshDocument::parse(&bytes) {
            Ok(d) => {
                if d.write() == bytes {
                    identical += 1;
                } else {
                    failures.push(format!("{}: re-encode differs", f.display()));
                }
                if let Err(e) = d.validate() {
                    failures.push(format!("{}: {}", f.display(), e.join("; ")));
                }
                sections = sections + d.sections();
                vertices += d.vertices().len();
                polygons += d.polygons().len();
                materials += d.materials().len();
                // Preservation: nothing is dropped and nothing is invented.
                if d.opaque_sections() + d.untouched_sections() + d.untyped_lines() == 0
                    && sections.total > 0
                {
                    // This is a statement about *some* files (the small effect meshes), not
                    // a corpus invariant - so it must not be an assertion here.
                }
            }
            Err(e) => failures.push(format!("{}: {e}", f.display())),
        }
    }
    assert_eq!(files.len(), 36, "the .msh population in mesh\\");
    assert!(
        sections.reconciles(),
        "the section census reconciles: {sections:?}"
    );
    assert_eq!(identical, files.len(), "write(parse(f)) == f on every file");
    assert!(
        failures.is_empty(),
        "{} failures: {:?}",
        failures.len(),
        failures.iter().take(5).collect::<Vec<_>>()
    );
    println!(
        "msh census: {n} files, {vertices} vertices, {polygons} polygons, {materials} materials, {sec} sections ({identical} byte-identical)",
        n = files.len(),
        sec = sections.total,
    );
}
