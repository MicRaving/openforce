// SPDX-License-Identifier: GPL-3.0-or-later
//! `handover.json` (MODREPO-01-143..-151): round trip, every bound refused, unknown
//! fields ignored, stale checks, and seeded fuzz. The input is a remote peer's work, so
//! the parser is a security boundary; a bad file changes nothing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_mod::{Handover, HandoverHost, HandoverMod, HandoverReturn, HandoverTarget, RepoRef};
use std::path::{Path, PathBuf};

fn valid() -> Handover {
    Handover {
        created: 1734690000,
        game_version: "0.3.1".to_string(),
        reason: "lan-mismatch".to_string(),
        host: HandoverHost {
            name: "Host".to_string(),
            address: "192.168.1.20:4711".to_string(),
        },
        target: HandoverTarget {
            set_hash: "0123456789abcdef".to_string(),
            mods: vec![
                HandoverMod {
                    id: "core_lib".to_string(),
                    version: sf_mod::ModVersion::parse("0.4.0").unwrap(),
                    mod_hash: "fedcba9876543210".to_string(),
                    sha256: Some("a".repeat(64)),
                    repo: Some(RepoRef {
                        id: "openforce-community".to_string(),
                        root_fingerprint: "b".repeat(64),
                        url: "https://example.invalid/index/".to_string(),
                    }),
                },
                HandoverMod {
                    id: "folder_mod".to_string(),
                    version: sf_mod::ModVersion::parse("1").unwrap(),
                    mod_hash: "0011223344556677".to_string(),
                    sha256: None,
                    repo: None,
                },
            ],
        },
        local_set_hash: "aaaaaaaaaaaaaaaa".to_string(),
        ret: HandoverReturn {
            action: "join".to_string(),
            address: "192.168.1.20:4711".to_string(),
        },
    }
}

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sfmod-handover-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// Write (atomic, under `.repo/`) and read back unchanged; delete removes it
/// (MODREPO-01-142, -151).
#[test]
fn handover_write_and_load_round_trip() {
    let root = scratch("roundtrip");
    let doc = valid();
    let path = Handover::write_atomic(&root, &doc).unwrap();
    assert_eq!(path, root.join(".repo/handover.json"));
    assert_eq!(Handover::load(&root).unwrap(), doc);
    assert_eq!(Handover::load_from(&path).unwrap(), doc);
    Handover::delete(&root).unwrap();
    assert!(Handover::load(&root).is_err());
    Handover::delete(&root).unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

/// A mutated valid document (through `serde_json::Value`, so each case breaks exactly
/// one rule).
fn mutated(mutate: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    let mut value: serde_json::Value = serde_json::from_str(&valid().to_json()).unwrap();
    mutate(&mut value);
    serde_json::to_vec(&value).unwrap()
}

fn set<'a>(value: &'a mut serde_json::Value, key: &str) -> &'a mut serde_json::Value {
    let map = value.as_object_mut().expect("the document is an object");
    if !map.contains_key(key) {
        map.insert(key.to_string(), serde_json::Value::Null);
    }
    map.get_mut(key).expect("the key was inserted above")
}

fn mod_at(value: &mut serde_json::Value, index: usize) -> &mut serde_json::Value {
    value
        .get_mut("target")
        .and_then(|t| t.get_mut("mods"))
        .and_then(|m| m.get_mut(index))
        .expect("the valid document has the mod")
}

/// MODREPO-01-144: every bound refuses the file whole — wrong format, oversize, bad
/// times, bad addresses, bad hashes, bad ids, non-https repo URLs, duplicates.
#[test]
fn handover_bounds_refuse_the_file_whole() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "unknown major",
            mutated(|v| {
                *set(v, "format") = serde_json::json!("openforce.modhandover.v2");
            }),
        ),
        (
            "created zero",
            mutated(|v| *set(v, "created") = serde_json::json!(0)),
        ),
        (
            "created negative",
            mutated(|v| *set(v, "created") = serde_json::json!(-1)),
        ),
        (
            "reason",
            mutated(|v| {
                *set(v, "reason") = serde_json::json!("something-else");
            }),
        ),
        (
            "host name too long",
            mutated(|v| {
                let host = set(v, "host");
                *host.get_mut("name").unwrap() = serde_json::json!("x".repeat(33));
            }),
        ),
        (
            "host name control",
            mutated(|v| {
                let host = set(v, "host");
                *host.get_mut("name").unwrap() = serde_json::json!("a\u{0001}b");
            }),
        ),
        (
            "host address is a name",
            mutated(|v| {
                let host = set(v, "host");
                *host.get_mut("address").unwrap() = serde_json::json!("example.com:4711");
            }),
        ),
        (
            "host address bad ip",
            mutated(|v| {
                let host = set(v, "host");
                *host.get_mut("address").unwrap() = serde_json::json!("999.1.1.1:4711");
            }),
        ),
        (
            "return action",
            mutated(|v| {
                let ret = set(v, "return");
                *ret.get_mut("action").unwrap() = serde_json::json!("stay");
            }),
        ),
        (
            "game version too long",
            mutated(|v| {
                *set(v, "game_version") = serde_json::json!("v".repeat(33));
            }),
        ),
        (
            "set_hash upper",
            mutated(|v| {
                let target = set(v, "target");
                *target.get_mut("set_hash").unwrap() = serde_json::json!("0123456789ABCDEF");
            }),
        ),
        (
            "local hash short",
            mutated(|v| {
                *set(v, "local_set_hash") = serde_json::json!("abcd");
            }),
        ),
        (
            "mod id traversal",
            mutated(|v| {
                *mod_at(v, 0).get_mut("id").unwrap() = serde_json::json!("../evil");
            }),
        ),
        (
            "mod id dot",
            mutated(|v| {
                *mod_at(v, 0).get_mut("id").unwrap() = serde_json::json!(".hidden");
            }),
        ),
        (
            "mod version",
            mutated(|v| {
                *mod_at(v, 0).get_mut("version").unwrap() = serde_json::json!("1.x");
            }),
        ),
        (
            "mod hash short",
            mutated(|v| {
                *mod_at(v, 0).get_mut("mod_hash").unwrap() = serde_json::json!("abc");
            }),
        ),
        (
            "mod sha upper",
            mutated(|v| {
                *mod_at(v, 0).get_mut("sha256").unwrap() = serde_json::json!("A".repeat(64));
            }),
        ),
        (
            "repo url http",
            mutated(|v| {
                let repo = mod_at(v, 0).get_mut("repo").unwrap();
                *repo.get_mut("url").unwrap() = serde_json::json!("http://127.0.0.1:9/index/");
            }),
        ),
        (
            "repo url userinfo",
            mutated(|v| {
                let repo = mod_at(v, 0).get_mut("repo").unwrap();
                *repo.get_mut("url").unwrap() =
                    serde_json::json!("https://user@example.invalid/index/");
            }),
        ),
        (
            "repo fingerprint short",
            mutated(|v| {
                let repo = mod_at(v, 0).get_mut("repo").unwrap();
                *repo.get_mut("root_fingerprint").unwrap() = serde_json::json!("abcd");
            }),
        ),
        (
            "duplicate mod",
            mutated(|v| {
                let again = mod_at(v, 0).clone();
                v.get_mut("target")
                    .and_then(|t| t.get_mut("mods"))
                    .unwrap()
                    .as_array_mut()
                    .unwrap()
                    .push(again);
            }),
        ),
        ("mods over 256", {
            let mut many = valid();
            many.target.mods = (0..257)
                .map(|i| HandoverMod {
                    id: format!("m{i}"),
                    ..valid().target.mods[1].clone()
                })
                .collect();
            many.to_json().into_bytes()
        }),
        ("truncated", {
            let text = valid().to_json();
            text.as_bytes()[..80].to_vec()
        }),
        ("not an object", b"[1,2,3]".to_vec()),
        ("empty", Vec::new()),
    ];
    for (name, bytes) in cases {
        assert!(Handover::parse(&bytes).is_err(), "{name} must be refused");
    }
    // Over the 256 KiB file bound (checked before parsing).
    let mut oversized = valid().to_json().into_bytes();
    oversized.resize(256 * 1024 + 1, b' ');
    assert!(
        Handover::parse(&oversized).is_err(),
        "oversize must be refused"
    );
    // Deeply nested unknown field (MODREPO-01-44 via the depth bound).
    let deep = mutated(|v| {
        let mut inner = serde_json::json!(1);
        for _ in 0..40 {
            inner = serde_json::json!({ "x": inner });
        }
        *set(v, "deep") = inner;
    });
    assert!(
        Handover::parse(&deep).is_err(),
        "nesting past 32 must be refused"
    );
}

/// MODREPO-01-03/-143: unknown fields (including a would-be `password`) of a known
/// major are ignored; the reader never reads a password because there is nowhere for
/// one to land.
#[test]
fn handover_unknown_fields_are_ignored() {
    let bytes = mutated(|v| {
        *set(v, "password") = serde_json::json!("hunter2");
        *set(v, "future") = serde_json::json!({ "anything": true });
        let host = set(v, "host").as_object_mut().unwrap();
        host.insert("note".to_string(), serde_json::json!("hi"));
    });
    assert_eq!(Handover::parse(&bytes).unwrap(), valid());
}

/// MODREPO-01-145: older than 24 h is stale; a future `created` is not.
#[test]
fn handover_stale_after_a_day() {
    let doc = valid();
    assert!(!doc.is_stale_at(doc.created));
    assert!(!doc.is_stale_at(doc.created + 24 * 60 * 60));
    assert!(doc.is_stale_at(doc.created + 24 * 60 * 60 + 1));
    assert!(!doc.is_stale_at(doc.created - 1));
}

fn run_seeded_fuzz(cases: usize) {
    let base = valid().to_json().into_bytes();
    let mut state = 0xD1B5_4A32_D192_ED03u64;
    let mut next = move || {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    for _ in 0..cases {
        let mut mutated: Vec<u8> = base.clone();
        match next() % 3 {
            0 => {
                let keep = (next() as usize) % (mutated.len() + 1);
                mutated.truncate(keep);
            }
            1 => {
                for _ in 0..(1 + (next() % 8)) {
                    if mutated.is_empty() {
                        break;
                    }
                    let at = (next() as usize) % mutated.len();
                    if let Some(byte) = mutated.get_mut(at) {
                        *byte = (next() % 256) as u8;
                    }
                }
            }
            _ => {
                for _ in 0..(1 + (next() % 4)) {
                    let at = (next() as usize) % (mutated.len() + 1);
                    mutated.insert(at, (next() % 128) as u8);
                }
            }
        }
        if let Ok(parsed) = Handover::parse(&mutated) {
            assert!(parsed.validate().is_ok());
            assert_eq!(
                Handover::parse(parsed.to_json().as_bytes()).unwrap(),
                parsed
            );
            // The invariants the setup relies on, whatever the mutation left standing.
            for m in &parsed.target.mods {
                assert!(sf_mod::is_plain_id(&m.id) && !m.id.starts_with('.'));
                assert_eq!(m.mod_hash.len(), 16);
            }
            let _ = Path::new("");
        }
    }
}

/// MODREPO-01-159: seeded mutation of the handover never panics (4096 cases here).
#[test]
fn seeded_mutation_of_a_handover_never_panics() {
    run_seeded_fuzz(4096);
}

/// The long run (100k cases) for `cargo xtask heavy`.
#[test]
#[ignore = "heavy: seeded handover fuzz, 100k cases"]
fn seeded_mutation_of_a_handover_never_panics_long() {
    run_seeded_fuzz(100_000);
}
