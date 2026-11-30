// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus-level check: re-derive the observed-arity census from the official scripts and
//! require the committed table to be exactly what the walker produces today.
//!
//! The gate is `cargo run -p sf-script --example observe_arity`, which writes both
//! `evidence/script_api_arity.csv` and `crates/sf-script/src/observed_table.rs`. This test is
//! the same measurement read back: if a script's call sites move, or the walker changes what
//! it counts, the generated table stops matching and this fails. It **skips** (does not fail)
//! when the corpus is absent, and prints the read semantics with its numbers
//! (`AGENTS.md` section 3, "Every number comes from the game data or an engine address").
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_script::observed::{observe_directory, NameIndex};
use sf_script::observed_table;
use sf_script::surface::SURFACE;
use sf_script::Arity;

/// `%SPELLFORCE_LUA%` when it is a directory, else the tree this repository carries.
fn corpus_root() -> Option<PathBuf> {
    let env = std::env::var_os("SPELLFORCE_LUA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\lua_sources");
    known.is_dir().then(|| known.to_path_buf())
}

#[test]
fn the_generated_census_reproduces_from_the_official_scripts() {
    let Some(root) = corpus_root() else {
        println!("skip: the Lua corpus is absent (set SPELLFORCE_LUA)");
        return;
    };

    let index = NameIndex::register();
    let corpus = observe_directory(&root, &index);
    assert!(
        corpus.clean(),
        "{} read failures and {} parse failures over {} files",
        corpus.read_failures.len(),
        corpus.parse_failures.len(),
        corpus.files
    );
    assert!(corpus.files > 10_000, "unexpectedly small corpus");
    assert_eq!(corpus.parsed, corpus.files);

    // Every register declaration's committed arity must equal the freshly observed one.
    let mut mismatches: Vec<String> = Vec::new();
    for (position, entry) in SURFACE.iter().enumerate() {
        let derived = match corpus.set.row(entry.name) {
            Some(row) => Arity::Observed {
                min: row.min as usize,
                max: row.max as usize,
                sites: row.sites as usize,
            },
            None => Arity::Unknown {
                checked_at_runtime: false,
            },
        };
        let generated = observed_table::OBSERVED_ARITY[position];
        if derived != generated {
            mismatches.push(format!(
                "{}: derived {:?} vs committed {:?}",
                entry.name, derived, generated
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} declarations differ from the committed table; first few: {:?}",
        mismatches.len(),
        &mismatches[..mismatches.len().min(8)]
    );

    // The census constants agree too.
    assert_eq!(
        observed_table::OBSERVED_WITH_SITES,
        corpus.set.names_with_sites()
    );
    assert_eq!(observed_table::OBSERVED_TOTAL_SITES, corpus.set.sites);
    assert_eq!(observed_table::OBSERVED_EXACT_SITES, corpus.set.exact_sites);
    assert_eq!(
        observed_table::OBSERVED_INEXACT_SITES,
        corpus.set.inexact_sites
    );

    println!(
        "observed {}/{} register names over {} official scripts: {} call sites ({} exact, {} inexact); lower bound only",
        corpus.set.names_with_sites(),
        SURFACE.len(),
        corpus.files,
        corpus.set.sites,
        corpus.set.exact_sites,
        corpus.set.inexact_sites
    );
}
