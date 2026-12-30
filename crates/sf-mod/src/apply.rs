// SPDX-License-Identifier: GPL-3.0-or-later
//! When a prepared mod change takes effect (D5, "immediately where possible"), and the
//! marker that carries it to the game: the hot classification and `pending-apply.json`
//! (MODREPO-01-89, -120..-137). **Ours** (`docs/spec/MOD-REPO.md` section 6.4): the
//! original game has neither.
//!
//! # The apply marker (MODREPO-01-89)
//!
//! `.repo/pending-apply.json` (`openforce.modpending.v1`) is written atomically by the
//! setup after a prepared (not yet applied) transaction. `restart: true` asks the game to
//! quit at the main menu for a restart (MODREPO-01-123). The game polls the file;
//! [`PendingApply::read_for_poll`] is that poll's reader: a missing or malformed file is
//! ignored (logged by the caller) and never crashes either program. After a successful
//! apply the file is deleted.
//!
//! # The hot classification (MODREPO-01-125..-137)
//!
//! [`classify`] is the **single** function that decides whether a change is hot, called by
//! the setup before applying and by the game before mounting with the same inputs, so the
//! two always agree (MODREPO-01-125). A change is hot only when **all** hold:
//!
//! * it **adds** mod ids that are not currently mounted — no update, no removal, no
//!   reorder (MODREPO-01-126, -137);
//! * every added mod's kind is `campaign` or a map pack (MODREPO-01-127);
//! * no file sits under an excluded prefix or name (MODREPO-01-128: `data/`, `ai/`,
//!   `textures*`, `models_hd/`, `audio/`, `sound/`, `videos/`, `figure_template/`,
//!   `mesh/`, `animation/`, `skinning/`, `object/`, `ui/`, `pak/`, `mod/`, a
//!   `tuning.conf` at any depth, `sfsf/screens.json`, or a `script/` outside the mod's
//!   own `map/<folder>/` tree);
//! * no path the added mod carries is served by the base or a mounted mod, nor by another
//!   added mod (MODREPO-01-129);
//! * every declared dependency is already mounted (MODREPO-01-130);
//! * no LAN lobby or session is active (MODREPO-01-131).
//!
//! The index's `hot` boolean is a hint shown in details and is **never an input** here
//! (MODREPO-01-132); that is why [`HotCandidate`] has no field for it. Otherwise the
//! change is a restart change.

use crate::manifest::{is_plain_id, ModKind, ModVersion};
use crate::repo_state::{json_depth_ok, parse_version, read_bounded, repo_dir, MAX_JSON_DEPTH};
use crate::txn::{write_bytes_atomic, TxnOp, TxnOpKind};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Whether a mod changes what the game does (owner decision 2026-12-20, MODREPO-01-160): a
/// mod counts towards the LAN mod-set identity and the `ModList` when it contains scripts
/// (`script/` or any `.lua`), or changes game data (`data/` records and `GameData.cff` layers,
/// `tuning.conf`, `sfsf/` rule and data files, `ai/` profiles, `map/` maps, `campaign.json`,
/// `mod/` configuration, a `.cff` or `.des` file), or its kind is a campaign or an overhaul
/// (both define the game content by definition). Pure visual/audio mods — `textures*`,
/// meshes/animations, `models_hd/`, sound/music/speech, UI art (`ui/`, fonts), videos — are
/// left out, so players may differ in them freely. One pure function, used by the game's
/// `Identity.mods`, its `ModList` and the setup with the same result.
pub fn changes_gameplay(kind: ModKind, files: &[String]) -> bool {
    if matches!(kind, ModKind::Campaign | ModKind::Overhaul) {
        return true;
    }
    files.iter().any(|file| path_changes_gameplay(file))
}

/// Whether one carried path is gameplay content; pure and table-tested via [`changes_gameplay`].
/// Public so the gameplay identity of a mod ([`crate::ModSet::gameplay_hash`]) uses exactly the
/// same file set as the classification: one rule, not two.
pub fn path_changes_gameplay(path: &str) -> bool {
    let p = normalize_path(path);
    if p.starts_with("script/")
        || p.ends_with(".lua")
        || p.starts_with("data/")
        || p.starts_with("ai/")
        || p.starts_with("sfsf/")
        || p.starts_with("map/")
        || p.starts_with("mod/")
    {
        return true;
    }
    let name = p.rsplit('/').next().unwrap_or(p.as_str());
    matches!(
        name,
        "tuning.conf" | "campaign.json" | "gamedata.cff" | "jobdata.des"
    ) || name.ends_with(".cff")
        || name.ends_with(".des")
}

/// The pending-apply file's name inside `.repo/`.
pub const PENDING_NAME: &str = "pending-apply.json";
/// The pending-apply document's format string (MODREPO-01-89).
pub const PENDING_FORMAT: &str = "openforce.modpending.v1";
/// The largest `pending-apply.json` (64 KiB, MODREPO-01-89).
pub const PENDING_MAX_BYTES: u64 = 64 * 1024;
/// The most actions one pending-apply may list.
pub const MAX_PENDING_ACTIONS: usize = 256;

/// One action a prepared transaction will take (MODREPO-01-89).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingAction {
    pub id: String,
    pub op: TxnOpKind,
    /// The version being installed, when the action installs one.
    pub version: Option<ModVersion>,
    /// The local classification of this action (MODREPO-01-78's `hot`).
    pub hot: bool,
}

/// The apply marker (MODREPO-01-89).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingApply {
    /// Unix seconds when the transaction was prepared.
    pub created: u64,
    /// `true` asks the game to quit at the main menu for a restart (MODREPO-01-123).
    pub restart: bool,
    /// The prepared actions, in plan order.
    pub actions: Vec<PendingAction>,
    /// The `state.json` serial the apply will land on (MODREPO-01-89).
    pub serial_after: u64,
}

impl PendingApply {
    /// `pending-apply.json`'s path under a mount root.
    pub fn path_for(root: &Path) -> PathBuf {
        repo_dir(root).join(PENDING_NAME)
    }

    /// Read the marker under `root`: `Ok(None)` when there is none, `Err` for a malformed
    /// or oversized one (the poller treats both as "nothing to apply").
    pub fn load(root: &Path) -> Result<Option<PendingApply>, String> {
        let path = Self::path_for(root);
        match read_bounded(&path, PENDING_MAX_BYTES)? {
            None => Ok(None),
            Some(bytes) => Self::parse(&bytes)
                .map(Some)
                .map_err(|e| format!("{}: {e}", path.display())),
        }
    }

    /// The game's poll (MODREPO-01-89): the marker, or `None` for a missing **or**
    /// malformed file. Never fails and never panics on input.
    pub fn read_for_poll(root: &Path) -> Option<PendingApply> {
        Self::load(root).ok().flatten()
    }

    /// Parse a pending-apply image (bounded; MODREPO-01-89, -159).
    pub fn parse(bytes: &[u8]) -> Result<PendingApply, String> {
        if bytes.len() as u64 > PENDING_MAX_BYTES {
            return Err(format!(
                "the pending-apply is {} bytes; the maximum is {PENDING_MAX_BYTES} \
                 (MODREPO-01-89)",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        if !json_depth_ok(&value, MAX_JSON_DEPTH) {
            return Err("the pending-apply nests deeper than 32 (MODREPO-01-44)".to_string());
        }
        let object = value
            .as_object()
            .ok_or_else(|| "the pending-apply must be a single JSON object".to_string())?;
        let format = object
            .get("format")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "the pending-apply has no \"format\" string".to_string())?;
        if format != PENDING_FORMAT {
            return Err(format!(
                "the pending-apply format is {format:?}; this build reads {PENDING_FORMAT:?} \
                 (MODREPO-01-03)"
            ));
        }
        let created = object
            .get("created")
            .and_then(serde_json::Value::as_u64)
            .filter(|c| *c >= 1)
            .ok_or_else(|| {
                "the pending-apply \"created\" is not a bounded unix time".to_string()
            })?;
        let restart = match object.get("restart") {
            None | Some(serde_json::Value::Null) => false,
            Some(serde_json::Value::Bool(b)) => *b,
            Some(other) => {
                return Err(format!(
                    "the pending-apply \"restart\" must be a boolean, got {other}"
                ))
            }
        };
        let serial_after = object
            .get("serial_after")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                "the pending-apply \"serial_after\" is not a whole number".to_string()
            })?;
        let action_values = object
            .get("actions")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| "the pending-apply has no \"actions\" array".to_string())?;
        if action_values.len() > MAX_PENDING_ACTIONS {
            return Err(format!(
                "the pending-apply lists {} actions; the maximum is {MAX_PENDING_ACTIONS}",
                action_values.len()
            ));
        }
        let mut actions: Vec<PendingAction> = Vec::with_capacity(action_values.len());
        for (index, entry) in action_values.iter().enumerate() {
            actions.push(parse_action(entry, index)?);
        }
        Ok(PendingApply {
            created,
            restart,
            actions,
            serial_after,
        })
    }

    /// Whether this struct is a document [`PendingApply::parse`] would accept (checked by
    /// round-tripping, so writer and reader cannot disagree).
    pub fn validate(&self) -> Result<(), String> {
        Self::parse(self.to_json().as_bytes()).map(|_| ())
    }

    /// The marker as `pending-apply.json` text.
    pub fn to_json(&self) -> String {
        let actions: Vec<serde_json::Value> = self
            .actions
            .iter()
            .map(|a| {
                serde_json::json!({
                    "id": a.id,
                    "op": a.op.as_str(),
                    "version": a.version.map(|v| v.to_string()),
                    "hot": a.hot,
                })
            })
            .collect();
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "format": PENDING_FORMAT,
            "created": self.created,
            "restart": self.restart,
            "actions": actions,
            "serial_after": self.serial_after,
        }))
        .unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }

    /// Write the marker under `root`, atomically (MODREPO-01-89). An invalid marker is
    /// refused before anything is written.
    pub fn write_atomic(root: &Path, pending: &PendingApply) -> Result<PathBuf, String> {
        pending.validate()?;
        let path = Self::path_for(root);
        write_bytes_atomic(&path, pending.to_json().as_bytes())?;
        Ok(path)
    }

    /// Delete the marker under `root` (after a successful apply, MODREPO-01-89). An
    /// absent file is success.
    pub fn delete(root: &Path) -> Result<(), String> {
        match std::fs::remove_file(Self::path_for(root)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!(
                "cannot delete {}: {e}",
                Self::path_for(root).display()
            )),
        }
    }
}

fn parse_action(value: &serde_json::Value, index: usize) -> Result<PendingAction, String> {
    let bad = |why: &str| format!("actions[{index}]: {why}");
    let object = value
        .as_object()
        .ok_or_else(|| bad(&format!("must be an object, got {value}")))?;
    let id = object
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    if !is_plain_id(&id) || id.starts_with('.') {
        return Err(bad(&format!("\"id\" {id:?} is not a plain id")));
    }
    let op_word = object
        .get("op")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| bad("has no \"op\" string"))?;
    let op = TxnOpKind::parse(op_word).ok_or_else(|| {
        bad(&format!(
            "\"op\" {op_word:?} is outside install|update|remove"
        ))
    })?;
    let version = match object.get("version") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => Some(
            parse_version(s).ok_or_else(|| bad(&format!("\"version\" {s:?} does not parse")))?,
        ),
        Some(other) => return Err(bad(&format!("\"version\" must be a string, got {other}"))),
    };
    let hot = match object.get("hot") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(other) => return Err(bad(&format!("\"hot\" must be a boolean, got {other}"))),
    };
    Ok(PendingAction {
        id,
        op,
        version,
        hot,
    })
}

/// One mod a hot classification is asked about: its manifest facts and its file list
/// (`/` separators, as [`crate::ModFiles::all_files`] gives them). The index's `hot`
/// hint is deliberately not a field (MODREPO-01-132).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotCandidate {
    pub id: String,
    pub kind: ModKind,
    /// Every file the mod carries, relative paths with `/` separators.
    pub files: Vec<String>,
    /// The ids its manifest declares in `depends`.
    pub depends: Vec<String>,
}

/// The running game's facts a classification needs, supplied identically by the setup
/// and the game (MODREPO-01-125).
#[derive(Clone, Debug, Default)]
pub struct HotContext {
    /// Ids mounted and enabled in the running set.
    pub mounted_ids: Vec<String>,
    /// Paths the base or a mounted mod already serves (any case; compared lower-cased).
    pub existing_paths: Vec<String>,
    /// A LAN lobby or a game session is active (MODREPO-01-131).
    pub lan_active: bool,
}

/// The classification's answer: hot, or a restart change with the rule that decided it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotVerdict {
    Hot,
    /// Not hot; the string names the MODREPO rule and the offending fact.
    Restart(String),
}

impl HotVerdict {
    /// Whether the change may apply in the running game.
    pub fn is_hot(&self) -> bool {
        matches!(self, HotVerdict::Hot)
    }

    /// Why this is a restart change (`None` when it is hot).
    pub fn reason(&self) -> Option<&str> {
        match self {
            HotVerdict::Hot => None,
            HotVerdict::Restart(reason) => Some(reason),
        }
    }
}

/// The path prefixes of MODREPO-01-128. `textures` has no trailing slash on purpose:
/// it catches `textures/`, `textures_hd/` and their kin alike.
const EXCLUDED_PREFIXES: [&str; 15] = [
    "data/",
    "ai/",
    "textures",
    "models_hd/",
    "audio/",
    "sound/",
    "videos/",
    "figure_template/",
    "mesh/",
    "animation/",
    "skinning/",
    "object/",
    "ui/",
    "pak/",
    "mod/",
];

/// Normalize a carried path for the classification: `/` separators, lower case, no
/// leading `./`.
fn normalize_path(path: &str) -> String {
    let lowered = path.replace('\\', "/").to_lowercase();
    lowered.trim_start_matches("./").to_string()
}

/// Whether a normalized path is excluded by MODREPO-01-128, and the fact that excludes
/// it (for the restart reason).
fn excluded_by(path: &str) -> Option<String> {
    for prefix in EXCLUDED_PREFIXES {
        if path.starts_with(prefix) {
            return Some(format!("{path:?} is under \"{prefix}\""));
        }
    }
    if path == "sfsf/screens.json" {
        return Some(format!("{path:?} is sfsf/screens.json"));
    }
    let segments: Vec<&str> = path.split('/').collect();
    if segments.contains(&"tuning.conf") {
        return Some(format!("{path:?} is a tuning.conf"));
    }
    // Directories of the path (every segment but the file name): a `script` folder is
    // only allowed inside the mod's own `map/<folder>/` tree.
    let dirs = segments
        .get(..segments.len().saturating_sub(1))
        .unwrap_or(&[]);
    if let Some(at) = dirs.iter().position(|s| *s == "script") {
        let in_own_map = at >= 2 && segments.first() == Some(&"map");
        if !in_own_map {
            return Some(format!(
                "{path:?} is under script/ outside its own map/<folder>/ tree"
            ));
        }
    }
    None
}

/// Classify a prepared change (MODREPO-01-125..-132). `plan` is the transaction's
/// operations; `added` describes every mod an install operation installs. The setup and
/// the game call this with the same inputs and so always agree.
pub fn classify(plan: &[TxnOp], added: &[HotCandidate], context: &HotContext) -> HotVerdict {
    let restart = |reason: String| HotVerdict::Restart(reason);

    // MODREPO-01-131: no LAN lobby or session. (Checked first: with one active nothing
    // else is even considered.)
    if context.lan_active {
        return restart("MODREPO-01-131: a LAN lobby or game session is active".to_string());
    }
    // MODREPO-01-126: adds only — every operation installs a not-yet-mounted id, once.
    if plan.is_empty() {
        return restart("MODREPO-01-126: the plan adds nothing".to_string());
    }
    let mounted: BTreeSet<&str> = context.mounted_ids.iter().map(String::as_str).collect();
    let mut planned: BTreeSet<&str> = BTreeSet::new();
    for op in plan {
        if op.op != TxnOpKind::Install {
            return restart(format!(
                "MODREPO-01-126: \"{}\" is an {} and this is an update, removal or reorder, \
                 not an addition",
                op.id,
                op.op.as_str()
            ));
        }
        if mounted.contains(op.id.as_str()) {
            return restart(format!("MODREPO-01-126: \"{}\" is already mounted", op.id));
        }
        if !planned.insert(op.id.as_str()) {
            return restart(format!("MODREPO-01-126: \"{}\" is added twice", op.id));
        }
    }
    // The candidates must be exactly the plan's installs.
    let mut described: BTreeSet<&str> = BTreeSet::new();
    for candidate in added {
        if !planned.contains(candidate.id.as_str()) {
            return restart(format!(
                "MODREPO-01-126: \"{}\" is described but not in the plan",
                candidate.id
            ));
        }
        if !described.insert(candidate.id.as_str()) {
            return restart(format!(
                "MODREPO-01-126: \"{}\" is described twice",
                candidate.id
            ));
        }
    }
    for id in &planned {
        if !described.contains(id) {
            return restart(format!(
                "MODREPO-01-126: \"{id}\" is in the plan but not described"
            ));
        }
    }

    let existing: BTreeSet<String> = context
        .existing_paths
        .iter()
        .map(|p| normalize_path(p))
        .collect();
    let mut carried: BTreeSet<String> = BTreeSet::new();

    for candidate in added {
        if !is_plain_id(&candidate.id) || candidate.id.starts_with('.') {
            return restart(format!(
                "MODREPO-01-126: \"{}\" is not a plain mod id",
                candidate.id
            ));
        }
        let files: Vec<String> = candidate.files.iter().map(|f| normalize_path(f)).collect();
        // MODREPO-01-127: kind — a campaign carries `sfsf/campaigns/*.json` or
        // `campaign.json`; a pack is a map pack when it carries maps under `map/`.
        let kind_ok = match candidate.kind {
            ModKind::Campaign => files.iter().any(|f| {
                f == "campaign.json" || (f.starts_with("sfsf/campaigns/") && f.ends_with(".json"))
            }),
            ModKind::Pack => files.iter().any(|f| f.starts_with("map/")),
            ModKind::Mod | ModKind::Overlay | ModKind::Overhaul => false,
        };
        if !kind_ok {
            return restart(format!(
                "MODREPO-01-127: \"{}\" is a {} carrying no campaign or map files; only a \
                 campaign or a map pack can be hot",
                candidate.id,
                candidate.kind.as_str()
            ));
        }
        if files.is_empty() {
            return restart(format!(
                "MODREPO-01-127: \"{}\" carries no files at all",
                candidate.id
            ));
        }
        for file in &files {
            if file.is_empty() || file.split('/').any(|s| s.is_empty() || s == "..") {
                return restart(format!(
                    "MODREPO-01-128: \"{}\" carries the unusable path {file:?}",
                    candidate.id
                ));
            }
            // MODREPO-01-128: excluded paths and files.
            if let Some(why) = excluded_by(file) {
                return restart(format!(
                    "MODREPO-01-128: \"{}\" is not hot: {why}",
                    candidate.id
                ));
            }
            // MODREPO-01-129: no shadowing of the base, a mounted mod, or a fellow add.
            if existing.contains(file) {
                return restart(format!(
                    "MODREPO-01-129: \"{}\" carries {file:?}, which the base or a mounted \
                     mod already serves",
                    candidate.id
                ));
            }
            if !carried.insert(file.clone()) {
                return restart(format!(
                    "MODREPO-01-129: \"{}\" carries {file:?}, which another added mod also \
                     carries",
                    candidate.id
                ));
            }
        }
        // MODREPO-01-130: dependencies already mounted.
        for dep in &candidate.depends {
            if !mounted.contains(dep.as_str()) {
                return restart(format!(
                    "MODREPO-01-130: \"{}\" depends on \"{dep}\", which is not mounted",
                    candidate.id
                ));
            }
        }
    }
    HotVerdict::Hot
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

    fn candidate(id: &str, kind: ModKind, files: &[&str]) -> HotCandidate {
        HotCandidate {
            id: id.to_string(),
            kind,
            files: files.iter().map(|f| f.to_string()).collect(),
            depends: Vec::new(),
        }
    }

    fn install(id: &str) -> TxnOp {
        TxnOp {
            op: TxnOpKind::Install,
            id: id.to_string(),
            from_sha256: None,
            to_sha256: Some("0".repeat(64)),
        }
    }

    fn context() -> HotContext {
        HotContext {
            mounted_ids: vec!["core_lib".to_string()],
            existing_paths: vec!["map/lanfreegame/base.map".to_string()],
            lan_active: false,
        }
    }

    /// The hot table (MODREPO-01-125..-132): one hot case, then each exclusion rule its
    /// own case. Every non-hot case names the rule that decided it.
    #[test]
    fn hot_classification_table_each_exclusion_rule() {
        let campaign_files: &[&str] = &[
            "sfmod.json",
            "campaign.json",
            "sfsf/campaigns/demo.json",
            "map/demo/start.map",
            "map/demo/script/local.lua",
        ];
        let hot = classify(
            &[install("demo")],
            &[candidate("demo", ModKind::Campaign, campaign_files)],
            &context(),
        );
        assert_eq!(hot, HotVerdict::Hot, "{hot:?}");

        let cases: Vec<(Vec<TxnOp>, Vec<HotCandidate>, HotContext, &str)> = vec![
            // MODREPO-01-126: an update is never an addition.
            (
                vec![TxnOp {
                    op: TxnOpKind::Update,
                    id: "demo".into(),
                    from_sha256: Some("0".repeat(64)),
                    to_sha256: Some("1".repeat(64)),
                }],
                vec![candidate("demo", ModKind::Campaign, campaign_files)],
                context(),
                "MODREPO-01-126",
            ),
            // MODREPO-01-126: already mounted.
            (
                vec![install("core_lib")],
                vec![candidate("core_lib", ModKind::Campaign, campaign_files)],
                context(),
                "MODREPO-01-126",
            ),
            // MODREPO-01-127: a plain mod kind.
            (
                vec![install("demo")],
                vec![candidate("demo", ModKind::Mod, campaign_files)],
                context(),
                "MODREPO-01-127",
            ),
            // MODREPO-01-127: a pack with no maps.
            (
                vec![install("demo")],
                vec![candidate(
                    "demo",
                    ModKind::Pack,
                    &["sfmod.json", "readme.txt"],
                )],
                context(),
                "MODREPO-01-127",
            ),
            // MODREPO-01-128: data/.
            (
                vec![install("demo")],
                vec![candidate(
                    "demo",
                    ModKind::Campaign,
                    &["campaign.json", "data/2002.json"],
                )],
                context(),
                "MODREPO-01-128",
            ),
            // MODREPO-01-128: tuning.conf at depth.
            (
                vec![install("demo")],
                vec![candidate(
                    "demo",
                    ModKind::Campaign,
                    &["campaign.json", "deep/tuning.conf"],
                )],
                context(),
                "MODREPO-01-128",
            ),
            // MODREPO-01-128: sfsf/screens.json (the loading screen reads it at a map load).
            (
                vec![install("demo")],
                vec![candidate(
                    "demo",
                    ModKind::Campaign,
                    &["campaign.json", "sfsf/screens.json"],
                )],
                context(),
                "MODREPO-01-128",
            ),
            // MODREPO-01-128: a top-level script/.
            (
                vec![install("demo")],
                vec![candidate(
                    "demo",
                    ModKind::Campaign,
                    &["campaign.json", "script/mod/init.lua"],
                )],
                context(),
                "MODREPO-01-128",
            ),
            // MODREPO-01-128: textures_hd.
            (
                vec![install("demo")],
                vec![candidate(
                    "demo",
                    ModKind::Pack,
                    &["map/demo/x.map", "textures_hd/hero.ktx2"],
                )],
                context(),
                "MODREPO-01-128",
            ),
            // MODREPO-01-129: shadowing a base path (case-insensitive).
            (
                vec![install("demo")],
                vec![candidate(
                    "demo",
                    ModKind::Pack,
                    &["map/demo/x.map", "MAP/LanFreeGame/Base.map"],
                )],
                context(),
                "MODREPO-01-129",
            ),
            // MODREPO-01-130: a dependency that is not mounted.
            (
                vec![install("demo")],
                vec![HotCandidate {
                    depends: vec!["absent_lib".to_string()],
                    ..candidate("demo", ModKind::Campaign, campaign_files)
                }],
                context(),
                "MODREPO-01-130",
            ),
            // MODREPO-01-131: a LAN lobby is active.
            (
                vec![install("demo")],
                vec![candidate("demo", ModKind::Campaign, campaign_files)],
                HotContext {
                    lan_active: true,
                    ..context()
                },
                "MODREPO-01-131",
            ),
        ];
        for (plan, added, ctx, rule) in cases {
            let verdict = classify(&plan, &added, &ctx);
            let reason = verdict
                .reason()
                .unwrap_or_else(|| panic!("expected a restart verdict"));
            assert!(reason.contains(rule), "{reason} should name {rule}");
        }
    }

    /// MODREPO-01-127 for a map pack, and MODREPO-01-130 satisfied by a mounted dep:
    /// both hot.
    #[test]
    fn a_map_pack_with_a_mounted_dependency_is_hot() {
        let mut pack = candidate(
            "maps_pack",
            ModKind::Pack,
            &["sfmod.json", "map/lanfreegame/new.map"],
        );
        pack.depends = vec!["core_lib".to_string()];
        let verdict = classify(&[install("maps_pack")], &[pack], &context());
        assert!(verdict.is_hot(), "{verdict:?}");
    }

    /// MODREPO-01-160 (owner 2026-12-20): the gameplay classification table — one case per kind,
    /// plus each gameplay path kind and the pure visual/audio paths that stay out.
    #[test]
    fn gameplay_classification_table_each_kind_one_case() {
        let files = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let cases: Vec<(&str, ModKind, Vec<String>, bool)> = vec![
            (
                "mod with a script",
                ModKind::Mod,
                files(&["script/init.lua"]),
                true,
            ),
            (
                "mod with only textures",
                ModKind::Mod,
                files(&["textures_hd/hero.ktx2", "sfmod.json"]),
                false,
            ),
            (
                "overlay with a data record",
                ModKind::Overlay,
                files(&["data/2002.json"]),
                true,
            ),
            (
                "overlay with only sound",
                ModKind::Overlay,
                files(&["audio/sound/a.opus", "sound/music/b.ogg"]),
                false,
            ),
            (
                "pack with a map",
                ModKind::Pack,
                files(&["map/lan/demo.map"]),
                true,
            ),
            (
                "pack with only models and UI art",
                ModKind::Pack,
                files(&[
                    "models_hd/a.glb",
                    "mesh/a.msb",
                    "ui/art.png",
                    "videos/x.bik",
                ]),
                false,
            ),
            (
                "campaign (kind alone)",
                ModKind::Campaign,
                files(&["campaign.json"]),
                true,
            ),
            (
                "overhaul (kind alone)",
                ModKind::Overhaul,
                files(&["textures/a.ktx2"]),
                true,
            ),
            // Each gameplay path kind.
            (
                "lua outside script/",
                ModKind::Mod,
                files(&["addon.lua"]),
                true,
            ),
            (
                "tuning.conf at depth",
                ModKind::Mod,
                files(&["a/b/tuning.conf"]),
                true,
            ),
            (
                "sfsf rule/data",
                ModKind::Mod,
                files(&["sfsf/campaigns/demo.json"]),
                true,
            ),
            (
                "ai profiles",
                ModKind::Mod,
                files(&["ai/profiles.json"]),
                true,
            ),
            (
                "GameData.cff layer",
                ModKind::Mod,
                files(&["Data/GameData.cff"]),
                true,
            ),
            // Pure visual/audio paths stay out.
            (
                "only skinning and animation",
                ModKind::Mod,
                files(&["skinning/a.bsi", "animation/a.bob", "object/a.msh"]),
                false,
            ),
            (
                "only fonts and UI layout",
                ModKind::Mod,
                files(&["ui/layout/menu.json", "fonts/a.fnt", "readme.txt"]),
                false,
            ),
        ];
        for (name, kind, list, want) in cases {
            assert_eq!(
                changes_gameplay(kind, &list),
                want,
                "{name}: kind {} files {list:?}",
                kind.as_str()
            );
        }
    }
}
