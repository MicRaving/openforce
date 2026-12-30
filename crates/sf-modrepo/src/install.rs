// SPDX-License-Identifier: GPL-3.0-or-later
//! Verifying a downloaded release and applying it: the five install conditions
//! (MODREPO-01-91), the transaction over `sf_mod::txn` (MODREPO-01-87, -118, -119), the D5
//! apply decision (MODREPO-01-120..-123), rollback and pin (MODREPO-01-90). **Ours**: the
//! original has no mod repository.
//!
//! Every check runs before `mods/` changes: the outer SHA-256 (the download did it), then
//! `sf_mod::package::verify`, the manifest id/version against the index entry, the package's
//! `stream` against `mod_hash`, and `compat::analyze` finding no native code
//! (MODREPO-01-100). Only then is the transaction's journal written.
//!
//! The apply decision is one pure function so the setup and the game always agree:
//! nothing running -> apply now; running and the change is hot -> apply now; running and
//! not hot -> prepare, write `pending-apply.json`, show the banner (MODREPO-01-125).

use crate::index::Release;
use crate::store::RepoLayout;
use sf_mod::apply::{PendingAction, PendingApply};
use sf_mod::loadorder::{LoadList, LoadPlan};
use sf_mod::{
    ApplyPlan, ModKind, PreviousMod, RepoMod, RepoRef, RepoState, StateOrigin, TxnOp, TxnOpKind,
};
use std::path::Path;

/// Whether a game or editor of this install is running (the launcher's check,
/// MODREPO-01-120). The setup supplies the real probe; tests supply [`FixedGame`].
pub trait GameRunning {
    fn game_running(&self) -> bool;
}

/// The probe that always answers "nothing runs" (tests, sfkit).
#[derive(Clone, Copy, Debug, Default)]
pub struct NoGame;

impl GameRunning for NoGame {
    fn game_running(&self) -> bool {
        false
    }
}

/// A fixed answer (tests).
#[derive(Clone, Copy, Debug, Default)]
pub struct FixedGame(pub bool);

impl GameRunning for FixedGame {
    fn game_running(&self) -> bool {
        self.0
    }
}

/// What happens to a prepared change (MODREPO-01-120..-123).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyMode {
    /// The transaction applies at once (nothing runs, or the change is hot).
    Now,
    /// The transaction is prepared; `pending-apply.json` tells the game; the banner offers
    /// Restart now.
    Prepared,
}

/// The D5 decision (MODREPO-01-120, -121, -122): one function both programs use.
pub fn decide_apply_mode(game_running: bool, hot: bool) -> ApplyMode {
    match (game_running, hot) {
        (false, _) => ApplyMode::Now,
        (true, true) => ApplyMode::Now,
        (true, false) => ApplyMode::Prepared,
    }
}

/// What a verified package is, for the plan and the hot classification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedRelease {
    /// The package file (the cache blob or the installed `.ofpak`).
    pub path: std::path::PathBuf,
    /// Every file the package carries (`/` separators).
    pub files: Vec<String>,
    pub kind: ModKind,
    /// The package's `stream` hash (16 lower-case hex).
    pub mod_hash: String,
    /// The manifest's version text.
    pub version: String,
    /// The compatibility verdict's one line (kept for the details page).
    pub compat_line: String,
}

/// Verify one downloaded release against the index entry (MODREPO-01-91, -100). The outer
/// SHA-256 is checked too (a blob that changed after download is refused).
pub fn verify_release(blob: &Path, id: &str, release: &Release) -> Result<VerifiedRelease, String> {
    let actual = crate::text::sha256_file(blob)?;
    if actual != release.sha256 {
        return Err(format!(
            "{} hashes to {actual}, the index says {} (MODREPO-01-91)",
            blob.display(),
            release.sha256
        ));
    }
    let package = sf_mod::package::verify(blob)?;
    if package.index.mod_id != id {
        return Err(format!(
            "the package declares mod {:?}, the index entry {id:?} (MODREPO-01-91)",
            package.index.mod_id
        ));
    }
    let package_version = crate::text::parse_version(&package.index.version).ok_or_else(|| {
        format!(
            "the package version {:?} does not parse",
            package.index.version
        )
    })?;
    if package_version != release.version {
        return Err(format!(
            "the package is version {package_version}, the index entry {} (MODREPO-01-91)",
            release.version
        ));
    }
    let files = sf_mod::ModFiles::open(blob)?.all_files()?;
    let mod_hash = match &package.index.stream {
        Some(stream) => stream.clone(),
        None => sf_mod::ModFiles::open(blob)?.hash()?.2,
    };
    if mod_hash != release.mod_hash {
        return Err(format!(
            "the package's stream hash is {mod_hash}, the index entry {} (MODREPO-01-74)",
            release.mod_hash
        ));
    }
    let report = sf_mod::compat::analyze_path(blob, &sf_mod::compat::Context::default())?;
    if report
        .findings
        .iter()
        .any(|finding| finding.topic == sf_mod::compat::Topic::NativeCode)
    {
        return Err(format!(
            "the package carries native code; it is never installed (MODREPO-01-100): {}",
            report.one_line()
        ));
    }
    Ok(VerifiedRelease {
        path: blob.to_path_buf(),
        files,
        kind: package.manifest.kind,
        mod_hash,
        version: package.index.version.clone(),
        compat_line: report.one_line(),
    })
}

/// One mod the apply plan installs or updates, with the state facts its row records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallStep {
    pub id: String,
    pub release: Release,
    /// The repository it came from.
    pub repo: Option<RepoRef>,
    /// The author key that signed it (the pin).
    pub author_key: Option<String>,
    /// The local hot classification (MODREPO-01-78, -132).
    pub hot: bool,
}

/// The state row a step writes (MODREPO-01-78, -83, -90).
pub fn row_for(step: &InstallStep, old: Option<&RepoMod>) -> RepoMod {
    RepoMod {
        id: step.id.clone(),
        version: step.release.version,
        sha256: step.release.sha256.clone(),
        mod_hash: step.release.mod_hash.clone(),
        repo: step.repo.clone(),
        author_key: step
            .author_key
            .clone()
            .or_else(|| old.and_then(|o| o.author_key.clone())),
        pinned: old.map(|o| o.pinned).unwrap_or(false),
        origin: StateOrigin::Repo,
        previous: old.map(|o| PreviousMod {
            version: o.version,
            sha256: o.sha256.clone(),
        }),
        hot: step.hot,
    }
}

/// Build the transaction plan and its apply marker from a resolved plan (MODREPO-01-87,
/// -89). The new state's serial is the current one plus one (MODREPO-01-78).
pub fn prepare(
    ops: &[TxnOp],
    steps: &[InstallStep],
    new_list: LoadList,
    state: &RepoState,
    created: u64,
) -> Result<(ApplyPlan, PendingApply), String> {
    let mut new_state = state.clone();
    for step in steps {
        let old = new_state.get(&step.id).cloned();
        new_state.upsert(row_for(step, old.as_ref()));
    }
    for op in ops.iter().filter(|op| op.op == TxnOpKind::Remove) {
        new_state.remove(&op.id);
    }
    new_state.serial = state.serial.saturating_add(1);
    let actions: Vec<PendingAction> = ops
        .iter()
        .map(|op| {
            let step = steps.iter().find(|step| step.id == op.id);
            PendingAction {
                id: op.id.clone(),
                op: op.op,
                version: step.map(|step| step.release.version),
                hot: step.map(|step| step.hot).unwrap_or(false),
            }
        })
        .collect();
    let pending = PendingApply {
        created,
        restart: false,
        actions,
        serial_after: new_state.serial,
    };
    Ok((
        ApplyPlan {
            ops: ops.to_vec(),
            new_list,
            new_state,
        },
        pending,
    ))
}

/// Recover an interrupted transaction, then check the plan and run it (MODREPO-01-118).
/// Returns the recovery report so the page can say "the last change was interrupted and has
/// been undone".
pub fn apply(root: &Path, plan: ApplyPlan) -> Result<sf_mod::RecoveryReport, String> {
    let layout = RepoLayout::new(root);
    std::fs::create_dir_all(layout.mods_dir())
        .map_err(|e| format!("cannot create {}: {e}", layout.mods_dir().display()))?;
    std::fs::create_dir_all(layout.repo_dir())
        .map_err(|e| format!("cannot create {}: {e}", layout.repo_dir().display()))?;
    let report = sf_mod::txn::recover(root)?;
    sf_mod::txn::apply(root, &plan)?;
    Ok(report)
}

/// Write the apply marker (MODREPO-01-89).
pub fn write_pending(root: &Path, pending: &PendingApply) -> Result<std::path::PathBuf, String> {
    PendingApply::write_atomic(root, pending)
}

/// Delete the apply marker after a successful apply (MODREPO-01-89).
pub fn clear_pending(root: &Path) -> Result<(), String> {
    PendingApply::delete(root)
}

/// Restore one rollback slot (MODREPO-01-90): the slot's SHA-256 is re-verified against its
/// file name, the blob is put into the cache, and a one-operation update transaction
/// installs it and restores the previous state row.
pub fn rollback(root: &Path, id: &str) -> Result<String, String> {
    let layout = RepoLayout::new(root);
    let _ = sf_mod::txn::recover(root)?;
    let state = RepoState::load(root)?;
    let row = state
        .get(id)
        .cloned()
        .ok_or_else(|| format!("{id:?} has no state row to roll back"))?;
    let previous = row
        .previous
        .clone()
        .ok_or_else(|| format!("{id:?} has no previous version"))?;
    let slot = layout
        .rollback_slot(id)
        .join(format!("{}.ofpak", previous.sha256));
    let actual = crate::text::sha256_file(&slot)
        .map_err(|e| format!("{}: {e} (MODREPO-01-90)", slot.display()))?;
    if actual != previous.sha256 {
        return Err(format!(
            "the rollback slot {} hashes to {actual}, not {} (MODREPO-01-90)",
            slot.display(),
            previous.sha256
        ));
    }
    let cache_blob = layout
        .cache_dir()
        .join(format!("{}.ofpak", previous.sha256));
    if !cache_blob.is_file() {
        std::fs::create_dir_all(layout.cache_dir())
            .map_err(|e| format!("cannot create {}: {e}", layout.cache_dir().display()))?;
        std::fs::copy(&slot, &cache_blob)
            .map_err(|e| format!("cannot copy the rollback slot: {e}"))?;
    }
    let list = LoadList::load(root)?.unwrap_or_default();
    let mut new_state = state.clone();
    if let Some(slot) = new_state.mods.iter_mut().find(|m| m.id == id) {
        slot.version = previous.version;
        slot.sha256 = previous.sha256.clone();
        slot.previous = None;
    }
    new_state.serial = state.serial.saturating_add(1);
    let plan = ApplyPlan {
        ops: vec![TxnOp {
            op: TxnOpKind::Update,
            id: id.to_string(),
            from_sha256: Some(row.sha256),
            to_sha256: Some(previous.sha256.clone()),
        }],
        new_list: list,
        new_state,
    };
    sf_mod::txn::apply(root, &plan)?;
    Ok(format!("{id} rolled back to {}", previous.version))
}

/// Set or clear one mod's pin (MODREPO-01-90), after recovery and under the lock.
pub fn set_pinned(root: &Path, id: &str, pinned: bool) -> Result<(), String> {
    let _ = sf_mod::txn::recover(root)?;
    let _guard = sf_mod::LockGuard::acquire(root).map_err(|e| e.to_string())?;
    let mut state = RepoState::load(root)?;
    let row = state
        .mods
        .iter_mut()
        .find(|m| m.id == id)
        .ok_or_else(|| format!("{id:?} has no state row"))?;
    row.pinned = pinned;
    state.serial = state.serial.saturating_add(1);
    state.save(root)
}

/// Check a planned load list against the mod files on disk (MODREPO-01-119): the caller
/// writes nothing the game's own plan would refuse.
pub fn check_list(list: &LoadList, root: &Path) -> Result<(), String> {
    match LoadPlan::from_list(list.clone(), root) {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(errors)) => Err(format!(
            "the load list is refused: {}",
            errors
                .iter()
                .map(|e| e.describe())
                .collect::<Vec<_>>()
                .join("; ")
        )),
        Err(e) => Err(format!("cannot read the load list: {e}")),
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// MODREPO-01-120..-122: the D5 table, every row.
    #[test]
    fn apply_mode_is_the_d5_table() {
        assert_eq!(decide_apply_mode(false, false), ApplyMode::Now);
        assert_eq!(decide_apply_mode(false, true), ApplyMode::Now);
        assert_eq!(decide_apply_mode(true, true), ApplyMode::Now);
        assert_eq!(decide_apply_mode(true, false), ApplyMode::Prepared);
        assert!(!NoGame.game_running());
        assert!(FixedGame(true).game_running());
    }
}
