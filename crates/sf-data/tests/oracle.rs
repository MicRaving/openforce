// SPDX-License-Identifier: GPL-3.0-or-later
//! The **E-19 census**: the official `SFCFF.exe` XML oracle against our reader, over the whole
//! `GameData.cff`. This is the independent evidence for the field map — the official tool ships
//! with the game, so its names are the official ones (`docs/FORMATS.md` §2.5).
//!
//! Every test here **skips** when the tool or the corpus is absent (the same rule as
//! `tests/database.rs`); the two tests that need no corpus — the positive control and the alias
//! guard — always run.
//!
//! Read semantics of every count below: one run of `SFCFF.exe u GameData.cff a` in a scratch
//! directory, its XML parsed, and each oracle attribute compared against the value our reader
//! produces at the oracle's inferred byte span, over **every** record of the chunk.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_data::fields::{self, Kind};
use sf_data::oracle::{
    self, ChunkComparison, FieldOutcome, FieldStatus, OracleChunk, OracleConfig,
};
use sf_data::Database;
use std::path::PathBuf;

fn install() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The oracle tool, the database and the parsed XML for the whole database.
struct Corpus {
    db: Database,
    chunks: Vec<OracleChunk>,
}

/// One extraction at a time: several tests share the run directory, and two concurrent runs of
/// the tool would race over it.
fn run_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

fn corpus() -> Option<&'static Corpus> {
    static CORPUS: std::sync::OnceLock<Option<Corpus>> = std::sync::OnceLock::new();
    CORPUS.get_or_init(build_corpus).as_ref()
}

fn build_corpus() -> Option<Corpus> {
    let install = install()?;
    let cfg = OracleConfig::from_install(&install, oracle::default_run_dir());
    if !cfg.is_available() {
        println!("skip: the official tool or the database is absent");
        return None;
    }
    let guard = run_lock().lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::load(&cfg.cff).expect("the database parses");
    let out = oracle::extract(&cfg).expect("the oracle runs");
    let chunks: Vec<OracleChunk> = out
        .files
        .iter()
        .map(|f| oracle::parse_file(f).expect("an oracle XML file parses"))
        .collect();
    drop(guard);
    assert_eq!(chunks.len(), 49, "the tool writes one file per chunk");
    Some(Corpus { db, chunks })
}

macro_rules! needs_oracle {
    () => {
        match corpus() {
            Some(c) => c,
            None => return,
        }
    };
}

/// The whole-database comparison, built once per test binary.
fn report() -> Option<&'static oracle::OracleReport> {
    static REPORT: std::sync::OnceLock<Option<oracle::OracleReport>> = std::sync::OnceLock::new();
    REPORT
        .get_or_init(|| corpus().map(|c| oracle::compare_all(&c.db, &c.chunks)))
        .as_ref()
}

macro_rules! needs_report {
    () => {
        match report() {
            Some(r) => r,
            None => return,
        }
    };
}

fn outcome<'a>(chunk: &'a ChunkComparison, oracle_name: &str) -> &'a FieldOutcome {
    chunk
        .fields
        .iter()
        .find(|f| f.oracle_name == oracle_name)
        .unwrap_or_else(|| panic!("chunk {} has no oracle attribute {oracle_name}", chunk.id))
}

fn chunk_of(report: &oracle::OracleReport, id: u16) -> &ChunkComparison {
    report
        .chunks
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("the oracle emitted no chunk {id}"))
}

/// The headline: the tool describes every chunk we do, its values agree with ours everywhere the
/// spans can be settled, and the only structural disagreement is the recorded one.
#[test]
fn the_oracle_agrees_with_every_field_it_can_settle() {
    let report = needs_report!();

    assert_eq!(report.chunks_compared(), 49, "every chunk is described");
    assert!(
        report.records_compared() >= 240_000,
        "records compared: {} (wide floor 240,000)",
        report.records_compared()
    );
    assert!(
        report.fields_compared() >= 250,
        "fields compared: {} (wide floor 250)",
        report.fields_compared()
    );
    assert_eq!(
        report.mismatches(),
        0,
        "no settled field may disagree: {:?}",
        report
            .chunks
            .iter()
            .filter(|c| c.mismatches() > 0)
            .map(|c| (c.id, c.mismatches()))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        report.oracle_only_fields(),
        0,
        "the oracle names no attribute our map does not cover"
    );
    assert_eq!(
        report.ambiguous_fields(),
        0,
        "no attribute may stay ambiguous now that 2030/2057 share the oracle's variable-length \
         split (E-19), was {}",
        report.ambiguous_fields()
    );
    assert!(
        report.name_diffs() <= 2,
        "at most the two `sf-mod`-pinned names may differ, was {}",
        report.name_diffs()
    );
    assert_eq!(
        report.oracle_not_in_our_map(),
        Vec::<u16>::new(),
        "the tool emitted a chunk we have no field map for"
    );
    assert_eq!(
        report.our_not_in_oracle(),
        Vec::<u16>::new(),
        "we decode a chunk the tool did not emit"
    );
    assert_eq!(
        report.split_mismatches(),
        Vec::<u16>::new(),
        "no chunk may disagree about its record split now that 2030/2057 read the oracle's \
         variable-length layout (E-19)"
    );

    // The two names the oracle spells differently but `sf-mod`'s overlay test pins through
    // `identity_field`; they stay canonical with the oracle's name as an alias.
    let mut diffs: Vec<(u16, String)> = Vec::new();
    for c in &report.chunks {
        for (oracle_name, _) in c.name_diffs() {
            diffs.push((c.id, oracle_name.to_string()));
        }
    }
    assert_eq!(
        diffs,
        vec![(2002, "ID".to_string()), (2054, "ID".to_string())],
        "the only remaining name disagreements are the two pinned key columns"
    );
}

/// The `Units` (chunk 2024) conflict, settled: the oracle's own names and spans for bytes 10..23,
/// and the community `hpFactor` reading refuted.
#[test]
fn the_units_span_is_settled_by_the_official_names() {
    let report = needs_report!();
    let units = chunk_of(report, 2024);
    assert_eq!(units.oracle_records, 2_617);
    assert_eq!(units.our_records, 2_617);

    // oracle name -> (our canonical name, offset, size). Bytes 10..23.
    let expected: &[(&str, &str, usize, usize)] = &[
        ("XPThreshold", "XPThreshold", 10, 2),
        ("CoinDropAverage", "CoinDropAverage", 12, 4),
        ("CoinDropRandom", "CoinDropRandom", 16, 2),
        ("Type", "Type", 18, 1),
        ("MeatAmount", "MeatAmount", 19, 2),
        ("ACBase", "ACBase", 21, 2),
    ];
    for (oracle_name, our_name, off, size) in expected {
        let f = outcome(units, oracle_name);
        assert_eq!(f.status, FieldStatus::Agreement, "{oracle_name}");
        assert_eq!(f.our_name.as_deref(), Some(*our_name), "{oracle_name}");
        assert_eq!(f.our_offset, Some(*off), "{oracle_name}");
        assert_eq!(f.our_size, Some(*size), "{oracle_name}");
        assert_eq!(f.compared, 2_617, "{oracle_name} compared over every row");
        assert_eq!(f.agreed, f.compared, "{oracle_name} agrees on every row");
        assert_eq!(
            f.compared + f.skipped,
            2_617,
            "{oracle_name}: every row is either compared or counted as re-encoded"
        );
    }
    // The whole span is covered with no gap: 10 + 2 + 4 + 2 + 1 + 2 = 21, then ACBase to 23.
    assert_eq!(units.our_only, Vec::<String>::new(), "no uncovered field");
    assert_eq!(units.mismatches(), 0);

    // The community model's `hpFactor` is refuted: bytes 12..16 are a copper amount that the
    // oracle names CoinDropAverage, and no attribute is named hpFactor.
    assert!(
        !units.fields.iter().any(|f| f.oracle_name == "hpFactor"),
        "the oracle names no hpFactor"
    );
    let spec = fields::spec(2024).expect("a spec for 2024");
    assert!(
        !spec.fields.iter().any(|f| f.name == "hpFactor"),
        "our map must not carry the refuted name"
    );
    // The signedness/width of the settled fields, from our own map.
    let kinds: Vec<(&str, Kind, usize)> = {
        let mut off = 0usize;
        spec.fields
            .iter()
            .map(|f| {
                let o = off;
                off += f.kind.size();
                (f.name, f.kind, o)
            })
            .collect()
    };
    let kind_of = |name: &str| {
        kinds
            .iter()
            .find(|(n, _, _)| *n == name)
            .map(|(_, k, o)| (*k, *o))
            .unwrap_or_else(|| panic!("no field {name} in 2024"))
    };
    assert_eq!(kind_of("XPThreshold"), (Kind::U16, 10));
    assert_eq!(kind_of("CoinDropAverage"), (Kind::U32, 12));
    assert_eq!(kind_of("CoinDropRandom"), (Kind::U16, 16));
    assert_eq!(kind_of("Type"), (Kind::U8, 18));
    assert_eq!(kind_of("MeatAmount"), (Kind::U16, 19));
    assert_eq!(kind_of("ACBase"), (Kind::U16, 21));
    assert_eq!(kind_of("Description"), (Kind::Str(40), 23));
    assert_eq!(kind_of("Flags"), (Kind::U8, 63));
}

/// The other chunks where the oracle moved our map: a signed rotation centre (2029), a u16 that
/// is really two bytes (2012), and two name-only swaps (2005, 2050).
#[test]
fn the_corrected_chunks_agree_with_the_oracle() {
    let report = needs_report!();

    // 2029: `CenterOfRotationX/Y` are signed — the oracle reads -70/-500 where a u16 read
    // 65466/65036.
    let buildings = chunk_of(report, 2029);
    for (name, off) in [("CenterOfRotationX", 9usize), ("CenterOfRotationY", 11)] {
        let f = outcome(buildings, name);
        assert_eq!(f.status, FieldStatus::Agreement, "{name}");
        assert_eq!(f.our_offset, Some(off));
        assert_eq!(f.our_size, Some(2));
        assert_eq!(f.agreed, f.compared);
    }
    let spec = fields::spec(2029).expect("a spec for 2029");
    let rot = spec
        .fields
        .iter()
        .find(|f| f.name == "CenterOfRotationX")
        .expect("CenterOfRotationX");
    assert_eq!(rot.kind, Kind::I16, "the rotation centre is signed");

    // 2012: the old `IsScaledDown` u16 is `DisplayMode` at 67 and `UseAlphaMesh` at 68.
    let ui = chunk_of(report, 2012);
    assert_eq!(outcome(ui, "DisplayMode").status, FieldStatus::Agreement);
    assert_eq!(outcome(ui, "DisplayMode").our_offset, Some(67));
    assert_eq!(outcome(ui, "DisplayMode").our_size, Some(1));
    assert_eq!(outcome(ui, "UseAlphaMesh").status, FieldStatus::Agreement);
    assert_eq!(outcome(ui, "UseAlphaMesh").our_offset, Some(68));
    assert_eq!(outcome(ui, "UseAlphaMesh").our_size, Some(1));
    assert_eq!(ui.mismatches(), 0);

    // 2005: Charisma is at 7 and Dexterity at 9 (the C# map had them swapped).
    let creos = chunk_of(report, 2005);
    assert_eq!(outcome(creos, "Charisma").our_offset, Some(7));
    assert_eq!(outcome(creos, "Dexterity").our_offset, Some(9));
    assert_eq!(outcome(creos, "Charisma").agreed, 2_536);

    // 2050: the oracle's `Height` is the u16 at 50 and its `Width` the u16 at 52.
    let objects = chunk_of(report, 2050);
    assert_eq!(outcome(objects, "Height").our_offset, Some(50));
    assert_eq!(outcome(objects, "Width").our_offset, Some(52));
    assert_eq!(
        outcome(objects, "Height").agreed,
        outcome(objects, "Height").compared
    );
}

/// Chunks 2030 and 2057 are **variable-length** (E-19), and our reader now reads them the way
/// the oracle does: a 5-byte header `{ID u16, OutlineID u8, bCastShadow u8, Count u8}` then
/// `Count × {X i16, Y i16}`. The oracle reads 232 / 55 records and 2,567 / 547 points, and
/// `5·records + 4·points` closes both payloads exactly — the old fixed 4-byte split closed only
/// by coincidence and read nonsense.
#[test]
fn the_oracle_agrees_on_the_variable_length_split_of_2030_and_2057() {
    let c = needs_oracle!();
    let report = needs_report!();
    for (id, oracle_records, coords_expected, payload, header_names, id_name) in [
        (
            2030u16,
            232usize,
            2_567usize,
            11_428usize,
            ["BuildingID", "OutlineID", "bCastShadow"],
            "BuildingID",
        ),
        (
            2057,
            55,
            547,
            2_463,
            ["ObjectID", "OutlineID", "bCastShadow"],
            "ObjectID",
        ),
    ] {
        let chunk = c
            .chunks
            .iter()
            .find(|x| x.id == id)
            .unwrap_or_else(|| panic!("the oracle emitted no chunk {id}"));
        assert_eq!(
            chunk.records.len(),
            oracle_records,
            "chunk {id} oracle rows"
        );
        assert_eq!(
            chunk.records.first().map(|r| r.tag.as_str()),
            Some(if id == 2030 {
                "BuildingOutline"
            } else {
                "ObjectOutline"
            })
        );
        let coords: usize = chunk
            .records
            .iter()
            .map(|r| r.children.iter().filter(|n| n.tag == "Coords2D").count())
            .sum();
        assert_eq!(coords, coords_expected, "chunk {id} coordinate pairs");
        // 5-byte header (id u16, outline u8, castShadow u8, count u8) + N × (i16, i16).
        assert_eq!(
            5 * oracle_records + 4 * coords,
            payload,
            "chunk {id}: the oracle's own structure closes on the byte count"
        );

        let table =
            c.db.table(id)
                .unwrap_or_else(|| panic!("our reader has {id}"));
        assert_eq!(table.raw_payload().len(), payload, "chunk {id} payload");
        assert_eq!(
            table.len(),
            oracle_records,
            "chunk {id}: our record count is now the oracle's"
        );
        assert_eq!(table.record_size, 5, "chunk {id}: the 5-byte header");
        assert!(table.trailing.is_empty(), "chunk {id}: no remainder");
        let our_points: usize = table.iter().map(|r| r.points().len()).sum();
        assert_eq!(our_points, coords, "chunk {id}: our point count matches");

        // The comparison no longer skips the chunk: the header attributes are settled and agree.
        let comparison = chunk_of(report, id);
        assert!(
            !comparison.record_count_differs(),
            "chunk {id}: the split agrees"
        );
        assert_eq!(
            comparison.oracle_records, comparison.our_records,
            "chunk {id}: equal record counts"
        );
        for name in header_names {
            let f = outcome(comparison, name);
            assert_eq!(f.status, FieldStatus::Agreement, "chunk {id} {name}");
            assert_eq!(f.agreed, f.compared, "chunk {id} {name}");
            assert_eq!(
                f.compared, oracle_records,
                "chunk {id} {name} over every row"
            );
        }
        assert_eq!(
            comparison.mismatches(),
            0,
            "chunk {id}: no header attribute may disagree"
        );
        assert_eq!(
            outcome(comparison, id_name).our_offset,
            Some(0),
            "chunk {id}: {id_name} sits at offset 0"
        );
    }
}

/// A check that cannot fail is not a check: the comparison must report a planted disagreement.
#[test]
fn a_planted_disagreement_is_reported() {
    let (mismatches, oracle_only) = oracle::self_check();
    assert!(
        mismatches >= 1,
        "the planted wrong value must be reported as a mismatch, got {mismatches}"
    );
    assert_eq!(
        oracle_only, 0,
        "the planted chunk names only fields we have"
    );
}

/// An alias must never shadow a canonical name: a name is looked up as a canonical name first,
/// and an alias that is another field's canonical name would make that field unreachable.
#[test]
fn no_alias_shadows_a_canonical_name() {
    for spec in fields::TABLE_SPECS {
        for field in spec.fields {
            for alias in field.aliases {
                assert!(
                    !spec
                        .fields
                        .iter()
                        .any(|other| other.name.eq_ignore_ascii_case(alias)),
                    "chunk {}: alias {alias} on {} is another field's canonical name",
                    spec.id,
                    field.name
                );
            }
        }
    }
}
