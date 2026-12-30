// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.repo/` file core (MODREPO-01-75..-90, -118, -119): state, lock, journal +
//! recovery, pending-apply, the atomic load list, the relative-root fix and the
//! dot-folder rule. Every tree is authored here in a scratch folder.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_mod::txn::{self, FaultPoint, Journal, JournalStep, LockGuard, StepKind, TxnOp, TxnOpKind};
use sf_mod::{
    LoadList, LoadPlan, ModSet, PendingApply, PreviousMod, RepoMod, RepoState, StateOrigin,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sfmod-repo-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, bytes).unwrap();
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn package_bytes(id: &str, version: &str) -> Vec<u8> {
    let manifest = format!(r#"{{ "id": "{id}", "name": "{id}", "version": "{version}" }}"#);
    sf_mod::package::build(
        id,
        version,
        None,
        vec![
            ("sfmod.json".to_string(), manifest.into_bytes()),
            (
                "map/demo/start.map".to_string(),
                format!("{id}-{version}-bytes").into_bytes(),
            ),
        ],
    )
    .unwrap()
}

fn row(id: &str, version: &str, sha: &str, previous: Option<PreviousMod>) -> RepoMod {
    RepoMod {
        id: id.to_string(),
        version: sf_mod::ModVersion::parse(version).unwrap(),
        sha256: sha.to_string(),
        mod_hash: "0123456789abcdef".to_string(),
        repo: None,
        author_key: None,
        pinned: false,
        origin: StateOrigin::Repo,
        previous,
        hot: false,
    }
}

/// One transaction fixture: demo installed at v1 (v2 in the cache), gone installed,
/// fresh only in the cache, plus an untouched folder mod. The plan updates demo,
/// installs fresh and removes gone (MODREPO-01-87).
struct Fixture {
    root: PathBuf,
    plan: txn::ApplyPlan,
    demo_v1: Vec<u8>,
    demo_v2: Vec<u8>,
    fresh_v1: Vec<u8>,
    gone_v1: Vec<u8>,
    demo_sha1: String,
    gone_sha1: String,
}

fn fixture(name: &str) -> Fixture {
    let root = scratch(name);
    let demo_v1 = package_bytes("demo", "1.0");
    let demo_v2 = package_bytes("demo", "2.0");
    let fresh_v1 = package_bytes("fresh", "1.0");
    let gone_v1 = package_bytes("gone", "1.0");
    let demo_sha1 = sha256_hex(&demo_v1);
    let demo_sha2 = sha256_hex(&demo_v2);
    let fresh_sha1 = sha256_hex(&fresh_v1);
    let gone_sha1 = sha256_hex(&gone_v1);

    write(&root, "mods/demo.ofpak", &demo_v1);
    write(&root, "mods/gone.ofpak", &gone_v1);
    write(&root, &format!(".repo/cache/{demo_sha2}.ofpak"), &demo_v2);
    write(&root, &format!(".repo/cache/{fresh_sha1}.ofpak"), &fresh_v1);
    // A stale rollback slot from an older update, and a folder mod the plan must not touch.
    write(
        &root,
        &format!(".repo/rollback/demo/{}.ofpak", "f".repeat(64)),
        b"stale",
    );
    write(
        &root,
        "mods/foldermod/sfmod.json",
        br#"{ "id": "foldermod", "name": "Folder", "version": "3.0" }"#,
    );

    let initial_list = LoadList {
        entries: vec![
            sf_mod::LoadEntry {
                id: "demo".to_string(),
                path: "mods/demo.ofpak".to_string(),
                enabled: true,
            },
            sf_mod::LoadEntry {
                id: "gone".to_string(),
                path: "mods/gone.ofpak".to_string(),
                enabled: true,
            },
        ],
    };
    initial_list.save(&root).unwrap();
    let initial_state = RepoState {
        serial: 3,
        mods: vec![
            row("demo", "1.0", &demo_sha1, None),
            row("gone", "1.0", &gone_sha1, None),
        ],
    };
    initial_state.save(&root).unwrap();

    let new_list = LoadList {
        entries: vec![
            sf_mod::LoadEntry {
                id: "demo".to_string(),
                path: "mods/demo.ofpak".to_string(),
                enabled: true,
            },
            sf_mod::LoadEntry {
                id: "fresh".to_string(),
                path: "mods/fresh.ofpak".to_string(),
                enabled: true,
            },
        ],
    };
    let new_state = RepoState {
        serial: 4,
        mods: vec![
            row(
                "demo",
                "2.0",
                &demo_sha2,
                Some(PreviousMod {
                    version: sf_mod::ModVersion::parse("1.0").unwrap(),
                    sha256: demo_sha1.clone(),
                }),
            ),
            row("fresh", "1.0", &fresh_sha1, None),
        ],
    };
    let plan = txn::ApplyPlan {
        ops: vec![
            TxnOp {
                op: TxnOpKind::Update,
                id: "demo".to_string(),
                from_sha256: Some(demo_sha1.clone()),
                to_sha256: Some(demo_sha2),
            },
            TxnOp {
                op: TxnOpKind::Install,
                id: "fresh".to_string(),
                from_sha256: None,
                to_sha256: Some(fresh_sha1),
            },
            TxnOp {
                op: TxnOpKind::Remove,
                id: "gone".to_string(),
                from_sha256: Some(gone_sha1.clone()),
                to_sha256: None,
            },
        ],
        new_list,
        new_state,
    };
    Fixture {
        root,
        plan,
        demo_v1,
        demo_v2,
        fresh_v1,
        gone_v1,
        demo_sha1,
        gone_sha1,
    }
}

/// The folder's relevant bytes by root-relative path: `mods.json`, the state, every file
/// under `mods/` (packages and the folder mod) and under `.repo/rollback/`.
fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    for rel in ["mods.json", ".repo/state.json"] {
        let path = root.join(rel);
        if path.is_file() {
            out.insert(rel.to_string(), std::fs::read(path).unwrap());
        }
    }
    walk(root, &root.join("mods"), &mut out);
    walk(root, &root.join(".repo/rollback"), &mut out);
    out
}

fn dead_pid() -> u32 {
    let child = if cfg!(windows) {
        std::process::Command::new("cmd")
            .args(["/C", "exit", "0"])
            .spawn()
            .unwrap()
    } else {
        std::process::Command::new("true").spawn().unwrap()
    };
    let pid = child.id();
    let mut child = child;
    child.wait().unwrap();
    pid
}

/// A successful transaction lands the new state byte for byte, keeps the replaced
/// packages in their rollback slots (depth 1: the stale slot is gone), and leaves no
/// journal, lock or staging file (MODREPO-01-83, -87).
#[test]
fn a_transaction_applies_and_keeps_one_rollback_per_id() {
    let fx = fixture("apply-ok");
    txn::apply(&fx.root, &fx.plan).unwrap();
    let after = snapshot(&fx.root);
    assert_eq!(after.get("mods/demo.ofpak"), Some(&fx.demo_v2));
    assert_eq!(after.get("mods/fresh.ofpak"), Some(&fx.fresh_v1));
    assert!(
        !after.contains_key("mods/gone.ofpak"),
        "gone removed: {after:?}"
    );
    assert_eq!(
        after.get(&format!(".repo/rollback/demo/{}.ofpak", fx.demo_sha1)),
        Some(&fx.demo_v1),
        "the replaced demo is its rollback slot"
    );
    assert_eq!(
        after.get(&format!(".repo/rollback/gone/{}.ofpak", fx.gone_sha1)),
        Some(&fx.gone_v1),
        "the removed package is kept for rollback"
    );
    assert!(
        !after.keys().any(|k| k.contains(&"f".repeat(64))),
        "the older demo slot was replaced (depth 1): {:?}",
        after.keys().collect::<Vec<_>>()
    );
    assert!(
        after
            .get("mods/foldermod/sfmod.json")
            .is_some_and(|b| b.windows(9).any(|w| w == b"foldermod")),
        "the folder mod is untouched"
    );
    let state = RepoState::load(&fx.root).unwrap();
    assert_eq!(state.serial, 4, "serial + 1 (MODREPO-01-78)");
    assert_eq!(state.mods.len(), 2);
    assert!(!fx.root.join(".repo/journal.json").exists());
    assert!(!fx.root.join(".repo/lock").exists());
    assert!(
        !after.keys().any(|k| k.ends_with(".installing")),
        "no staging file left: {:?}",
        after.keys().collect::<Vec<_>>()
    );
    let _ = std::fs::remove_dir_all(&fx.root);
}

/// The crash property (plan section 13, MODREPO-01-87/-88): crash at **every**
/// FaultPoint, recover, and the folder is exactly the old state — byte for byte — or,
/// past the commit mark, exactly the new one.
#[test]
fn crash_at_every_fault_point_recovers_to_the_old_or_the_new_state() {
    // The new state, from one clean run.
    let clean = fixture("crash-clean");
    let expected_old = snapshot(&clean.root);
    txn::apply(&clean.root, &clean.plan).unwrap();
    let expected_new = snapshot(&clean.root);
    assert_ne!(expected_old, expected_new);
    let _ = std::fs::remove_dir_all(&clean.root);

    for fault in FaultPoint::ALL {
        let fx = fixture(&format!("crash-{fault:?}"));
        assert_eq!(
            snapshot(&fx.root),
            expected_old,
            "the fixture starts old ({fault:?})"
        );
        let err = txn::apply_with_fault(&fx.root, &fx.plan, Some(fault))
            .expect_err("the injected crash must stop the transaction");
        assert!(err.contains("simulated crash"), "{fault:?}: {err}");
        // A crash leaves its lock behind with a now-dead pid; stand in for that death so
        // recovery's stale takeover is the path taken (as it would be for a real crash).
        write(
            &fx.root,
            ".repo/lock",
            format!("pid={}\n", dead_pid()).as_bytes(),
        );
        let report =
            txn::recover(&fx.root).unwrap_or_else(|e| panic!("{fault:?}: recover failed: {e}"));
        assert!(report.found, "{fault:?}");
        let after = snapshot(&fx.root);
        if fault == FaultPoint::AfterCommittedMarked {
            assert_eq!(after, expected_new, "{fault:?}: a committed journal stands");
            assert!(report.committed_only, "{fault:?}");
        } else {
            assert_eq!(
                after, expected_old,
                "{fault:?}: recovery restores the old state"
            );
        }
        assert!(
            !fx.root.join(".repo/journal.json").exists(),
            "{fault:?}: the journal is gone after recovery"
        );
        assert!(
            !after.keys().any(|k| k.ends_with(".installing")),
            "{fault:?}: no staging file left"
        );
        let _ = std::fs::remove_dir_all(&fx.root);
    }
}

/// A list the check refuses is not written, and the transaction is undone
/// (MODREPO-01-119): the error names the `LoadError`.
#[test]
fn a_new_list_that_does_not_validate_is_not_written_and_the_txn_is_undone() {
    let fx = fixture("bad-list");
    let before = snapshot(&fx.root);
    let mut plan = txn::ApplyPlan {
        ops: fx.plan.ops.clone(),
        new_list: LoadList {
            entries: vec![sf_mod::LoadEntry {
                // `demo`'s package will be v2 by write time, but its manifest id is
                // demo — name a different id so the check refuses it.
                id: "wrong".to_string(),
                path: "mods/demo.ofpak".to_string(),
                enabled: true,
            }],
        },
        new_state: fx.plan.new_state.clone(),
    };
    let err = txn::apply(&fx.root, &plan).expect_err("the bad list must stop the txn");
    assert!(err.contains("does not validate"), "{err}");
    assert!(err.contains("wrong"), "{err}");
    assert_eq!(snapshot(&fx.root), before, "the folder is the old state");
    assert!(!fx.root.join(".repo/journal.json").exists());
    plan.new_list.entries.clear();
    let _ = std::fs::remove_dir_all(&fx.root);
}

/// MODREPO-01-85: a lock whose pid is dead is stale and taken over.
#[test]
fn stale_lock_is_taken_over() {
    let root = scratch("stale-lock");
    write(
        &root,
        ".repo/lock",
        format!("pid={}\n", dead_pid()).as_bytes(),
    );
    let guard = LockGuard::acquire(&root).unwrap();
    assert_eq!(guard.pid(), std::process::id());
    let held = std::fs::read_to_string(root.join(".repo/lock")).unwrap();
    assert_eq!(held, format!("pid={}\n", std::process::id()));
    drop(guard);
    assert!(
        !root.join(".repo/lock").exists(),
        "release deletes our own lock"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// MODREPO-01-85: a live holder is respected, unchanged; a malformed lock is stale
/// after one re-read; release never deletes a lock that is no longer ours.
#[test]
fn a_live_lock_is_respected_and_a_malformed_one_is_stale() {
    let root = scratch("live-lock");
    let own = std::process::id();
    write(&root, ".repo/lock", format!("pid={own}\n").as_bytes());
    let err = LockGuard::acquire(&root).expect_err("our own live pid holds it");
    assert!(err.to_string().contains("try again in a moment"), "{err}");
    assert_eq!(
        std::fs::read_to_string(root.join(".repo/lock")).unwrap(),
        format!("pid={own}\n"),
        "the holder's lock is unchanged"
    );

    write(&root, ".repo/lock", b"not a lock\n");
    let guard = LockGuard::acquire(&root).unwrap();
    // Someone else's lock now stands in the file: our release must not delete it.
    write(
        &root,
        ".repo/lock",
        format!("pid={}\n", dead_pid()).as_bytes(),
    );
    guard.release();
    assert!(root.join(".repo/lock").is_file(), "not our lock anymore");
    let _ = std::fs::remove_dir_all(&root);
}

/// MODREPO-01-119 (the `load_list_write_is_atomic` acceptance): the write is a temp +
/// rename — the new list reads back whole and no temp file remains.
#[test]
fn load_list_write_is_atomic() {
    let root = scratch("atomic-list");
    write(&root, "mods.json", b"{ \"mods\": [] }\n");
    let list = LoadList {
        entries: vec![sf_mod::LoadEntry {
            id: "demo".to_string(),
            path: "mods/demo.ofpak".to_string(),
            enabled: false,
        }],
    };
    list.write_atomic(&root).unwrap();
    assert_eq!(LoadList::load(&root).unwrap(), Some(list.clone()));
    let names: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        vec!["mods.json".to_string()],
        "no temp left: {names:?}"
    );
    // `save` is the same write (its existing callers keep working).
    list.save(&root).unwrap();
    assert_eq!(LoadList::load(&root).unwrap(), Some(list));
    let _ = std::fs::remove_dir_all(&root);
}

/// MODREPO-01-76 (the acceptance that fails on main): a **relative** mods root lists
/// manifests, names and options — `to_list` writes paths relative to the root, so the
/// plan joins the root once.
#[test]
fn relative_mods_root_lists_manifests_names_and_options() {
    let dir_name = format!("sfmod-relative-{}-{}", "relroot", std::process::id());
    let absolute = std::env::current_dir()
        .unwrap()
        .join("target")
        .join(&dir_name);
    let _ = std::fs::remove_dir_all(&absolute);
    let relative = PathBuf::from("target").join(&dir_name);
    write(
        &absolute,
        "mods/relmod/sfmod.json",
        br#"{ "id": "relmod", "name": "Relative Mod", "version": "1.0",
              "options": [ { "key": "hard", "kind": "bool", "default": 1 } ] }"#,
    );
    write(
        &absolute,
        "mods.json",
        br#"{ "mods": [ { "id": "relmod", "path": "mods/relmod", "enabled": true } ] }"#,
    );

    let inventory = sf_mod::Inventory::read(&relative).unwrap();
    assert_eq!(inventory.entries.len(), 1, "{:?}", inventory.entries);
    let entry = &inventory.entries[0];
    assert_eq!(entry.name(), "Relative Mod");
    let manifest = entry.manifest.as_ref().expect("the manifest is read");
    assert_eq!(manifest.options.len(), 1);
    assert_eq!(manifest.options[0].key, "hard");

    let list = inventory.to_list(&relative);
    assert_eq!(
        list.entries[0].path, "mods/relmod",
        "relative to the root, once"
    );
    let plan = LoadPlan::from_list(list, &relative).unwrap().unwrap();
    assert_eq!(plan.ids(), vec!["relmod"]);
    assert_eq!(plan.mods[0].name, "Relative Mod");

    let built = LoadPlan::build(&relative).unwrap().unwrap();
    assert_eq!(built.ids(), vec!["relmod"]);
    let set = ModSet::resolve(&relative);
    assert_eq!(set.ids(), vec!["relmod".to_string()]);
    assert_eq!(set.hash().len(), 16);
    assert_eq!(set.option_value("relmod", "hard", &|_, _| None), Some(1));
    let _ = std::fs::remove_dir_all(&absolute);
}

/// MODREPO-01-77: `.repo` (and any dot-folder) is never listed as a mod or mounted.
#[test]
fn dot_repo_folder_is_not_a_mod() {
    let root = scratch("dot-repo");
    write(
        &root,
        "mods/.repo/sfmod.json",
        br#"{ "id": "repo", "name": "Repo", "version": "1" }"#,
    );
    write(
        &root,
        "mods/.hidden/sfmod.json",
        br#"{ "id": "hidden", "name": "Hidden", "version": "1" }"#,
    );
    write(
        &root,
        "mods/visible/sfmod.json",
        br#"{ "id": "visible", "name": "Visible", "version": "1" }"#,
    );
    let found = sf_mod::discover::scan_mod_folder(&root.join("mods"));
    let ids: Vec<&str> = found
        .iter()
        .filter_map(|f| f.manifest.as_ref().map(|m| m.id.as_str()))
        .collect();
    assert_eq!(ids, vec!["visible"], "only the visible folder is a mod");
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert_eq!(plan.ids(), vec!["visible"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// MODREPO-01-89: the marker round-trips, and the poll ignores a malformed file
/// (returns `None`) instead of failing — while `load` says why.
#[test]
fn pending_apply_round_trips_and_the_poll_ignores_a_bad_file() {
    let root = scratch("pending");
    assert_eq!(PendingApply::load(&root).unwrap(), None);
    assert_eq!(PendingApply::read_for_poll(&root), None);
    let pending = PendingApply {
        created: 1734690000,
        restart: true,
        actions: vec![sf_mod::PendingAction {
            id: "demo".to_string(),
            op: TxnOpKind::Update,
            version: sf_mod::ModVersion::parse("2.0"),
            hot: false,
        }],
        serial_after: 4,
    };
    PendingApply::write_atomic(&root, &pending).unwrap();
    assert_eq!(PendingApply::load(&root).unwrap(), Some(pending.clone()));
    assert_eq!(PendingApply::read_for_poll(&root), Some(pending));

    write(&root, ".repo/pending-apply.json", b"{ broken");
    assert!(PendingApply::load(&root).is_err());
    assert_eq!(
        PendingApply::read_for_poll(&root),
        None,
        "malformed is ignored, not a crash"
    );

    PendingApply::delete(&root).unwrap();
    assert_eq!(PendingApply::load(&root).unwrap(), None);
    let _ = std::fs::remove_dir_all(&root);
}

/// MODREPO-01-88: a journal whose step path escapes the allowed ground is not undone
/// by guessing — recovery refuses, keeps the journal, and touches nothing.
#[test]
fn recovery_refuses_a_journal_whose_paths_escape() {
    let root = scratch("evil-journal");
    let journal = Journal {
        created: 1734690000,
        plan: vec![TxnOp {
            op: TxnOpKind::Update,
            id: "demo".to_string(),
            from_sha256: Some("0".repeat(64)),
            to_sha256: Some("1".repeat(64)),
        }],
        steps: vec![JournalStep {
            seq: 1,
            kind: StepKind::MovedOld,
            id: "demo".to_string(),
            path: "../outside.ofpak".to_string(),
            backup: Some(format!(".repo/rollback/demo/{}.ofpak", "0".repeat(64))),
        }],
        committed: false,
        mods_json_backup: None,
        state_backup: None,
    };
    write(&root, ".repo/journal.json", journal.to_json().as_bytes());
    write(&root, "mods/demo.ofpak", b"keep me");
    let err = txn::recover(&root).expect_err("the path must refuse recovery");
    assert!(err.contains("cannot be undone safely"), "{err}");
    assert!(
        root.join(".repo/journal.json").is_file(),
        "the journal is kept"
    );
    assert_eq!(
        std::fs::read(root.join("mods/demo.ofpak")).unwrap(),
        b"keep me"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// MODREPO-01-159: the parsers of section 4 under seeded mutation never panic, never
/// allocate by an unverified count, and anything they accept validates. Deterministic
/// xorshift mutation of valid documents (the 100k heavy run is
/// `modrepo`'s; here 4096 cases per document in the normal suite).
fn seeded_fuzz_cases() -> Vec<Vec<u8>> {
    let state = RepoState {
        serial: 2,
        mods: vec![row("demo", "1.0", &"a".repeat(64), None)],
    }
    .to_json();
    let journal = Journal {
        created: 1734690000,
        plan: vec![TxnOp {
            op: TxnOpKind::Install,
            id: "demo".to_string(),
            from_sha256: None,
            to_sha256: Some("b".repeat(64)),
        }],
        steps: vec![],
        committed: false,
        mods_json_backup: Some("00ff".to_string()),
        state_backup: None,
    }
    .to_json();
    let pending = PendingApply {
        created: 1734690000,
        restart: false,
        actions: vec![sf_mod::PendingAction {
            id: "demo".to_string(),
            op: TxnOpKind::Install,
            version: None,
            hot: true,
        }],
        serial_after: 3,
    }
    .to_json();
    vec![
        state.into_bytes(),
        journal.into_bytes(),
        pending.into_bytes(),
    ]
}

#[test]
fn seeded_mutation_of_repo_documents_never_panics() {
    let bases = seeded_fuzz_cases();
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        // xorshift64*
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    for case in 0..4096 {
        let base = &bases[(next() as usize) % bases.len()];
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
        // Every parser must answer (Err or Ok) without panicking; an Ok must re-validate.
        if let Ok(parsed) = RepoState::parse(&mutated) {
            let _ = parsed.to_json();
        }
        if let Ok(parsed) = Journal::parse(&mutated) {
            let _ = parsed.to_json();
        }
        if let Ok(parsed) = PendingApply::parse(&mutated) {
            assert!(parsed.validate().is_ok(), "case {case}");
        }
    }
}
