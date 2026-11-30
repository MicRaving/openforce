// SPDX-License-Identifier: GPL-3.0-or-later
//! The figure-rig census over the corpus: what the clips with no same-stem skeleton bind to.
//!
//! Run with `SPELLFORCE_CORPUS=<the unpacked corpus root>`; without it the example prints
//! what it would need and stops.

use std::collections::BTreeMap;
use std::path::PathBuf;

use sf_assets::census::model_census;
use sf_assets::figureclip::FigureVerdict;
use sf_assets::sceneclip::FigureClipNaming;

fn main() {
    let Some(root) = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let census = model_census(&root);
    let rigs = &census.figure_rigs;
    println!(
        "figure rigs: {} clips, {} bound, {} ambiguous, {} contradicted, {} absent; \
         {} figure stems, {} distinct rigs (meshes), {} distinct skeletons (bones) in the \
         corpus",
        rigs.clips,
        rigs.bound,
        rigs.ambiguous,
        rigs.contradicted,
        rigs.absent,
        rigs.figures,
        rigs.rigs,
        rigs.skeletons
    );
    println!(
        "  the figure-clip rule's named clips: {} wins, {} ties, {} losses, {} zero",
        rigs.named_wins, rigs.named_ties, rigs.named_losses, rigs.named_zero
    );
    println!(
        "  the same comparison under the corrected rule (other skeletons only, measured \
         alignment): {} wins, {} ties, {} losses, {} zero",
        rigs.skeleton_wins, rigs.skeleton_ties, rigs.skeleton_losses, rigs.skeleton_zero
    );
    println!(
        "  bound by the rest-pose signature: {}; bound because the only rival was the \
         figure's own skeleton: {}; clips whose track list sits away from the bone list: {}",
        rigs.bound_by_rig_tie, rigs.bound_by_skeleton, rigs.shifted
    );
    println!(
        "  the skeleton rule on its own: {} ambiguous, {} contradicted; the clip's own track \
         order settles {} of them and refutes {} rivals",
        rigs.skeleton_ambiguous,
        rigs.skeleton_contradicted,
        rigs.bound_by_track_order,
        rigs.refuted_rivals
    );
    println!(
        "  the rest-pose signature's own verdict: {} bound, {} ambiguous, {} contradicted, \
         {} absent; the verdicts that moved: {} by the skeleton identity, {} by the \
         alignment, {} by the rest-pose tie",
        rigs.previous_bound,
        rigs.previous_ambiguous,
        rigs.previous_contradicted,
        rigs.previous_absent,
        rigs.moved_by_skeleton,
        rigs.moved_by_alignment,
        rigs.moved_by_rest_pose,
    );

    // The alignment shifts the corpus asks for.
    let mut shifts: BTreeMap<isize, usize> = BTreeMap::new();
    for row in &rigs.rows {
        *shifts.entry(row.family_shift).or_insert(0) += 1;
    }
    println!("  the shift the figure's rig asks for: {shifts:?}");

    // The four figure-clip groups, crossed with the rig verdict.
    let mut cross: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    for row in &rigs.rows {
        let group = match &row.naming {
            Some(FigureClipNaming::Named { .. }) => "named",
            Some(FigureClipNaming::Ambiguous { .. }) => "ambiguous",
            Some(FigureClipNaming::CountMismatch { .. }) => "count_mismatch",
            _ => "no_skeleton",
        };
        let entry = cross.entry(group).or_default();
        *entry.entry(verdict_name(row.verdict)).or_insert(0) += 1;
        if row.same_rig_tie {
            *entry.entry("bound_by_rig_tie").or_insert(0) += 1;
        }
        if !row.same_skeleton_rivals.is_empty() {
            *entry.entry("same_skeleton_rivals").or_insert(0) += 1;
        }
        if row.verdict != FigureVerdict::Absent {
            match row.outside_score {
                None => *entry.entry("wins").or_insert(0) += 1,
                Some(outside) if row.family_score > outside => {
                    *entry.entry("wins").or_insert(0) += 1
                }
                Some(outside) if row.family_score == outside => {
                    *entry.entry("ties").or_insert(0) += 1
                }
                Some(_) => *entry.entry("losses").or_insert(0) += 1,
            }
        }
    }
    for (group, verdicts) in &cross {
        println!(
            "  {group}: bound={} (of which {} by the rig signature, {} with a same-skeleton \
             rival) ambiguous={} contradicted={} absent={}; score wins={} ties={} losses={}",
            verdicts.get("bound").copied().unwrap_or(0),
            verdicts.get("bound_by_rig_tie").copied().unwrap_or(0),
            verdicts.get("same_skeleton_rivals").copied().unwrap_or(0),
            verdicts.get("ambiguous").copied().unwrap_or(0),
            verdicts.get("contradicted").copied().unwrap_or(0),
            verdicts.get("absent").copied().unwrap_or(0),
            verdicts.get("wins").copied().unwrap_or(0),
            verdicts.get("ties").copied().unwrap_or(0),
            verdicts.get("losses").copied().unwrap_or(0),
        );
    }

    // The two partitions of the corpus: the meshes (the rest poses) and the skeletons (the
    // bone sets). They are not the same partition.
    let summaries = sf_assets::skeleton_summaries(&root);
    let mixed = sf_assets::mixed_rig_classes(&summaries);
    let head: Vec<&String> = mixed.iter().take(10).collect();
    println!(
        "  the rest-pose classes that hold more than one skeleton: {} of {} ({head:?})",
        mixed.len(),
        sf_assets::count_rigs(&summaries),
    );

    // The mesh side: the local bone palette names the rig's own bones.
    let palettes = sf_assets::bone_palette_census(&root);
    let wrong = palettes
        .iter()
        .filter(|pair| !pair.ids_are_rig_bones)
        .count();
    println!(
        "  bone palettes: {} pairs, {} whose ids are all the rig's own bone indices; the \
         muscleman's mesh skins {} of {} bones, the desert warrior's {} of {}",
        palettes.len(),
        palettes.len().saturating_sub(wrong),
        palettes
            .iter()
            .find(|pair| pair.stem == "figure_npc_muscleman")
            .map(|pair| pair.skinned())
            .unwrap_or_default(),
        palettes
            .iter()
            .find(|pair| pair.stem == "figure_npc_muscleman")
            .map(|pair| pair.bones)
            .unwrap_or_default(),
        palettes
            .iter()
            .find(|pair| pair.stem == "figure_npc_desertwarrior1")
            .map(|pair| pair.skinned())
            .unwrap_or_default(),
        palettes
            .iter()
            .find(|pair| pair.stem == "figure_npc_desertwarrior1")
            .map(|pair| pair.bones)
            .unwrap_or_default(),
    );

    // The figures, with their clip counts and the verdicts.
    let mut figures: BTreeMap<String, (usize, BTreeMap<&str, usize>)> = BTreeMap::new();
    let mut unnamed: BTreeMap<String, (usize, BTreeMap<&str, usize>)> = BTreeMap::new();
    for row in &rigs.rows {
        let group = matches!(
            &row.naming,
            Some(FigureClipNaming::Named { .. })
                | Some(FigureClipNaming::Ambiguous { .. })
                | Some(FigureClipNaming::CountMismatch { .. })
        );
        let figure = row.figure().unwrap_or("<none>").to_string();
        let entry = if group {
            figures.entry(figure).or_default()
        } else {
            unnamed.entry(figure).or_default()
        };
        entry.0 += 1;
        *entry.1.entry(verdict_name(row.verdict)).or_insert(0) += 1;
    }
    println!(
        "  the 940 the figure-clip rule cannot name — {} figures:",
        unnamed.len()
    );
    for (figure, (clips, verdicts)) in &unnamed {
        println!(
            "    {figure}: {clips} clips, bound={} ambiguous={} contradicted={} absent={}",
            verdicts.get("bound").copied().unwrap_or(0),
            verdicts.get("ambiguous").copied().unwrap_or(0),
            verdicts.get("contradicted").copied().unwrap_or(0),
            verdicts.get("absent").copied().unwrap_or(0),
        );
    }
    for (figure, (clips, verdicts)) in &figures {
        println!(
            "  {figure}: {clips} clips, bound={} ambiguous={} contradicted={} absent={}",
            verdicts.get("bound").copied().unwrap_or(0),
            verdicts.get("ambiguous").copied().unwrap_or(0),
            verdicts.get("contradicted").copied().unwrap_or(0),
            verdicts.get("absent").copied().unwrap_or(0),
        );
    }

    // The contradicted clips, named: a contradiction is a result, not a failure.
    for row in rigs
        .rows
        .iter()
        .filter(|r| r.verdict == FigureVerdict::Contradicted)
    {
        println!(
            "  contradicted: {} — {} (outside: {:?} at {})",
            row.clip,
            row.summary(),
            row.outside_winners,
            row.outside_score.unwrap_or_default()
        );
    }
    // The clips the clip's own track order settles: the family and the field tied, and the
    // clip's static tracks say which bone list it follows.
    for row in rigs.rows.iter().filter(|r| r.bound_by_track_order) {
        println!(
            "  track order: {} — the family ties the field at {} against {}; the witnesses \
             are {:?}, the clip witnesses {} positions, and the rivals whose bone order it \
             refutes are {:?}",
            row.clip,
            row.family_score,
            row.outside_score.unwrap_or_default(),
            row.order_witnesses,
            row.witnessed_order.len(),
            row.order_refuted,
        );
    }
    // The absent clips: the figure names no rig of the clip's size.
    for row in rigs
        .rows
        .iter()
        .filter(|r| r.verdict == FigureVerdict::Absent)
    {
        println!(
            "  absent: {} — {} (outside: {:?} at {})",
            row.clip,
            row.summary(),
            row.outside_winners,
            row.outside_score.unwrap_or_default()
        );
        if let Some(evidence) = &row.absent_evidence {
            println!(
                "      the measured null: {}; the rigs of the clip's size explain {} ({}), and \
                 no rig of any size explains more than {} ({:?})",
                evidence.summary(),
                evidence.same_size_score,
                evidence.same_size_rigs.join(", "),
                evidence.any_rig_score,
                evidence.any_rig,
            );
        }
    }
    // The ambiguous clips, named: the pose evidence cannot choose between two rigs.
    for row in rigs
        .rows
        .iter()
        .filter(|r| r.verdict == FigureVerdict::Ambiguous)
    {
        println!(
            "  ambiguous: {} — {} (outside: {:?} at {})",
            row.clip,
            row.summary(),
            row.outside_winners,
            row.outside_score.unwrap_or_default()
        );
    }
    // The clips whose track list sits away from the rig's bone list.
    for row in rigs.rows.iter().filter(|r| r.family_shift != 0) {
        println!(
            "  shifted: {} — the figure's rig needs a shift of {:+}; the family scores {} \
             against {} from the other skeletons",
            row.clip,
            row.family_shift,
            row.family_score,
            row.outside_score.unwrap_or_default()
        );
    }

    // The verdicts that moved, with their reason: a reclassification that is not silent.
    let mut moved: BTreeMap<&str, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    for row in rigs.rows.iter().filter(|r| r.change.is_some()) {
        let key = match row.change {
            Some(sf_assets::figureclip::RigChange::SameSkeletonRival) => {
                "the rival was the figure's own skeleton"
            }
            Some(sf_assets::figureclip::RigChange::ShiftedAlignment) => {
                "the clip's track list sits away from the bone list"
            }
            Some(sf_assets::figureclip::RigChange::RestPoseTie) => {
                "the rest-pose signature settled the tie"
            }
            None => "unchanged",
        };
        let figure = row.figure().unwrap_or("<none>").to_string();
        moved
            .entry(key)
            .or_default()
            .entry(figure)
            .or_default()
            .push(row.clip.clone());
    }
    for (reason, figures) in &moved {
        let total: usize = figures.values().map(|clips| clips.len()).sum();
        println!(
            "  moved ({reason}): {total} clips over {} figures",
            figures.len()
        );
        for (figure, clips) in figures {
            println!("      {figure}: {} clip(s)", clips.len());
        }
    }

    // The archives' name tables: the release itself, not the unpacked view of it.
    let pak_dir = root
        .parent()
        .map(|p| p.join("gamefiles_shard").join("pak"))
        .filter(|p| p.is_dir());
    if let Some(pak_dir) = pak_dir {
        let names = sf_assets::pak_animation_names(&pak_dir);
        let mut stems: Vec<String> = names.skeleton_stems();
        stems.sort();
        stems.dedup();
        let mut clips: Vec<String> = names.clip_stems();
        clips.sort();
        clips.dedup();
        println!(
            "pak name tables: {} archives, {} entries, {} bytes read; {} distinct .bor names, \
             {} distinct .bob names; skipped {:?}",
            names.archives,
            names.entries,
            names.bytes_read,
            stems.len(),
            clips.len(),
            names.skipped.len()
        );
        // The loose tree against the archives.
        let loose_skeletons = names_under(&root.join("animation"), "bor");
        let loose_clips = names_under(&root.join("animation"), "bob");
        let missing: Vec<&String> = stems
            .iter()
            .filter(|s| !loose_skeletons.contains(s))
            .collect();
        let extra: Vec<&String> = loose_skeletons
            .iter()
            .filter(|s| !stems.contains(s))
            .collect();
        println!(
            "  archives vs the loose tree: {} skeleton names, {} only in the archives, \
             {} only in the loose tree; {} clip names, {} only in the archives, {} only loose",
            stems.len(),
            missing.len(),
            extra.len(),
            clips.len(),
            clips.iter().filter(|c| !loose_clips.contains(c)).count(),
            loose_clips.iter().filter(|c| !clips.contains(c)).count()
        );
        if !missing.is_empty() {
            let head: Vec<&String> = missing.iter().copied().take(20).collect();
            println!("  only in the archives: {head:?}");
        }
        if !extra.is_empty() {
            let head: Vec<&String> = extra.iter().copied().take(20).collect();
            println!("  only in the loose tree: {head:?}");
        }
    } else {
        println!("pak name tables: no pak directory beside the corpus — skipped");
    }
}

/// The file stems under `dir` with the given extension.
fn names_under(dir: &std::path::Path, ext: &str) -> Vec<String> {
    let mut out = Vec::new();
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

fn verdict_name(verdict: FigureVerdict) -> &'static str {
    match verdict {
        FigureVerdict::Bound => "bound",
        FigureVerdict::Ambiguous => "ambiguous",
        FigureVerdict::Contradicted => "contradicted",
        FigureVerdict::Absent => "absent",
    }
}
