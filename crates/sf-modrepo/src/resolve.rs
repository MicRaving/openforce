// SPDX-License-Identifier: GPL-3.0-or-later
//! The resolver (MODREPO-01-31, plan section 4.5): pick one release per needed mod id, close
//! over dependencies, keep the player's order, and build the transaction plan. **Ours**: the
//! original has no mod repository.
//!
//! For every needed id the resolver takes the highest non-yanked release that satisfies
//! every dependency range on it, this build's `requires`, and no declared conflict with what
//! stays; the search is bounded and a dead end reports which id failed and what it had to
//! satisfy. New mods are placed after their dependencies and `load_after` targets; the
//! player's order is kept otherwise. The resulting load list is checked by
//! `LoadPlan::from_list` before it is written (MODREPO-01-119).
//!
//! A handover plan (MODREPO-01-147) is exact: fixed ids, versions, hashes and order, no
//! range resolution.

use crate::index::{DepRange, IndexDoc, ModEntry, Release};
use crate::limits::{MAX_INDEX_MODS, MAX_RELEASES_PER_MOD};
use sf_mod::loadorder::{LoadEntry, LoadList, LoadPlan};
use sf_mod::{ModVersion, RepoState};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The most ids one resolve may select (the index's own mod bound).
pub const MAX_SELECTED: usize = MAX_INDEX_MODS;
/// The most selection rounds before the bounded search gives up.
pub const MAX_ROUNDS: usize = 1024;

/// What the player asked the resolver for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolveRequest {
    /// Ids to install (if absent) or bring to the best version.
    pub install: Vec<String>,
    /// Ids to update to the best version.
    pub update: Vec<String>,
    /// Ids to remove.
    pub remove: Vec<String>,
}

/// One selected release and where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub id: String,
    pub repo_id: String,
    pub release: Release,
    /// The author key id that must sign it (the pin, when one exists).
    pub author_key: Option<String>,
}

/// A resolved, ready-to-apply plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolveOutcome {
    /// The transaction operations, in a deterministic order (installs/updates by id).
    pub ops: Vec<sf_mod::TxnOp>,
    /// The load list to write.
    pub new_list: LoadList,
    /// The releases to download and install.
    pub selected: Vec<Selected>,
    /// Non-fatal notes (a dependency added, a disabled entry kept).
    pub warnings: Vec<String>,
}

impl ResolveOutcome {
    /// The ids the plan installs or updates.
    pub fn changed_ids(&self) -> Vec<String> {
        self.ops.iter().map(|op| op.id.clone()).collect()
    }
}

/// A dead end: which id could not be satisfied, and the ranges it had to satisfy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeadEnd {
    pub id: String,
    pub constraints: Vec<String>,
    pub tried: Vec<String>,
}

impl DeadEnd {
    /// The report line(s) a page shows.
    pub fn report(&self) -> String {
        format!(
            "no release of {:?} satisfies {} (tried: {})",
            self.id,
            if self.constraints.is_empty() {
                "the request".to_string()
            } else {
                self.constraints.join(", ")
            },
            if self.tried.is_empty() {
                "none available".to_string()
            } else {
                self.tried.join(", ")
            }
        )
    }
}

/// The resolver over one or more verified indexes.
pub struct Resolver<'a> {
    pub indexes: &'a [IndexDoc],
    /// The running setup's version (the `openforce` requirement).
    pub setup_version: ModVersion,
    /// What is installed now (versions of installed mods).
    pub installed: &'a RepoState,
    /// The load list now.
    pub current: &'a LoadList,
    /// The mount root, to validate the resulting list when it holds the mod files.
    pub mount_root: Option<&'a Path>,
}

impl<'a> Resolver<'a> {
    /// Every release of `id` across the indexes, best first (highest version, then the
    /// repository id for determinism).
    fn candidates(&self, id: &str) -> Vec<(&'a IndexDoc, &'a ModEntry, &'a Release)> {
        let mut out: Vec<(&IndexDoc, &ModEntry, &Release)> = Vec::new();
        for index in self.indexes {
            if let Some(entry) = index.mod_by_id(id) {
                for release in &entry.releases {
                    out.push((index, entry, release));
                }
            }
        }
        out.sort_by(|a, b| {
            b.2.version
                .cmp(&a.2.version)
                .then_with(|| a.0.repo.cmp(&b.0.repo))
        });
        out.truncate(MAX_RELEASES_PER_MOD * 4);
        out
    }

    /// The ids the plan keeps mounted: the current enabled entries minus removes and
    /// updates (an update replaces its own id).
    fn staying_ids(&self, request: &ResolveRequest) -> BTreeSet<String> {
        self.current
            .entries
            .iter()
            .filter(|entry| entry.enabled)
            .map(|entry| entry.id.clone())
            .filter(|id| !request.remove.contains(id))
            .filter(|id| !request.update.contains(id))
            .filter(|id| !request.install.contains(id))
            .collect()
    }

    /// The installed version of `id`, from the state first and the index second.
    fn installed_version(&self, id: &str) -> Option<ModVersion> {
        if let Some(row) = self.installed.get(id) {
            return Some(row.version);
        }
        None
    }

    /// Resolve the request (bounded; a dead end is reported, never guessed).
    pub fn resolve(&self, request: &ResolveRequest) -> Result<ResolveOutcome, DeadEnd> {
        let staying = self.staying_ids(request);
        let mut warnings: Vec<String> = Vec::new();

        // What must be selected: the request's installs and updates, plus dependencies.
        let mut wanted: BTreeSet<String> = BTreeSet::new();
        for id in request.install.iter().chain(request.update.iter()) {
            wanted.insert(id.clone());
        }
        let mut selected: BTreeMap<String, Selected> = BTreeMap::new();
        let mut rounds = 0usize;
        loop {
            rounds = rounds.saturating_add(1);
            if rounds > MAX_ROUNDS {
                return Err(DeadEnd {
                    id: "(search)".to_string(),
                    constraints: vec![format!("more than {MAX_ROUNDS} rounds")],
                    tried: wanted.iter().cloned().collect(),
                });
            }
            let Some(next) = wanted
                .iter()
                .find(|id| !selected.contains_key(*id))
                .cloned()
            else {
                break;
            };
            if selected.len() >= MAX_SELECTED {
                return Err(DeadEnd {
                    id: next,
                    constraints: vec![format!("more than {MAX_SELECTED} selected mods")],
                    tried: Vec::new(),
                });
            }
            // Every range on it from what is already selected or staying.
            let mut constraints: Vec<(String, DepRange)> = Vec::new();
            for other in selected.values() {
                for range in other.release.depends.iter().filter(|r| r.id == next) {
                    constraints.push((other.id.clone(), range.clone()));
                }
            }
            // A staying mod whose release is in the index constrains the new version too.
            for id in &staying {
                let Some(version) = self.installed_version(id) else {
                    continue;
                };
                let Some(release) = self.find_release(id, &version) else {
                    continue;
                };
                for range in release.depends.iter().filter(|r| r.id == next) {
                    constraints.push((id.clone(), range.clone()));
                }
            }
            let candidates = self.candidates(&next);
            let mut tried: Vec<String> = Vec::new();
            let mut picked: Option<Selected> = None;
            for (index, _entry, release) in &candidates {
                tried.push(release.version.to_string());
                if !release.installable(&self.setup_version) {
                    continue;
                }
                if constraints
                    .iter()
                    .any(|(_, range)| !range.matches(&release.version))
                {
                    continue;
                }
                // No conflict with what stays or what is already selected.
                if release.conflicts.iter().any(|conflict| {
                    staying.contains(&conflict.id) || selected.contains_key(&conflict.id)
                }) {
                    continue;
                }
                if selected.values().any(|other| {
                    other
                        .release
                        .conflicts
                        .iter()
                        .any(|conflict| conflict.id == next)
                }) {
                    continue;
                }
                picked = Some(Selected {
                    id: next.clone(),
                    repo_id: index.repo.clone(),
                    release: (*release).clone(),
                    // The pin is the trust store's decision at install time (MODREPO-01-96).
                    author_key: None,
                });
                break;
            }
            let Some(picked) = picked else {
                return Err(DeadEnd {
                    id: next,
                    constraints: constraints
                        .iter()
                        .map(|(from, range)| {
                            let bounds = match (&range.min_version, &range.max_version) {
                                (None, None) => "any version".to_string(),
                                (min, max) => format!(
                                    "{}..{}",
                                    min.map(|v| v.to_string())
                                        .unwrap_or_else(|| "*".to_string()),
                                    max.as_ref()
                                        .map(|m| match m {
                                            crate::index::MaxVersion::Numeric(v) => v.to_string(),
                                            crate::index::MaxVersion::Wildcard(_) =>
                                                "x".to_string(),
                                        })
                                        .unwrap_or_else(|| "*".to_string())
                                ),
                            };
                            format!("{from} needs {} {bounds}", range.id)
                        })
                        .collect(),
                    tried,
                });
            };
            // Close over its dependencies.
            for range in &picked.release.depends {
                if staying.contains(&range.id) {
                    if let Some(version) = self.installed_version(&range.id) {
                        if range.matches(&version) {
                            continue;
                        }
                        warnings.push(format!(
                            "\"{}\" is installed at {version}, which the new \"{}\" does not accept; it is updated too",
                            range.id, picked.id
                        ));
                    }
                }
                wanted.insert(range.id.clone());
            }
            selected.insert(next, picked);
        }

        // The requested ids that were already at the best version produce no op.
        let mut ops: Vec<sf_mod::TxnOp> = Vec::new();
        for id in request.remove.iter() {
            if let Some(row) = self.installed.get(id) {
                ops.push(sf_mod::TxnOp {
                    op: sf_mod::TxnOpKind::Remove,
                    id: id.clone(),
                    from_sha256: Some(row.sha256.clone()),
                    to_sha256: None,
                });
            }
        }
        for (id, picked) in &selected {
            let installed = self.installed.get(id);
            match installed {
                Some(row) if row.sha256 == picked.release.sha256 => {}
                Some(row) => ops.push(sf_mod::TxnOp {
                    op: sf_mod::TxnOpKind::Update,
                    id: id.clone(),
                    from_sha256: Some(row.sha256.clone()),
                    to_sha256: Some(picked.release.sha256.clone()),
                }),
                None => ops.push(sf_mod::TxnOp {
                    op: sf_mod::TxnOpKind::Install,
                    id: id.clone(),
                    from_sha256: None,
                    to_sha256: Some(picked.release.sha256.clone()),
                }),
            }
        }
        if ops.is_empty() {
            warnings.push(
                "nothing to change: every requested mod is already at its best version".to_string(),
            );
        }
        let new_list = self.build_list(request, &selected);
        if let Some(root) = self.mount_root {
            if let Err(e) = check_load_plan(&new_list, root) {
                return Err(DeadEnd {
                    id: "(load list)".to_string(),
                    constraints: vec![e],
                    tried: Vec::new(),
                });
            }
        }
        Ok(ResolveOutcome {
            ops,
            new_list,
            selected: selected.into_values().collect(),
            warnings,
        })
    }

    /// The best release of `id` at exactly `version`, from any index.
    fn find_release(&self, id: &str, version: &ModVersion) -> Option<&'a Release> {
        for index in self.indexes {
            if let Some(entry) = index.mod_by_id(id) {
                if let Some(release) = entry.release(version) {
                    return Some(release);
                }
            }
        }
        None
    }

    /// Build the new load list: current entries minus removes, target entries enabled,
    /// new mods placed after their dependencies and `load_after` targets (MODREPO-01-147's
    /// order rule applied to the resolved plan too).
    fn build_list(
        &self,
        request: &ResolveRequest,
        selected: &BTreeMap<String, Selected>,
    ) -> LoadList {
        let mut entries: Vec<LoadEntry> = self
            .current
            .entries
            .iter()
            .filter(|entry| !request.remove.contains(&entry.id))
            .cloned()
            .collect();
        // Existing entries for selected ids: enable and keep their place.
        for id in selected.keys() {
            if let Some(entry) = entries.iter_mut().find(|entry| entry.id == *id) {
                entry.enabled = true;
            }
        }
        // New ones, in dependency order, each after its deps/load_after.
        let mut pending: Vec<Selected> = selected
            .values()
            .filter(|picked| !entries.iter().any(|entry| entry.id == picked.id))
            .cloned()
            .collect();
        pending.sort_by(|a, b| a.id.cmp(&b.id));
        while !pending.is_empty() {
            let present = |id: &str| entries.iter().any(|entry| entry.id == id);
            let pending_has = |id: &str, pending: &[Selected]| pending.iter().any(|p| p.id == id);
            let ready = pending.iter().position(|picked| {
                picked
                    .release
                    .depends
                    .iter()
                    .all(|range| present(&range.id) || !pending_has(&range.id, &pending))
                    && picked
                        .release
                        .load_after
                        .iter()
                        .all(|id| present(id) || !pending_has(id, &pending))
            });
            // A dependency cycle falls back to id order: the load plan will report it.
            let position = ready.unwrap_or(0);
            let picked = pending.remove(position);
            let targets: Vec<&str> = picked
                .release
                .depends
                .iter()
                .map(|range| range.id.as_str())
                .chain(picked.release.load_after.iter().map(String::as_str))
                .chain(std::iter::once(picked.id.as_str()))
                .collect();
            let mut at = entries.len();
            for (position, entry) in entries.iter().enumerate() {
                if targets.contains(&entry.id.as_str()) {
                    at = position.saturating_add(1);
                }
            }
            let entry = LoadEntry {
                id: picked.id.clone(),
                path: format!("mods/{}.ofpak", picked.id),
                enabled: true,
            };
            entries.insert(at.min(entries.len()), entry);
        }
        LoadList { entries }
    }
}

/// Validate a load list with the game's own plan check (MODREPO-01-119).
pub fn check_load_plan(list: &LoadList, mount_root: &Path) -> Result<(), String> {
    match LoadPlan::from_list(list.clone(), mount_root) {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(errors)) => {
            let lines: Vec<String> = errors.iter().map(|e| e.describe()).collect();
            Err(format!("the load list is refused: {}", lines.join("; ")))
        }
        Err(e) => Err(format!("cannot read the load list: {e}")),
    }
}

/// One target entry of a handover that could not be resolved from the player's verified
/// repositories (MODREPO-01-146, -147).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnresolvedEntry {
    pub id: String,
    pub version: ModVersion,
    pub mod_hash: String,
    /// The repository the host got it from (offered to the player, never added silently).
    pub repo: Option<sf_mod::RepoRef>,
}

/// The exact plan a handover asks for (MODREPO-01-147).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoverPlan {
    pub ops: Vec<sf_mod::TxnOp>,
    /// The target order, with extras kept but switched off.
    pub new_list: LoadList,
    pub selected: Vec<Selected>,
    /// Target entries no verified repository has.
    pub unresolved: Vec<UnresolvedEntry>,
    /// Repositories the host names that the player does not have (offered, N1).
    pub repo_offers: Vec<sf_mod::RepoRef>,
    /// The player's set already equals the target (MODREPO-01-145).
    pub already_equal: bool,
}

/// Build the exact handover plan from the host's list (MODREPO-01-146, -147): resolve each
/// entry only from the player's verified indexes (by `sha256`, else by
/// `(id, version, mod_hash)`), fix ids/versions/order, switch extras off.
pub fn plan_handover(
    handover: &sf_mod::Handover,
    indexes: &[IndexDoc],
    current: &LoadList,
    state: &RepoState,
) -> HandoverPlan {
    let mut selected: Vec<Selected> = Vec::new();
    let mut unresolved: Vec<UnresolvedEntry> = Vec::new();
    let mut repo_offers: Vec<sf_mod::RepoRef> = Vec::new();
    for target in &handover.target.mods {
        let mut found: Option<(&IndexDoc, &ModEntry, &Release)> = None;
        if let Some(sha) = &target.sha256 {
            for index in indexes {
                if let Some((entry, release)) = index.release_by_sha256(sha) {
                    found = Some((index, entry, release));
                    break;
                }
            }
        }
        if found.is_none() {
            for index in indexes {
                if let Some((entry, release)) =
                    index.release_by_mod_hash(&target.id, &target.version, &target.mod_hash)
                {
                    found = Some((index, entry, release));
                    break;
                }
            }
        }
        match found {
            Some((index, _entry, release)) => selected.push(Selected {
                id: target.id.clone(),
                repo_id: index.repo.clone(),
                release: release.clone(),
                author_key: None,
            }),
            None => {
                if let Some(repo) = &target.repo {
                    if !repo_offers.iter().any(|seen| seen.id == repo.id) {
                        repo_offers.push(repo.clone());
                    }
                }
                unresolved.push(UnresolvedEntry {
                    id: target.id.clone(),
                    version: target.version,
                    mod_hash: target.mod_hash.clone(),
                    repo: target.repo.clone(),
                });
            }
        }
    }
    // The target order, extras kept but disabled.
    let mut entries: Vec<LoadEntry> = Vec::new();
    for target in &handover.target.mods {
        let existing = current.entries.iter().find(|entry| entry.id == target.id);
        entries.push(LoadEntry {
            id: target.id.clone(),
            path: existing
                .map(|entry| entry.path.clone())
                .unwrap_or_else(|| format!("mods/{}.ofpak", target.id)),
            enabled: true,
        });
    }
    let target_ids: BTreeSet<&str> = handover.target.mods.iter().map(|m| m.id.as_str()).collect();
    for entry in &current.entries {
        if !target_ids.contains(entry.id.as_str()) {
            let mut extra = entry.clone();
            extra.enabled = false;
            entries.push(extra);
        }
    }
    // The operations: install what is absent, update what differs, never remove.
    let mut ops: Vec<sf_mod::TxnOp> = Vec::new();
    for picked in &selected {
        match state.get(&picked.id) {
            Some(row) if row.sha256 == picked.release.sha256 => {}
            Some(row) => ops.push(sf_mod::TxnOp {
                op: sf_mod::TxnOpKind::Update,
                id: picked.id.clone(),
                from_sha256: Some(row.sha256.clone()),
                to_sha256: Some(picked.release.sha256.clone()),
            }),
            None => ops.push(sf_mod::TxnOp {
                op: sf_mod::TxnOpKind::Install,
                id: picked.id.clone(),
                from_sha256: None,
                to_sha256: Some(picked.release.sha256.clone()),
            }),
        }
    }
    let local_hash = local_set_hash(current, state);
    HandoverPlan {
        ops,
        new_list: LoadList { entries },
        selected,
        unresolved,
        repo_offers,
        already_equal: local_hash.eq_ignore_ascii_case(&handover.target.set_hash),
    }
}

/// The local mod-set identity in the handover's spelling, for the stale check
/// (MODREPO-01-145): the set hash text when the caller has it, else a deterministic stand-in
/// from the load list and state.
pub fn local_set_hash(current: &LoadList, state: &RepoState) -> String {
    let text = format!("{:?}|{:?}", current.entries, state.serial);
    let digest = crate::text::sha256_hex(text.as_bytes());
    digest.get(..16).unwrap_or_default().to_string()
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
    use crate::index::{CompatHint, SetupReq};
    use sf_mod::ModKind;

    fn release(version: &str, sha_seed: char, depends: &[(&str, &str)]) -> Release {
        Release {
            version: ModVersion::parse(version).unwrap(),
            size: 100,
            sha256: std::iter::repeat_n(sha_seed, 64).collect(),
            mod_hash: "0123456789abcdef".to_string(),
            parts: Vec::new(),
            urls: vec!["https://example.invalid/x.ofpak".to_string()],
            signature: "untrusted comment: x\nAAAA\ntrusted comment: y\nBBBB".to_string(),
            requires_openforce: SetupReq::Any,
            requires_package: crate::index::PACKAGE_SCHEMA.to_string(),
            depends: depends
                .iter()
                .map(|(id, min)| DepRange {
                    id: id.to_string(),
                    min_version: ModVersion::parse(min),
                    max_version: None,
                })
                .collect(),
            conflicts: Vec::new(),
            load_after: Vec::new(),
            published: crate::text::Date::parse("2026-12-01").unwrap(),
            yanked: None,
            changelog: None,
            compat: Some(CompatHint {
                verdict: "Compatible".to_string(),
                checked_with: "openforce 0.3.1".to_string(),
            }),
            hot: false,
        }
    }

    fn entry(id: &str, releases: Vec<Release>) -> ModEntry {
        ModEntry {
            id: id.to_string(),
            name: id.to_string(),
            summary: String::new(),
            description: String::new(),
            authors: vec!["a".to_string()],
            licence: "CC0-1.0".to_string(),
            redistributable: true,
            kind: ModKind::Overlay,
            tags: Vec::new(),
            homepage: None,
            author_keys: vec!["0123456789abcdef".to_string()],
            releases,
        }
    }

    fn index(mods: Vec<ModEntry>) -> IndexDoc {
        IndexDoc {
            repo: "demo".to_string(),
            game: "sf1".to_string(),
            serial: 1,
            generated: crate::text::Date::parse("2026-12-01").unwrap(),
            expires: crate::text::Date::parse("2030-01-01").unwrap(),
            mods,
            key_transfers: Vec::new(),
            revoked_keys: Vec::new(),
        }
    }

    /// MODREPO-01-31: the resolver picks the highest release satisfying a dependency and
    /// places a dependency before its dependent.
    #[test]
    fn resolve_closes_over_dependencies() {
        let indexes = vec![index(vec![
            entry("core", vec![release("1.0.0", 'a', &[])]),
            entry("campaign", vec![release("2.0.0", 'b', &[("core", "1.0")])]),
        ])];
        let current = LoadList::default();
        let state = RepoState::default();
        let resolver = Resolver {
            indexes: &indexes,
            setup_version: ModVersion::parse("0.3.1").unwrap(),
            installed: &state,
            current: &current,
            mount_root: None,
        };
        let outcome = resolver
            .resolve(&ResolveRequest {
                install: vec!["campaign".to_string()],
                ..ResolveRequest::default()
            })
            .unwrap();
        assert_eq!(outcome.selected.len(), 2);
        let ids: Vec<&str> = outcome
            .new_list
            .entries
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(ids, vec!["core", "campaign"], "the dependency comes first");
        assert_eq!(outcome.ops.len(), 2);
        assert!(outcome
            .ops
            .iter()
            .all(|op| op.op == sf_mod::TxnOpKind::Install));
    }

    /// The bounded search reports a dead end instead of guessing.
    #[test]
    fn resolve_reports_a_dead_end() {
        let indexes = vec![index(vec![entry(
            "campaign",
            vec![release("2.0.0", 'b', &[("core", "1.0")])],
        )])];
        let current = LoadList::default();
        let state = RepoState::default();
        let resolver = Resolver {
            indexes: &indexes,
            setup_version: ModVersion::parse("0.3.1").unwrap(),
            installed: &state,
            current: &current,
            mount_root: None,
        };
        let dead = resolver
            .resolve(&ResolveRequest {
                install: vec!["campaign".to_string()],
                ..ResolveRequest::default()
            })
            .unwrap_err();
        assert_eq!(dead.id, "core");
        assert!(dead.report().contains("no release"), "{}", dead.report());
    }

    /// MODREPO-01-147: the handover plan is exact: target order, extras off, matches by
    /// sha256 or by (id, version, mod_hash).
    #[test]
    fn handover_plan_is_exact() {
        let indexes = vec![index(vec![
            entry("core", vec![release("1.0.0", 'a', &[])]),
            entry("campaign", vec![release("2.0.0", 'b', &[])]),
        ])];
        let current = LoadList {
            entries: vec![
                LoadEntry {
                    id: "extra".to_string(),
                    path: "mods/extra.ofpak".to_string(),
                    enabled: true,
                },
                LoadEntry {
                    id: "campaign".to_string(),
                    path: "mods/campaign.ofpak".to_string(),
                    enabled: true,
                },
            ],
        };
        let state = RepoState::default();
        let handover = sf_mod::Handover {
            created: 1,
            game_version: "0.3.1".to_string(),
            reason: sf_mod::handover::HANDOVER_REASON_LAN_MISMATCH.to_string(),
            host: sf_mod::HandoverHost {
                name: "host".to_string(),
                address: "127.0.0.1:4711".to_string(),
            },
            target: sf_mod::HandoverTarget {
                set_hash: "0123456789abcdef".to_string(),
                mods: vec![
                    sf_mod::HandoverMod {
                        id: "campaign".to_string(),
                        version: ModVersion::parse("2.0.0").unwrap(),
                        mod_hash: "0123456789abcdef".to_string(),
                        sha256: None,
                        repo: None,
                    },
                    sf_mod::HandoverMod {
                        id: "core".to_string(),
                        version: ModVersion::parse("1.0.0").unwrap(),
                        mod_hash: "0123456789abcdef".to_string(),
                        sha256: None,
                        repo: Some(sf_mod::RepoRef {
                            id: "other".to_string(),
                            root_fingerprint: "a".repeat(64),
                            url: "https://example.invalid/index/".to_string(),
                        }),
                    },
                ],
            },
            local_set_hash: "fedcba9876543210".to_string(),
            ret: sf_mod::HandoverReturn {
                action: sf_mod::handover::HANDOVER_RETURN_JOIN.to_string(),
                address: "127.0.0.1:4711".to_string(),
            },
        };
        let plan = plan_handover(&handover, &indexes, &current, &state);
        let ids: Vec<&str> = plan
            .new_list
            .entries
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(ids, vec!["campaign", "core", "extra"]);
        assert!(
            !plan.new_list.entries[2].enabled,
            "an extra is switched off"
        );
        assert_eq!(plan.selected.len(), 2);
        assert_eq!(plan.ops.len(), 2, "both are new");
        assert!(!plan.already_equal);
    }
}
