// SPDX-License-Identifier: GPL-3.0-or-later
//! Loose-tree corpus test: every `.drs`, `.ska`, `.ams` and `.spt` of the Faith in Destiny and
//! Demons of the Past installs, which ship their content as loose files instead of PAKs.
//!
//! Without `SPELLFORCE2_FID_INSTALL` / `SPELLFORCE2_DOTP_INSTALL` each install is skipped. Nothing
//! is written anywhere.
//!
//! The report is the same as the PAK test's (`docs/spec/SF2-ASSETS.md`): per format, files, closed,
//! failed with the reasons grouped, and the revisions seen, plus the `.drs` byte-exact round trip.
//! The two installs also carry `base` and `addon1`, so the *new* content is `addon2` (FiD) and
//! `addon3` (DotP); the per-directory note in the report shows where a revision first appears.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{dotp_install, fid_install, files_with, Tally};
use sf2_assets::drs::{Drs, Payload};
use sf2_assets::srrd::Srrd;

#[test]
#[ignore = "heavy: every .drs/.ska/.ams/.spt of the two loose installs (FiD, DotP), about 45 s here and 60 s on the SF2 lane"]
fn every_loose_drawing_resource_closes() {
    let installs = [("fid", fid_install()), ("dotp", dotp_install())];
    let mut any = false;
    for (tag, install) in installs {
        let Some(install) = install else {
            println!("{tag}: install not set, skipped");
            continue;
        };
        any = true;
        walk_install(tag, &install);
    }
    if !any {
        println!("neither SPELLFORCE2_FID_INSTALL nor SPELLFORCE2_DOTP_INSTALL is set: skipped");
    }
}

fn walk_install(tag: &str, install: &Path) {
    let mut drs_tally = Tally::default();
    let mut srrd_tally = Tally::default();
    let mut ska_tally = Tally::default();
    let mut ams_tally = Tally::default();
    let mut spt_tally = Tally::default();
    let mut by_dir: BTreeMap<String, usize> = BTreeMap::new();
    let mut classes: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut clip_types: BTreeMap<u32, usize> = BTreeMap::new();
    let mut skeleton_versions: BTreeMap<u32, usize> = BTreeMap::new();
    let mut spt_ids: BTreeMap<u32, usize> = BTreeMap::new();

    for (path, relative) in files_with(install, "drs") {
        let base = relative.split(['/', '\\']).next().unwrap_or("").to_string();
        *by_dir.entry(base).or_default() += 1;
        let Ok(bytes) = std::fs::read(&path) else {
            drs_tally.fail("unreadable".to_string(), relative);
            continue;
        };
        if Srrd::is_srrd(&bytes) {
            match Srrd::parse(&bytes) {
                Ok(srrd) => {
                    srrd_tally.ok();
                    for chunk in srrd.chunks() {
                        *classes.entry(chunk.payload.kind()).or_default() += 1;
                    }
                }
                Err(error) => srrd_tally.fail(error.to_string(), relative),
            }
            continue;
        }
        match Drs::parse(&bytes) {
            Ok(drs) => {
                if drs.to_bytes() != bytes {
                    drs_tally.fail("round trip differs".to_string(), relative.clone());
                    continue;
                }
                drs_tally.ok();
                for node in drs.nodes() {
                    *classes.entry(node.payload.kind()).or_default() += 1;
                    if !node.class_matches_name() {
                        drs_tally.fail(
                            "class word is not the name hash".to_string(),
                            relative.clone(),
                        );
                    }
                    if let Payload::Skeleton(skeleton) = &node.payload {
                        *skeleton_versions.entry(skeleton.version).or_default() += 1;
                    }
                }
                if !drs.trailing().is_empty() {
                    drs_tally.note(format!("{} B after the name table", drs.trailing().len()));
                }
            }
            Err(error) => drs_tally.fail(error.to_string(), relative),
        }
    }

    for (path, relative) in files_with(install, "ska") {
        let Ok(bytes) = std::fs::read(&path) else {
            ska_tally.fail("unreadable".to_string(), relative);
            continue;
        };
        match sf2_assets::ska::Clip::read(&bytes) {
            Ok(clip) => {
                ska_tally.ok();
                *clip_types.entry(clip.clip_type).or_default() += 1;
                for track in &clip.tracks {
                    for step in 0..=4 {
                        let t = step as f32 / 4.0;
                        if let Some(value) = clip.sample_track(track, t) {
                            if !value.iter().all(|v| v.is_finite()) {
                                ska_tally
                                    .fail("sample is not finite".to_string(), relative.clone());
                            }
                        }
                    }
                }
            }
            Err(error) => ska_tally.fail(error.to_string(), relative),
        }
    }

    for (path, relative) in files_with(install, "ams") {
        let Ok(bytes) = std::fs::read(&path) else {
            ams_tally.fail("unreadable".to_string(), relative);
            continue;
        };
        let set = sf2_assets::ams::AnimSet::parse(&bytes);
        if set.animations.is_empty() {
            ams_tally.fail("no animation entries".to_string(), relative);
        } else {
            ams_tally.ok();
        }
    }

    for (path, relative) in files_with(install, "spt") {
        let Ok(bytes) = std::fs::read(&path) else {
            spt_tally.fail("unreadable".to_string(), relative);
            continue;
        };
        match sf2_assets::spt::Spt::read(&bytes) {
            Ok(spt) => {
                if spt.signature.as_deref() != Some(sf2_assets::spt::SPT_SIGNATURE) {
                    spt_tally.fail("no signature chunk".to_string(), relative);
                    continue;
                }
                spt_tally.ok();
                if !spt.closed {
                    spt_tally.note("stream not walked to the end".to_string());
                }
                for id in &spt.ids {
                    *spt_ids.entry(*id).or_default() += 1;
                }
            }
            Err(error) => spt_tally.fail(error.to_string(), relative),
        }
    }

    println!("\n== {tag} ({}): {by_dir:?}", install.display());
    drs_tally.report("drs");
    srrd_tally.report("srrd");
    ska_tally.report("ska");
    ams_tally.report("ams");
    spt_tally.report("spt (text chunks framed)");
    println!("classes: {classes:?}");
    println!("skeleton versions: {skeleton_versions:?}");
    println!("clip types: {clip_types:?}");
    // Only the ids that occur once per file: the per-file parameter blocks. The whole inventory
    // (including the noise a byte scan finds) is in `docs/spec/SF2-ASSETS.md`, SF2-ASSETS-SPT.
    let blocks: Vec<(u32, usize)> = spt_ids
        .iter()
        .filter(|(_, count)| **count >= 400)
        .map(|(id, count)| (*id, *count))
        .collect();
    println!("spt per-file chunk ids: {blocks:?}");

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
}
