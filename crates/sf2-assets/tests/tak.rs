// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: every `.tak` of the three installs parses and writes back byte for byte.
//!
//! The Gold takes live in the PAKs (`base\script\dialogcameratakes\` and each campaign map's
//! `camera\` folder); Faith in Destiny's and Demons of the Past's are loose files. Per install the
//! test opens the mount read-only, reads every `.tak`, parses it, writes it back and compares the
//! bytes, then samples the takes and asserts every value is finite.
//!
//! Run with `cargo test -p sf2-assets --test all tak -- --nocapture` to see the census.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{dotp_install, fid_install, files_with, install, mount};
use sf2_assets::tak::{Take, Takes, TrackKind};

/// One install's census.
#[derive(Default)]
struct Census {
    files: usize,
    takes: usize,
    keys: usize,
    with_up: usize,
    script_tags: usize,
    rel_rotations: usize,
    cameras: usize,
    kinds: BTreeMap<&'static str, usize>,
    min_duration: f64,
    max_duration: f64,
    names: Vec<String>,
    /// File name -> take duration, for the specific takes a rule names.
    durations: BTreeMap<String, f64>,
}

impl Census {
    fn count_kind(&mut self, kind: Option<TrackKind>) {
        let name = match kind {
            Some(TrackKind::FixedPosition) => "fixed position",
            Some(TrackKind::Interpolated) => "interpolated",
            Some(TrackKind::JumpCut) => "jump cut",
            Some(TrackKind::ScriptTag) => "script tag",
            Some(TrackKind::Other(_)) => "other",
            None => "no Type",
        };
        *self.kinds.entry(name).or_default() += 1;
    }

    fn take(&mut self, name: &str, take: &Take) {
        self.takes += 1;
        self.keys += take.source.keys.len() + take.target.keys.len();
        self.with_up += take
            .source
            .keys
            .iter()
            .chain(take.target.keys.iter())
            .filter(|key| key.up.is_some())
            .count();
        self.script_tags += usize::from(take.source.script_tag().is_some())
            + usize::from(take.target.script_tag().is_some());
        self.rel_rotations += usize::from(take.source.relative_rotation())
            + usize::from(take.target.relative_rotation());
        self.count_kind(take.source.kind());
        self.count_kind(take.target.kind());
        let duration = take.duration();
        if self.takes == 1 {
            self.min_duration = duration;
            self.max_duration = duration;
        } else {
            self.min_duration = self.min_duration.min(duration);
            self.max_duration = self.max_duration.max(duration);
        }
        if take.camera_at(0.0).is_some() {
            self.cameras += 1;
        }
        self.names.push(name.to_string());
        self.durations.insert(name.to_ascii_lowercase(), duration);
    }

    fn report(&self, install: &str) {
        println!(
            "\n{install}: {} files, {} takes, {} keyframes, {} with UpVector, {} script tags, {} RelRotation",
            self.files, self.takes, self.keys, self.with_up, self.script_tags, self.rel_rotations
        );
        println!(
            "   tracks by Type: {:?}; both tracks sample for {} takes",
            self.kinds, self.cameras
        );
        println!(
            "   duration {:.3} s to {:.3} s",
            self.min_duration, self.max_duration
        );
    }
}

/// Read, parse, round-trip and sample one file.
fn check(census: &mut Census, name: &str, bytes: &[u8]) {
    let takes = Takes::parse(bytes).unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_eq!(takes.len(), 1, "{name}: one <Take> per file");
    assert_eq!(
        takes.write(),
        bytes,
        "{name}: the writer reproduces the file byte for byte"
    );
    let take = &takes.takes[0];
    assert!(!take.name.is_empty(), "{name}: the take has a name");
    census.take(name, take);
    for seconds in [0.0, take.duration() / 2.0, take.duration()] {
        if let Some(camera) = take.camera_at(seconds) {
            for value in camera
                .position
                .iter()
                .chain(camera.look_at.iter())
                .chain([&camera.fov, &camera.up])
            {
                assert!(value.is_finite(), "{name}: camera at {seconds} is finite");
            }
            assert!(camera.fov > 0.0, "{name}: a positive field of view");
        }
    }
    // The first key is the sample at the start, for every kind that has keys.
    for track in [&take.source, &take.target] {
        if let (Some(first), Some(sampled)) = (track.keys.first(), track.sample(f64::MIN)) {
            assert_eq!(
                sampled.position,
                [
                    first.position[0].value,
                    first.position[1].value,
                    first.position[2].value
                ],
                "{name}"
            );
        }
        // An interpolated track clamps on its last key; a held one does too.
        if let (Some(last), Some(sampled)) = (track.keys.last(), track.sample(f64::MAX)) {
            assert_eq!(
                sampled.position,
                [
                    last.position[0].value,
                    last.position[1].value,
                    last.position[2].value
                ],
                "{name}"
            );
        }
    }
}

/// Every `.tak` name of a mounted install: the archives' entries first, then the loose tree.
fn files_of(install: &Path) -> Vec<(String, Vec<u8>)> {
    let mounted = mount(install);
    let mut out: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for name in mounted.keys() {
        if name.to_ascii_lowercase().ends_with(".tak") {
            let bytes = mounted
                .read(name)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            out.insert(name.to_ascii_lowercase(), bytes);
        }
    }
    for (path, relative) in files_with(install, "tak") {
        let bytes =
            std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        out.insert(relative.to_ascii_lowercase(), bytes);
    }
    out.into_iter().collect()
}

fn walk(install: &Path, label: &str) -> Census {
    let mut census = Census::default();
    for (name, bytes) in files_of(install) {
        census.files += 1;
        check(&mut census, &name, &bytes);
    }
    census.report(label);
    census
}

#[test]
fn every_gold_take_parses_and_round_trips() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: Gold .tak test skipped");
        return;
    };
    let census = walk(&install, "Gold");
    assert_eq!(census.files, 1253, "the Gold PAKs hold 1,253 .tak files");
    assert_eq!(census.takes, 1253);
    // `SF2-CUT-TAKEDUR`: the take lasts as long as its **source** track. `p300_westguard`'s
    // `cs_01_take02` has a source ending at 20 s and a target at 32,712.99 s; the max of the two
    // used to hold that shot for nine hours.
    let outlier = census
        .durations
        .iter()
        .find(|(name, _)| name.ends_with("\\cs_01_take02.tak"))
        .map(|(_, seconds)| *seconds);
    assert_eq!(outlier, Some(20.0), "p300's cs_01_take02 lasts 20 s");
    // With the source track's own time the longest Gold take is a real 600 s one; taking the
    // larger of the two tracks would put `cs_01_take02` at 32,712.99 s far above it.
    assert!(
        (census.max_duration - 600.0).abs() < 1e-6,
        "the longest Gold take is 600 s, not {}",
        census.max_duration
    );
}

#[test]
fn every_faith_in_destiny_take_parses_and_round_trips() {
    let Some(install) = fid_install() else {
        println!("SPELLFORCE2_FID_INSTALL is not set: Faith in Destiny .tak test skipped");
        return;
    };
    let census = walk(&install, "Faith in Destiny");
    assert_eq!(
        census.files, 391,
        "the Faith in Destiny install holds 391 .tak files"
    );
    assert_eq!(census.takes, 391);
}

#[test]
fn every_demons_of_the_past_take_parses_and_round_trips() {
    let Some(install) = dotp_install() else {
        println!("SPELLFORCE2_DOTP_INSTALL is not set: Demons of the Past .tak test skipped");
        return;
    };
    let census = walk(&install, "Demons of the Past");
    assert_eq!(
        census.files, 300,
        "the Demons of the Past install holds 300 .tak files"
    );
    assert_eq!(census.takes, 300);
}
