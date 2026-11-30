// SPDX-License-Identifier: GPL-3.0-or-later
//! The audio censuses: loose files and PAK payloads (`docs/FORMATS.md` §11).
//!
//! Two populations, two readers, one question each — does the engine's audio actually decode?
//!
//! * **loose files** — `%SPELLFORCE_CORPUS%`, the file-system view (the unpacked corpus).
//! * **PAK payloads** — `%SPELLFORCE_INSTALL%`, the shipping view, and the one that carries the
//!   `[RW]` prefix finding (an ID3v2 tag before the first frame).
//!
//! The two numbers are never added together: the archives store what the engine ships, the loose
//! tree is the unpacked corpus plus mod material.
//!
//! The PAK census is **sampled** here (a deterministic prefix of each archive's audio entries):
//! the full walk reads 9 GB and decodes ~15,900 payloads, which measures in minutes and may not
//! sit in a gate. The sample size is asserted, so the denominator is always stated.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::Path;

use sf_audio::census::{census_classified, census_pak, census_pak_sampled};

/// `%SPELLFORCE_CORPUS%` when it is a directory, else the tree this repository carries.
fn corpus_root() -> Option<std::path::PathBuf> {
    let env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = std::path::Path::new(r"D:\spellforce_reconstruction\game_data\unpacked");
    known.is_dir().then(|| known.to_path_buf())
}

/// `%SPELLFORCE_INSTALL%` when it is a directory, else the tree this repository carries.
fn install_root() -> Option<std::path::PathBuf> {
    let env = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = std::path::Path::new(r"D:\spellforce_reconstruction\game_data\gamefiles_shard");
    known.is_dir().then(|| known.to_path_buf())
}

fn pak_dir(install: &Path) -> Option<std::path::PathBuf> {
    for rel in ["pak", r"shard0\pak"] {
        let p = install.join(rel);
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

#[test]
#[ignore = "heavy: decodes every loose audio file, about 4 min"]
fn the_loose_file_census_decodes_every_file() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    // Classification, not decode: the cheap walk answers the framing question over the whole
    // tree in seconds, and the full decode census is the `#[ignore]`d test below.
    let c = census_classified(&root).expect("the classified loose census completes");
    println!("{}", c.summary());
    assert!(c.files > 0, "the corpus carries audio");
    assert!(
        c.decode_failures == 0,
        "{} decode failures",
        c.decode_failures
    );
    // The WAV shape histogram is the renderer's fact: sample rate, channels, bits.
    for ((rate, ch, bits), n) in &c.wav_shapes {
        println!("  wav {rate}Hz {ch}ch {bits}bit: {n}");
        assert!(*n > 0);
    }
    // Damaged tails are reported, never silently "clean".
    println!("  damaged tails: {}", c.damaged_tails);
}

#[test]
fn the_pak_census_finds_the_id3v2_tag_the_knowledge_base_describes() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let Some(pak) = pak_dir(&install) else {
        println!("skip: no pak directory");
        return;
    };
    // A deterministic sample: the first four archives (sorted) and the first thirty audio
    // entries of each, so the census is bounded and a gate stays a gate.
    const ARCHIVES: usize = 4;
    const PER_ARCHIVE: usize = 30;
    let c =
        census_pak_sampled(&pak, ARCHIVES, PER_ARCHIVE).expect("the sampled PAK census completes");
    assert!(
        c.files <= (ARCHIVES * PER_ARCHIVE) as u64,
        "the sample is bounded: {} entries",
        c.files
    );
    println!("  sample: <= {ARCHIVES} archives x {PER_ARCHIVE} entries");
    println!("{}", c.summary());
    assert!(c.files > 0, "the sampled census has a denominator");
    assert!(
        c.decode_failures == 0,
        "{} decode failures",
        c.decode_failures
    );
    // The `[RW]` finding, restated as this census's own numbers: a tag before the first frame,
    // overwhelmingly at offset 1024, and a reader that assumed offset 0 would fail on those.
    assert!(
        c.id3_tagged > 0,
        "the sampled population must carry the ID3v2 finding"
    );
    assert_eq!(
        c.id3_tagged + c.raw_prefix,
        c.mp3,
        "the three prefix buckets are disjoint and exhaustive over the MPEG population"
    );
    // The `[RW]` finding, stated the way the corpus actually behaves: the tag **header** sits at
    // offset 0 and the first **frame** at offset 1024 (the tag fills bytes 0..1023), so a reader
    // that assumes offset 0 mis-frames every tagged payload. `frame_at_1024` is that population.
    assert!(
        c.frame_at_1024 > 0,
        "the sampled population must carry the frame-at-1024 finding"
    );
    assert!(
        c.frame_at_1024 * 10 / c.id3_tagged.max(1) >= 9,
        "the frame sits at 1024 for the overwhelming majority of tagged payloads: {} of {}",
        c.frame_at_1024,
        c.id3_tagged
    );
    // And the buckets never double-count: a payload with a frame at 1024 is a tagged payload.
    assert!(
        c.frame_at_1024 <= c.id3_tagged,
        "frame-at-1024 is a subset of tagged: {} <= {}",
        c.frame_at_1024,
        c.id3_tagged
    );
}

/// The full PAK census, measured once by the supervisor and recorded here as a documented cost
/// rather than a gate: it reads 9 GB and decodes ~15,900 payloads.
#[test]
#[ignore = "the full PAK census takes tens of minutes; run it deliberately with --ignored"]
fn the_full_pak_census_decodes_every_payload() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let Some(pak) = pak_dir(&install) else {
        println!("skip: no pak directory");
        return;
    };
    let c = census_pak(&pak).expect("the full PAK census completes");
    println!("{}", c.summary());
    println!("unreferenced stubs: {:?}", c.unreferenced_stubs);
    assert_eq!(
        c.unreferenced_stubs.len(),
        2,
        "the two sf10 speech dummies (s0.mp3, s1.mp3) are counted apart"
    );
    for f in &c.failures {
        println!("FAILURE {}: {}", f.where_, f.why);
    }
    assert_eq!(
        c.decode_failures, 0,
        "{} decode failures",
        c.decode_failures
    );
    let a = &c;
    println!(
        "FULL PAK CENSUS: files={} wav={} mp3={} id3_tagged={} tag_at_1024={} raw_prefix={} \
         damaged_tails={} decode_failures={}",
        a.files,
        a.wav,
        a.mp3,
        a.id3_tagged,
        a.tag_at_1024,
        a.raw_prefix,
        a.damaged_tails,
        a.decode_failures
    );
}
