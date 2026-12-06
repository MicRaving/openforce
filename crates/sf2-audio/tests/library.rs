// SPDX-License-Identifier: GPL-3.0-or-later
//! The [`SoundLibrary`] view: dispatch by root element, the two cross-fade tables, the file this
//! crate does not type, and the empty effect set Gold ships.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::{install, mount};
use sf2_audio::SoundLibrary;

#[test]
fn the_library_dispatches_every_document_by_its_root() {
    let Some(install) = install() else {
        println!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let mount = mount(&install);
    let library = SoundLibrary::read(&mount);

    // The engine reads the base acknowledgement table first and the add-on's after it
    // (`src: 0x007830F0`), so the vector is in layer order, not in path order.
    let ack_paths: Vec<&str> = library
        .acknowledgements
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(
        ack_paths,
        vec![
            "base\\sound\\acknowledgement.xml",
            "addon1\\sound\\acknowledgement.xml"
        ]
    );

    // The two cross-fade documents land in different fields even though both are named
    // `crossfadedurationtable.xml` with the root `<crossFadeTable>`.
    assert_eq!(library.crossfade.len(), 1);
    assert_eq!(library.job_crossfade.len(), 1);
    assert!(library.crossfade[0].0.contains("\\sound\\"));
    assert!(library.job_crossfade[0].0.contains("\\data\\"));

    // A figure set is found by its install path, case-insensitively, and not by a wrong one.
    assert!(library
        .figure("base/sound/figure_human_worker.xml")
        .is_some());
    assert!(library
        .figure("./base/sound/figure_avatar_male.xml")
        .is_some());
    assert!(library.figure("base/sound/figure_nope.xml").is_none());

    // Gold ships one effect set with no variant at all: a readable empty bank, not an error.
    let empty = library
        .fx
        .get("base\\sound\\04_spells\\effect_degeneration_inital.xml")
        .expect("the empty effect set");
    assert!(empty.variants.is_empty());
    assert!(empty.unknown.is_empty());
}
