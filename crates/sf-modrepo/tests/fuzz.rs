// SPDX-License-Identifier: GPL-3.0-or-later
//! Seeded property fuzz of every document parser (MODREPO-01-159): a mutation of a valid
//! document must never panic - it parses or it is refused with a message. The short run
//! stays in CI; the 100k-case run is the opt-in heavy one.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use crate::fixture::FixtureRepo;
use sf_modrepo::download::PartRecord;
use sf_modrepo::handover_flow::RestorePoint;
use sf_modrepo::index::{IndexDoc, RevokedDoc};
use sf_modrepo::root::RootDoc;
use sf_modrepo::store::IndexMeta;
use sf_modrepo::trust::TrustStore;

/// xorshift64*, a deterministic generator (a fixed seed makes a failure reproducible).
fn next(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(0x2545_f491_4f6c_dd1d)
}

/// One mutation: flip, insert, duplicate or truncate bytes.
fn mutate(base: &[u8], rng: &mut u64) -> Vec<u8> {
    let mut out = base.to_vec();
    if out.is_empty() {
        return out;
    }
    let rounds = 1 + (next(rng) % 4) as usize;
    for _ in 0..rounds {
        if out.is_empty() {
            break;
        }
        let at = (next(rng) as usize) % out.len();
        match next(rng) % 5 {
            0 => out[at] = (next(rng) & 0xff) as u8,
            1 => out.insert(at, (next(rng) & 0xff) as u8),
            2 => {
                let byte = out[at];
                out.insert(at, byte);
            }
            3 => out.truncate(at.max(1)),
            _ => {
                out.remove(at);
            }
        }
    }
    out
}

fn run_cases(seeds: &[(String, Vec<u8>)], cases: usize, seed: u64) {
    let mut rng = seed;
    for _ in 0..cases {
        let pick = (next(&mut rng) as usize) % seeds.len();
        let (kind, base) = &seeds[pick];
        let input = mutate(base, &mut rng);
        // Every parser gets the input: none may panic whatever it is.
        let _ = RootDoc::parse(&input);
        let _ = IndexDoc::parse(&input);
        let _ = RevokedDoc::parse(&input);
        let _ = TrustStore::parse(&input);
        let _ = IndexMeta::parse(&input);
        let _ = PartRecord::parse(&input);
        let _ = RestorePoint::parse(&input);
        let _ = sf_mod::Handover::parse(&input);
        let _ = sf_mod::RepoState::parse(&input);
        let _ = kind;
    }
}

fn seeds() -> Vec<(String, Vec<u8>)> {
    let fixture = FixtureRepo::build();
    let trust = fixture.trust();
    let handover = sf_mod::Handover {
        created: 100,
        game_version: "0.3.1".to_string(),
        reason: sf_mod::handover::HANDOVER_REASON_LAN_MISMATCH.to_string(),
        host: sf_mod::HandoverHost {
            name: "host".to_string(),
            address: "127.0.0.1:4711".to_string(),
        },
        target: sf_mod::HandoverTarget {
            set_hash: "0123456789abcdef".to_string(),
            mods: Vec::new(),
        },
        local_set_hash: "fedcba9876543210".to_string(),
        ret: sf_mod::HandoverReturn {
            action: sf_mod::handover::HANDOVER_RETURN_JOIN.to_string(),
            address: "127.0.0.1:4711".to_string(),
        },
    };
    vec![
        ("root".to_string(), fixture.root_text.clone().into_bytes()),
        ("index".to_string(), fixture.index_text.clone().into_bytes()),
        (
            "revoked".to_string(),
            RevokedDoc {
                repo: "demo".to_string(),
                game: "sf1".to_string(),
                serial: 1,
                generated: sf_modrepo::text::Date::parse("2026-12-01").unwrap(),
                expires: sf_modrepo::text::Date::parse("2030-01-01").unwrap(),
                yanked: Vec::new(),
                revoked_keys: Vec::new(),
                key_transfers: Vec::new(),
            }
            .to_json()
            .into_bytes(),
        ),
        ("trust".to_string(), trust.to_json().into_bytes()),
        ("handover".to_string(), handover.to_json().into_bytes()),
        (
            "state".to_string(),
            sf_mod::RepoState::default().to_json().into_bytes(),
        ),
    ]
}

/// The short run stays in CI: 2,000 mutations of valid documents, no panic.
#[test]
fn seeded_fuzz_never_panics() {
    run_cases(&seeds(), 2_000, 0x5eed_1234_5678_9abc);
}

/// The heavy run (plan section 13: >= 100k cases): `cargo test -- --ignored fuzz`.
#[test]
#[ignore = "heavy: fuzz, 10 min (100k cases)"]
fn seeded_fuzz_100k_never_panics() {
    for seed in [0x1111_2222_3333_4444u64, 0x9999_8888_7777_6666] {
        run_cases(&seeds(), 50_000, seed);
    }
}
