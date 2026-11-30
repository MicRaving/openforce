// SPDX-License-Identifier: GPL-3.0-or-later
//! The cue-resolution census, **pinned** (`docs/PARITY.md` §4, the retired roadmap WP-12).
//!
//! `docs/PARITY.md` §4 states: *"cue resolution reaches the engine's own naming rules - five
//! rules read out of the shipped GPL Lua, resolved through a mod-aware mount, **6,450 / 6,470 =
//! 99.7 %**"*. Until now that number was **printed** by the census example and asserted by
//! nothing: `6_450` and `6_470` appeared nowhere in the tree (wave-AK audit, §3a). A number that
//! cannot fail is not a check (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8), so this test asserts it.
//!
//! **Read semantics.** The population is [`sf_audio::cues::census_population`], the same function
//! the census example uses: every non-blank line of `sound/speech/battle/sounds.txt` and
//! `sound/speech/sounds.txt` (a **sample** reference) plus the first 6,000 `sound/speech/<tag>.mp3`
//! stems the mount carries (a **speech** reference), resolved through the mount against the
//! engine's battle set. The denominator is therefore the *offered* references, not the shipped
//! files, and the numerator is the ones that resolved to a shipped entry.
//!
//! **Status: measured** on the local corpus. The corpus is read in place; nothing is written.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_audio::cues::{census_cues, census_population};
use sf_io::vfs::Vfs;

/// The documented resolution: 6,450 of 6,470 shipped cue references resolve (99.7 %).
///
/// `docs/PARITY.md` §4 and ledger `WP12-1` (Wave R). The denominator is the population the
/// census offers; the numerator is the references that resolved to a shipped entry.
const RESOLVED: usize = 6_450;
const TOTAL: usize = 6_470;

/// `%SPELLFORCE_CORPUS%` when it is a directory, else the tree this repository carries.
fn corpus_root() -> Option<PathBuf> {
    let env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\unpacked");
    known.is_dir().then(|| known.to_path_buf())
}

/// The census over the shipped corpus, with its number **asserted**.
///
/// The control is the miss population: the census has 20 misses (`sounds.txt` over-listings with
/// no shipped file), so the instrument is not an always-yes one, and a corpus that grew would
/// move the denominator rather than pass silently.
#[test]
fn the_shipped_cue_references_resolve_at_the_documented_rate() {
    let Some(root) = corpus_root() else {
        eprintln!(
            "SKIP the_shipped_cue_references_resolve_at_the_documented_rate: no corpus root \
             (set SPELLFORCE_CORPUS to the unpacked tree)"
        );
        return;
    };
    let mut vfs = Vfs::new();
    vfs.add_directory("", &root).expect("mount the corpus");

    let population = census_population(&vfs);
    assert!(
        population.sample_refs > 0 && population.speech_refs > 0,
        "the corpus carries both lists: {} sample references, {} speech references",
        population.sample_refs,
        population.speech_refs
    );

    let census = census_cues(&vfs, &population.refs, &population.battle);
    println!("CUE CENSUS (pinned): {}", census.summary());
    println!(
        "  population: {} sample references (sounds.txt) + {} speech references \
         (sound/speech/*.mp3), resolved through the mount over {}",
        population.sample_refs,
        population.speech_refs,
        root.display()
    );

    assert_eq!(
        census.total, TOTAL,
        "the census offered {TOTAL} references (the documented denominator: {} sounds.txt lines \
         + 6,000 speech stems); the corpus offered {} ({} sample + {} speech). The population rule \
         moved, so the number needs re-measuring, not re-pinning.",
        population.sample_refs, census.total, population.sample_refs, population.speech_refs
    );
    assert_eq!(
        census.resolved,
        RESOLVED,
        "of {TOTAL} offered cue references, {RESOLVED} resolve to a shipped entry \
         (docs/PARITY.md §4); this run resolved {} and missed {}: {:?}",
        census.resolved,
        census.misses.len(),
        census
            .misses
            .iter()
            .take(8)
            .map(|(kind, name)| format!("{} {name}", kind.label()))
            .collect::<Vec<_>>()
    );
    // The miss population is real: an always-yes instrument would not have one.
    assert!(
        !census.misses.is_empty(),
        "the census still has a miss population, so it is not an always-yes instrument"
    );
    assert_eq!(
        census.misses.len(),
        TOTAL - RESOLVED,
        "the documented number carries {TOTAL} - {RESOLVED} misses (sounds.txt over-listings with \
         no shipped file); this run has {}",
        census.misses.len()
    );
}
