// SPDX-License-Identifier: GPL-3.0-or-later
//! Generate the observed-arity census for the script-API register (WP-07 T7.4).
//!
//! Run it from the repository root `Rust/`:
//!
//! ```text
//!     cargo run -p sf-script --example observe_arity
//! ```
//!
//! It walks every official `.lua` file under `%SPELLFORCE_LUA%` (default:
//! `..\game_data\lua_sources`), parses it with `sf_lua::parse`, and counts the arguments at
//! every call site of a name in the register. It writes two artefacts, both in one run and
//! from the same observations:
//!
//! * `evidence/script_api_arity.csv` - the measured table (name, class, address, observed
//!   histogram, min, max, sites, exact sites, status), one row per register declaration;
//! * `crates/sf-script/src/observed_table.rs` - the same observations as Rust data, so the
//!   crate carries them and a test can assert the census without the corpus.
//!
//! **A call site is a lower bound on the declared arity, never the declared arity.** The
//! counts in `Arity::Observed` say "the scripts call this with at least N arguments"; they do
//! not say how many parameters the engine's wrapper declares. Nothing here marks a
//! declaration `Known`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::uninlined_format_args
)]

use std::path::{Path, PathBuf};

use sf_script::observed::{observe_directory, ObservationSet};
use sf_script::surface::SURFACE;
use sf_script::NameIndex;

fn main() {
    let root = corpus_root();
    if !root.is_dir() {
        eprintln!(
            "corpus not found: {}\n  set SPELLFORCE_LUA, or run from a tree that has ..\\game_data\\lua_sources",
            root.display()
        );
        std::process::exit(2);
    }

    let index = NameIndex::register();
    let corpus = observe_directory(&root, &index);

    println!("corpus:        {}", root.display());
    println!(
        "files:         {} ({} parsed, {} read failures, {} parse failures)",
        corpus.files,
        corpus.parsed,
        corpus.read_failures.len(),
        corpus.parse_failures.len()
    );
    println!(
        "register names with a site: {}",
        corpus.set.names_with_sites()
    );
    println!("total call sites:           {}", corpus.set.sites);
    println!(
        "  exact {} / inexact {}",
        corpus.set.exact_sites, corpus.set.inexact_sites
    );
    for failure in corpus.parse_failures.iter().take(10) {
        eprintln!("parse failure: {failure}");
    }

    let csv = render_csv(&corpus.set);
    write_artefact(&csv_path(), &csv);
    let rust = render_table(&corpus.set);
    write_artefact(&table_path(), &rust);
}

/// The script corpus: `%SPELLFORCE_LUA%` when set, else `..\game_data\lua_sources` next to
/// this crate.
fn corpus_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("SPELLFORCE_LUA").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    // crates/sf-script -> crates -> Rust -> the shard root, where game_data lives.
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..\\..\\..\\game_data\\lua_sources")
}

fn csv_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..\\..\\evidence\\script_api_arity.csv")
}

fn table_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src\\observed_table.rs")
}

fn write_artefact(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create output directory");
    }
    std::fs::write(path, text).expect("write artefact");
    println!("wrote {}", path.display());
}

/// The measured table, one row per register declaration in register order.
fn render_csv(set: &ObservationSet) -> String {
    let mut out = String::from("name,class,address,observed,min,max,sites,exact_sites,status\n");
    for entry in SURFACE.iter() {
        let class = entry.class.unwrap_or("");
        let row = set.row(entry.name);
        let (observed, min, max, sites, exact) = match row {
            Some(row) => (
                row.counts_text(),
                row.min.to_string(),
                row.max.to_string(),
                row.sites.to_string(),
                row.exact.to_string(),
            ),
            None => (
                String::new(),
                String::new(),
                String::new(),
                "0".to_string(),
                "0".to_string(),
            ),
        };
        let status = match row {
            None => "unobserved",
            Some(row) if row.exact > 0 => "observed",
            Some(_) => "inexact-only",
        };
        out.push_str(&format!(
            "{},{},{:08x},{observed},{min},{max},{sites},{exact},{status}\n",
            entry.name, class, entry.address
        ));
    }
    out
}

fn render_table(set: &ObservationSet) -> String {
    let mut out = String::new();
    out.push_str(
        "//! GENERATED FILE - the observed-arity census for the script-API register.\n\
         //!\n\
         //! Regenerate from the repository root `Rust/` with:\n\
         //!\n\
         //! ```text\n\
         //!     cargo run -p sf-script --example observe_arity\n\
         //! ```\n\
         //!\n\
         //! The example walks every official `.lua` file, counts the arguments at each call\n\
         //! site of a register name, and writes this file together with\n\
         //! `evidence/script_api_arity.csv`. **Every count here is a lower bound**: a script\n\
         //! that passes two arguments proves the wrapper declares at least two parameters and\n\
         //! says nothing about a third, so no entry is `Arity::Known`. A name the corpus never\n\
         //! calls stays `Arity::Unknown`.\n\n",
    );
    out.push_str("use crate::arity::Arity;\n\n");

    let with_sites = set.names_with_sites();
    let with_exact = set.names_with_exact_sites();
    out.push_str(&format!(
        "/// One entry per register declaration ({0}), in register order.\n\
         pub const OBSERVED_ENTRIES: usize = {0};\n",
        SURFACE.len()
    ));
    out.push_str(&format!(
        "/// Declarations called at least once in the corpus.\n\
         pub const OBSERVED_WITH_SITES: usize = {with_sites};\n"
    ));
    out.push_str(&format!(
        "/// Declarations called at least once with an exact argument count.\n\
         pub const OBSERVED_WITH_EXACT_SITES: usize = {with_exact};\n"
    ));
    out.push_str(&format!(
        "/// Declarations the corpus never calls.\n\
         pub const OBSERVED_NEVER_CALLED: usize = {};\n",
        SURFACE.len().saturating_sub(with_sites)
    ));
    out.push_str(&format!(
        "/// Every call site seen, exact and inexact together.\n\
         pub const OBSERVED_TOTAL_SITES: u64 = {};\n",
        set.sites
    ));
    out.push_str(&format!(
        "/// Sites whose argument count is exact.\n\
         pub const OBSERVED_EXACT_SITES: u64 = {};\n",
        set.exact_sites
    ));
    out.push_str(&format!(
        "/// Sites whose count is only a lower bound (a call or `arg`-derived last argument).\n\
         pub const OBSERVED_INEXACT_SITES: u64 = {};\n\n",
        set.inexact_sites
    ));

    out.push_str("/// The exact counts over the whole corpus: argument count -> sites.\n");
    out.push_str("#[rustfmt::skip]\n");
    out.push_str(&format!(
        "pub static COUNT_HISTOGRAM: [(u32, u64); {}] = [\n",
        set.histogram().len()
    ));
    for (count, sites) in set.histogram().iter() {
        out.push_str(&format!("    ({count}, {sites}),\n"));
    }
    out.push_str("];\n\n");

    out.push_str("/// One entry per register declaration, in register order: the observed lower\n");
    out.push_str("/// bound on its declared arity, or `Unknown` when the corpus never calls it.\n");
    out.push_str("#[rustfmt::skip]\n");
    out.push_str(&format!(
        "pub static OBSERVED_ARITY: [Arity; {}] = [\n",
        SURFACE.len()
    ));
    for entry in SURFACE.iter() {
        let line = match set.row(entry.name) {
            Some(row) => format!(
                "    Arity::Observed {{ min: {}, max: {}, sites: {} }}, // {}",
                row.min, row.max, row.sites, entry.name
            ),
            None => format!(
                "    Arity::Unknown {{ checked_at_runtime: false }}, // {}",
                entry.name
            ),
        };
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("];\n");
    out
}
